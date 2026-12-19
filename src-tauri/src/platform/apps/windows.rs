use std::{
    ffi::OsString,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::{mpsc, OnceLock},
    time::Duration,
};
use tauri::AppHandle;
use windows::{
    core::{Interface, PCWSTR, PWSTR},
    Win32::{
        Foundation::{HANDLE, HWND, SIZE},
        Graphics::Gdi::{
            DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO,
            BITMAPINFOHEADER, DIB_RGB_COLORS, HBITMAP,
        },
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IBindCtx,
            IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
        },
        UI::{
            Shell::{
                BHID_EnumItems, Common::ITEMIDLIST, FOLDERID_AppsFolder, FOLDERID_CommonPrograms,
                FOLDERID_Programs, IEnumShellItems, IShellItem, IShellItemImageFactory,
                IShellLinkW, SHCreateItemFromParsingName, SHGetFileInfoW, SHGetKnownFolderItem,
                SHGetKnownFolderPath, SHParseDisplayName, ShellExecuteExW, ShellLink,
                KF_FLAG_DEFAULT, SEE_MASK_IDLIST, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW, SHFILEINFOW,
                SHGFI_ICON, SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY,
                SIIGBF_ICONONLY, SLGP_RAWPATH,
            },
            WindowsAndMessaging::{
                DestroyIcon, DispatchMessageW, GetIconInfo, PeekMessageW, TranslateMessage,
                ICONINFO, MSG, PM_REMOVE, SW_SHOWNORMAL,
            },
        },
    },
};

use super::{Candidate, SourceScan, Target};
use crate::core::{AppError, AppResult};

type Work = Box<dyn FnOnce() + Send>;
struct ShellWorker {
    foreground: mpsc::SyncSender<Work>,
    background: mpsc::SyncSender<Work>,
}

fn worker() -> &'static ShellWorker {
    static WORKER: OnceLock<ShellWorker> = OnceLock::new();
    WORKER.get_or_init(|| {
        let (foreground, high) = mpsc::sync_channel::<Work>(8);
        let (background, low) = mpsc::sync_channel::<Work>(8);
        std::thread::spawn(move || {
            // The apartment owns every COM interface and message dispatched here.
            if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_err() {
                return;
            }
            loop {
                while let Ok(work) = high.try_recv() {
                    work();
                }
                match low.recv_timeout(Duration::from_millis(12)) {
                    Ok(work) => work(),
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
                let mut message = MSG::default();
                // MSG is initialized by Win32, then used only for this dispatch.
                unsafe {
                    while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
            }
            // All jobs and their local COM objects have completed.
            unsafe {
                CoUninitialize();
            }
        });
        ShellWorker {
            foreground,
            background,
        }
    })
}

fn submit<T: Send + 'static>(
    priority: bool,
    work: impl FnOnce() -> T + Send + 'static,
) -> AppResult<tokio::sync::oneshot::Receiver<T>> {
    let (send, receive) = tokio::sync::oneshot::channel();
    let queue = if priority {
        &worker().foreground
    } else {
        &worker().background
    };
    queue
        .try_send(Box::new(move || {
            if !send.is_closed() {
                let _ = send.send(work());
            }
        }))
        .map_err(|_| AppError::Unavailable)?;
    Ok(receive)
}

async fn await_shell<T>(
    receive: tokio::sync::oneshot::Receiver<T>,
    timeout: Duration,
) -> AppResult<T> {
    tokio::time::timeout(timeout, receive)
        .await
        .map_err(|_| AppError::Timeout)?
        .map_err(|_| AppError::Unavailable)
}

fn read_string(value: PWSTR) -> Vec<u16> {
    if value.is_null() {
        return Vec::new();
    }
    // Shell allocates a NUL-terminated UTF-16 string with the COM allocator.
    unsafe {
        let string = value.as_wide().to_vec();
        CoTaskMemFree(Some(value.0.cast()));
        string
    }
}

fn known_roots() -> Vec<(&'static str, Option<PathBuf>)> {
    [
        ("programs", FOLDERID_Programs),
        ("common-programs", FOLDERID_CommonPrograms),
    ]
    .map(|(label, id)| {
        // The returned string is owned by the caller on success.
        let root = unsafe { SHGetKnownFolderPath(&id, KF_FLAG_DEFAULT, None::<HANDLE>) }
            .ok()
            .map(read_string)
            .filter(|path| !path.is_empty())
            .map(|path| PathBuf::from(OsString::from_wide(&path)));
        (label, root)
    })
    .into()
}

pub(crate) fn watch_roots(_: &[String]) -> Vec<PathBuf> {
    submit(false, known_roots)
        .ok()
        .and_then(|result| result.blocking_recv().ok())
        .into_iter()
        .flatten()
        .filter_map(|(_, root)| root)
        .collect()
}

pub(crate) fn scan(_: &[String]) -> Vec<SourceScan> {
    // Discovery runs in the background registry thread and the Shell STA owns
    // all COM objects. A failed actor leaves the previous registry snapshot.
    let Ok(receive) = submit(false, scan_shell) else {
        return Vec::new();
    };
    receive.blocking_recv().unwrap_or_default()
}

pub(crate) fn keep_source(source: &str, _: &[String]) -> bool {
    !source.starts_with("custom-")
}

pub(crate) async fn pick_folder(_: AppHandle) -> AppResult<Option<String>> {
    Err(AppError::Unavailable)
}

fn scan_shell() -> Vec<SourceScan> {
    let mut reports = known_roots()
        .into_iter()
        .map(|(source, root)| {
            let mut report = SourceScan {
                source: source.into(),
                apps: Vec::new(),
                complete: false,
            };
            if let Some(root) = root {
                let (paths, complete) = super::files(&root, "lnk", 5, false);
                report.complete = complete;
                report.apps = paths.into_iter().filter_map(shortcut).collect();
            }
            report
        })
        .collect::<Vec<_>>();
    reports.push(scan_apps_folder());
    reports
}

fn shortcut(path: PathBuf) -> Option<Candidate> {
    let name = path.file_stem()?.to_string_lossy().into_owned();
    let context = path.parent()?.file_name()?.to_string_lossy().into_owned();
    let path = path.canonicalize().ok()?;
    let wide = path.as_os_str().encode_wide().collect::<Vec<_>>();
    let nul = nul_terminated(&wide);
    let mut raw = [0u16; 4096];
    let mut args = [0u16; 2048];
    let mut working = [0u16; 4096];
    let (has_path, standard) = unsafe {
        // IPersistFile loads the original link. GetPath with SLGP_RAWPATH
        // reads its stored target without interactive Shell resolution.
        let shortcut: IShellLinkW =
            CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = shortcut.cast().ok()?;
        file.Load(PCWSTR(nul.as_ptr()), STGM_READ).ok()?;
        let has_path = shortcut
            .GetPath(&mut raw, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
            .is_ok()
            && raw[0] != 0;
        let standard = shortcut.GetArguments(&mut args).is_ok()
            && args[0] == 0
            && shortcut.GetWorkingDirectory(&mut working).is_ok()
            && working[0] == 0;
        (has_path, standard)
    };
    let mut aliases = Vec::new();
    let mut identity_hint = None;
    if has_path {
        let value = &raw[..raw.iter().position(|&unit| unit == 0).unwrap_or(raw.len())];
        let target = PathBuf::from(OsString::from_wide(value));
        if let Some(stem) = target.file_stem() {
            aliases.push(stem.to_string_lossy().into_owned());
        }
        // Local paths are the only identities compared, and only plain links
        // whose execution does not carry parameters or a working directory.
        if standard && local_drive(&target) {
            identity_hint = confirmed_path(target);
        }
    }
    Some(Candidate {
        name,
        context,
        aliases,
        identity_hint,
        fingerprint: super::fingerprint(&path),
        target: Target::Shortcut(wide),
    })
}

fn local_drive(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    matches!(path.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
}

fn confirmed_path(path: PathBuf) -> Option<String> {
    if !local_drive(&path) {
        return None;
    }
    let path = path.canonicalize().ok()?;
    let bytes: Vec<u8> = path
        .as_os_str()
        .encode_wide()
        .flat_map(u16::to_le_bytes)
        .collect();
    Some(crate::core::apps::hash(&bytes))
}

fn scan_apps_folder() -> SourceScan {
    let mut report = SourceScan {
        source: "apps-folder".into(),
        apps: Vec::new(),
        complete: false,
    };
    // Both interfaces are apartment objects and drop before returning.
    unsafe {
        let Ok(folder) =
            SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None)
        else {
            return report;
        };
        let Ok(items) =
            folder.BindToHandler::<_, IEnumShellItems>(None::<&IBindCtx>, &BHID_EnumItems)
        else {
            return report;
        };
        for _ in 0..8000 {
            let mut output = [None];
            let mut count = 0;
            if items.Next(&mut output, Some(&mut count)).is_err() {
                return report;
            }
            if count == 0 {
                report.complete = true;
                break;
            }
            let Some(item) = output[0].take() else {
                continue;
            };
            let Ok(name) = item.GetDisplayName(SIGDN_NORMALDISPLAY) else {
                continue;
            };
            let title = String::from_utf16_lossy(&read_string(name));
            let Ok(identity) = item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING) else {
                continue;
            };
            let identity = read_string(identity);
            if title.is_empty() || identity.is_empty() {
                continue;
            }
            let identity_hint = item
                .GetDisplayName(SIGDN_FILESYSPATH)
                .ok()
                .map(read_string)
                .map(|value| PathBuf::from(OsString::from_wide(&value)))
                .and_then(confirmed_path);
            report.apps.push(Candidate {
                name: title,
                identity_hint,
                aliases: Vec::new(),
                context: "Windows".into(),
                fingerprint: "shell-v1".into(),
                target: Target::Shell(identity),
            });
        }
    }
    report
}

fn nul_terminated(value: &[u16]) -> Vec<u16> {
    value.iter().copied().chain(std::iter::once(0)).collect()
}

fn identity(target: Target) -> AppResult<(Vec<u16>, bool)> {
    let (value, shell) = match target {
        Target::Shortcut(value) => (value, false),
        Target::Shell(value) => (value, true),
    };
    if value.is_empty() || value.contains(&0) {
        return Err(AppError::InvalidInput);
    }
    if !shell {
        let path = PathBuf::from(OsString::from_wide(&value));
        if !path.is_absolute()
            || !path.is_file()
            || !Path::new(&path)
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("lnk"))
        {
            return Err(AppError::NotFound);
        }
    }
    Ok((nul_terminated(&value), shell))
}

struct Pidl(*mut ITEMIDLIST);
impl Drop for Pidl {
    fn drop(&mut self) {
        // SHParseDisplayName transfers ownership under the COM allocator.
        unsafe {
            CoTaskMemFree(Some(self.0.cast()));
        }
    }
}

pub(crate) async fn dispatch_launch(
    _: AppHandle,
    target: Target,
) -> AppResult<impl std::future::Future<Output = AppResult<()>>> {
    let receive = submit(true, move || {
        let (value, shell) = identity(target)?;
        let mut request = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC,
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        let mut pidl = Pidl(std::ptr::null_mut());
        // Pointers refer to local NUL-terminated storage and the owned PIDL
        // and are only used during these synchronous Shell calls.
        unsafe {
            if shell {
                SHParseDisplayName(
                    PCWSTR(value.as_ptr()),
                    None::<&IBindCtx>,
                    &mut pidl.0,
                    0,
                    None,
                )
                .map_err(|_| AppError::NotFound)?;
                request.fMask |= SEE_MASK_IDLIST;
                request.lpIDList = pidl.0.cast();
            } else {
                request.lpFile = PCWSTR(value.as_ptr());
            }
            ShellExecuteExW(&mut request).map_err(|_| AppError::Unavailable)
        }
    })?;
    Ok(async move { await_shell(receive, Duration::from_secs(10)).await? })
}

struct Bitmap(HBITMAP);
impl Drop for Bitmap {
    fn drop(&mut self) {
        // IShellItemImageFactory transfers ownership of its bitmap.
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteObject(self.0.into());
            }
        }
    }
}

pub(crate) async fn icon(_: AppHandle, target: Target) -> AppResult<Vec<u8>> {
    let receive = submit(false, move || {
        let (value, shell) = identity(target)?;
        // The Shell interface and bitmap remain owned by this STA.
        let preferred = unsafe {
            SHCreateItemFromParsingName::<_, _, IShellItemImageFactory>(
                PCWSTR(value.as_ptr()),
                None::<&IBindCtx>,
            )
            .and_then(|factory| factory.GetImage(SIZE { cx: 128, cy: 128 }, SIIGBF_ICONONLY))
        };
        match preferred {
            Ok(bitmap) => bitmap_pixels(&Bitmap(bitmap)),
            Err(_) if !shell => fallback_icon(&value),
            Err(_) => Err(AppError::NotFound),
        }
    })?;
    let image = await_shell(receive, Duration::from_secs(5)).await??;
    tauri::async_runtime::spawn_blocking(move || {
        super::encode_png(image::DynamicImage::ImageRgba8(image).resize_exact(
            128,
            128,
            image::imageops::FilterType::Triangle,
        ))
    })
    .await
    .map_err(|_| AppError::Internal)?
}

fn fallback_icon(path: &[u16]) -> AppResult<image::RgbaImage> {
    let mut item = SHFILEINFOW::default();
    // SHGetFileInfo transfers HICON ownership when SHGFI_ICON is used.
    unsafe {
        if SHGetFileInfoW(
            PCWSTR(path.as_ptr()),
            Default::default(),
            Some(&mut item),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON,
        ) == 0
        {
            return Err(AppError::NotFound);
        }
        let mut info = ICONINFO::default();
        let read = GetIconInfo(item.hIcon, &mut info);
        let _ = DestroyIcon(item.hIcon);
        read.map_err(|_| AppError::NotFound)?;
        // GetIconInfo returns an independent color bitmap and mask.
        let _mask = Bitmap(info.hbmMask);
        let image = Bitmap(info.hbmColor);
        bitmap_pixels(&image)
    }
}

fn bitmap_pixels(bitmap: &Bitmap) -> AppResult<image::RgbaImage> {
    let mut details = BITMAP::default();
    // Read the metadata and 32-bit pixel buffer with a temporary screen DC.
    unsafe {
        if GetObjectW(
            bitmap.0.into(),
            std::mem::size_of::<BITMAP>() as i32,
            Some(std::ptr::from_mut(&mut details).cast()),
        ) == 0
        {
            return Err(AppError::NotFound);
        }
        let (width, height) = (details.bmWidth, details.bmHeight.abs());
        if !(1..=256).contains(&width) || !(1..=256).contains(&height) {
            return Err(AppError::NotFound);
        }
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bytes = vec![0u8; (width * height * 4) as usize];
        let dc = GetDC(None::<HWND>);
        if dc.is_invalid() {
            return Err(AppError::NotFound);
        }
        let lines = GetDIBits(
            dc,
            bitmap.0,
            0,
            height as u32,
            Some(bytes.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None::<HWND>, dc);
        if lines != height {
            return Err(AppError::NotFound);
        }
        let has_alpha = bytes.chunks_exact(4).any(|pixel| pixel[3] != 0);
        for pixel in bytes.chunks_exact_mut(4) {
            pixel.swap(0, 2);
            if !has_alpha {
                pixel[3] = 255;
            } else if (1..255).contains(&pixel[3]) {
                let alpha = u32::from(pixel[3]);
                for channel in &mut pixel[..3] {
                    *channel = (u32::from(*channel) * 255 / alpha).min(255) as u8;
                }
            }
        }
        image::RgbaImage::from_raw(width as u32, height as u32, bytes).ok_or(AppError::NotFound)
    }
}
