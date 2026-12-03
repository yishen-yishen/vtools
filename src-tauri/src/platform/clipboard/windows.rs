use super::{Content, Sample, MAX_FILES, MAX_IMAGE, MAX_TEXT, PRIVATE_FORMAT};
use crate::core::{AppError, AppResult};
use std::{os::windows::ffi::OsStrExt, path::Path, sync::Mutex};
use tauri::{AppHandle, Manager};
use windows::{
    core::{PCWSTR, PWSTR},
    Win32::{
        Foundation::{CloseHandle, GlobalFree, HANDLE, HGLOBAL, HWND},
        System::{
            DataExchange::{
                CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardOwner,
                GetClipboardSequenceNumber, IsClipboardFormatAvailable, OpenClipboard,
                RegisterClipboardFormatW, SetClipboardData,
            },
            Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE},
        },
    },
};

const CF_UNICODETEXT: u32 = 13;
const CF_DIBV5: u32 = 17;
const CF_HDROP: u32 = 15;
static SERIAL: Mutex<()> = Mutex::new(());

struct Open;
impl Open {
    fn start(hwnd: Option<HWND>) -> AppResult<Self> {
        // The matching close runs on the same thread in Drop.
        unsafe { OpenClipboard(hwnd) }.map_err(|_| AppError::ClipboardBusy)?;
        Ok(Self)
    }
}
impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn format(name: &str) -> u32 {
    let wide = name
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect::<Vec<_>>();
    // Win32 copies the NUL-terminated string during registration.
    unsafe { RegisterClipboardFormatW(PCWSTR(wide.as_ptr())) }
}

fn available(id: u32) -> bool {
    id > 0 && unsafe { IsClipboardFormatAvailable(id).is_ok() }
}

fn flag_disabled(id: u32) -> bool {
    if !available(id) {
        return false;
    }
    // A retrieved HGLOBAL is owned by the system and is locked only while we
    // copy the format's DWORD. Clipboard access is already open on this thread.
    unsafe {
        let Ok(handle) = GetClipboardData(id) else {
            return true;
        };
        let handle = HGLOBAL(handle.0);
        if GlobalSize(handle) < 4 {
            return true;
        }
        let pointer = GlobalLock(handle).cast::<u32>();
        if pointer.is_null() {
            return true;
        }
        let disabled = pointer.read_unaligned() == 0;
        let _ = GlobalUnlock(handle);
        disabled
    }
}

fn source_allowed(exclusions: &[String]) -> bool {
    use windows::Win32::{
        System::Threading::{
            OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
        UI::WindowsAndMessaging::GetWindowThreadProcessId,
    };
    if exclusions.is_empty() {
        return true;
    }
    // Query a borrowed clipboard owner and a temporary process handle. An
    // unavailable identity is skipped when the user configured exclusions.
    unsafe {
        let Ok(owner) = GetClipboardOwner() else {
            return false;
        };
        let mut pid = 0;
        GetWindowThreadProcessId(owner, Some(&mut pid));
        let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut buffer = [0u16; 1024];
        let mut length = buffer.len() as u32;
        let result = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut length,
        );
        let _ = CloseHandle(process);
        if result.is_err() {
            return false;
        }
        let source = String::from_utf16_lossy(&buffer[..length as usize]);
        let file = Path::new(&source)
            .file_name()
            .and_then(|file| file.to_str())
            .unwrap_or(&source);
        !exclusions.iter().any(|excluded| {
            excluded.eq_ignore_ascii_case(&source) || excluded.eq_ignore_ascii_case(file)
        })
    }
}

pub(crate) async fn observe(
    _: AppHandle,
    last: Option<u64>,
    exclusions: Vec<String>,
) -> AppResult<Sample> {
    tauri::async_runtime::spawn_blocking(move || {
        let _serial = SERIAL.lock().unwrap();
        let sequence = u64::from(unsafe { GetClipboardSequenceNumber() });
        if last.is_none() || last == Some(sequence) {
            return Ok(Sample {
                sequence,
                content: None,
            });
        }
        {
            let _open = Open::start(None)?;
            if available(format(PRIVATE_FORMAT))
                || available(format("ExcludeClipboardContentFromMonitorProcessing"))
                || flag_disabled(format("CanIncludeInClipboardHistory"))
                || flag_disabled(format("CanUploadToCloudClipboard"))
                || !source_allowed(&exclusions)
            {
                return Ok(Sample {
                    sequence,
                    content: None,
                });
            }
        }
        let mut board = arboard::Clipboard::new().map_err(|_| AppError::ClipboardBusy)?;
        let content = if let Ok(files) = board.get().file_list() {
            (files.len() <= MAX_FILES && !files.is_empty()).then(|| {
                Content::Files(
                    files
                        .into_iter()
                        .map(|path| path.to_string_lossy().into_owned())
                        .collect(),
                )
            })
        } else if let Ok(image) = board.get_image() {
            let max = 4096usize;
            if image.width <= max && image.height <= max {
                image::RgbaImage::from_raw(
                    image.width as u32,
                    image.height as u32,
                    image.bytes.into_owned(),
                )
                .and_then(|image| super::png(image::DynamicImage::ImageRgba8(image)).ok())
                .map(Content::Image)
            } else {
                None
            }
        } else {
            board
                .get_text()
                .ok()
                .filter(|text| text.len() <= MAX_TEXT)
                .map(Content::Text)
        };
        let content = if u64::from(unsafe { GetClipboardSequenceNumber() }) == sequence {
            content
        } else {
            None
        };
        Ok(Sample { sequence, content })
    })
    .await
    .map_err(|_| AppError::Internal)?
}

pub(crate) async fn read_text(_: AppHandle, limit: usize) -> AppResult<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let _serial = SERIAL.lock().unwrap();
        let _open = Open::start(None)?;
        // CF_UNICODETEXT returns system-owned UTF-16. Bound it by the allocation
        // and require a terminating NUL before constructing a String.
        unsafe {
            let handle = HGLOBAL(
                GetClipboardData(CF_UNICODETEXT)
                    .map_err(|_| AppError::NotFound)?
                    .0,
            );
            let units = (GlobalSize(handle) / 2).min(limit + 1);
            let pointer = GlobalLock(handle).cast::<u16>();
            if pointer.is_null() {
                return Err(AppError::ClipboardBusy);
            }
            let slice = std::slice::from_raw_parts(pointer, units);
            let text = slice
                .iter()
                .position(|&unit| unit == 0)
                .and_then(|end| String::from_utf16(&slice[..end]).ok())
                .filter(|text| text.len() <= limit);
            let _ = GlobalUnlock(handle);
            text.ok_or(AppError::InvalidInput)
        }
    })
    .await
    .map_err(|_| AppError::Internal)?
}

struct Block(HGLOBAL);
impl Block {
    fn new(bytes: &[u8]) -> AppResult<Self> {
        // GMEM_MOVEABLE clipboard memory is owned by Block until SetClipboardData succeeds.
        unsafe {
            let allocation =
                Self(GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|_| AppError::Unavailable)?);
            let pointer = GlobalLock(allocation.0).cast::<u8>();
            if pointer.is_null() {
                return Err(AppError::Unavailable);
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer, bytes.len());
            let _ = GlobalUnlock(allocation.0);
            Ok(allocation)
        }
    }

    fn transfer(mut self, format: u32) -> AppResult<()> {
        unsafe { SetClipboardData(format, Some(HANDLE(self.0 .0))) }
            .map_err(|_| AppError::ClipboardBusy)?;
        self.0 = HGLOBAL::default();
        Ok(())
    }
}
impl Drop for Block {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = GlobalFree(Some(self.0));
            }
        }
    }
}

pub(crate) async fn write(app: AppHandle, content: Content) -> AppResult<()> {
    let window = app
        .get_webview_window("launcher")
        .ok_or(AppError::Unavailable)?;
    let hwnd = window.hwnd().map_err(|_| AppError::Unavailable)?.0 as isize;
    tauri::async_runtime::spawn_blocking(move || {
        let _serial = SERIAL.lock().unwrap();
        let (kind, bytes) = encode(content)?;
        let data = Block::new(&bytes)?;
        let marker = Block::new(&1u32.to_le_bytes())?;
        let no_history = Block::new(&0u32.to_le_bytes())?;
        let no_cloud = Block::new(&0u32.to_le_bytes())?;
        let formats = [
            format(PRIVATE_FORMAT),
            format("CanIncludeInClipboardHistory"),
            format("CanUploadToCloudClipboard"),
        ];
        if formats.contains(&0) {
            return Err(AppError::Unavailable);
        }
        let _open = Open::start(Some(HWND(hwnd as *mut _)))?;
        unsafe { EmptyClipboard() }.map_err(|_| AppError::ClipboardBusy)?;
        marker.transfer(formats[0])?;
        no_history.transfer(formats[1])?;
        no_cloud.transfer(formats[2])?;
        data.transfer(kind)
    })
    .await
    .map_err(|_| AppError::Internal)?
}

fn encode(content: Content) -> AppResult<(u32, Vec<u8>)> {
    match content {
        Content::Text(text) => {
            if text.contains('\0') {
                return Err(AppError::InvalidInput);
            }
            let bytes = text
                .encode_utf16()
                .chain(std::iter::once(0))
                .flat_map(u16::to_le_bytes)
                .collect();
            Ok((CF_UNICODETEXT, bytes))
        }
        Content::Files(files) => {
            let mut bytes = vec![0; 20];
            bytes[..4].copy_from_slice(&20u32.to_le_bytes()); // DROPFILES.pFiles
            bytes[16..20].copy_from_slice(&1u32.to_le_bytes()); // DROPFILES.fWide
            for file in files {
                bytes.extend(
                    Path::new(&file)
                        .as_os_str()
                        .encode_wide()
                        .chain(std::iter::once(0))
                        .flat_map(u16::to_le_bytes),
                );
            }
            bytes.extend(0u16.to_le_bytes());
            Ok((CF_HDROP, bytes))
        }
        Content::Image(bytes) => {
            let bytes = super::normalize_image(&bytes, image::ImageFormat::Png)?;
            if bytes.len() > MAX_IMAGE {
                return Err(AppError::InvalidInput);
            }
            let image = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
                .map_err(|_| AppError::InvalidInput)?
                .into_rgba8();
            let (width, height) = image.dimensions();
            let mut bytes = vec![0; 124]; // BITMAPV5HEADER, top-down BGRA
            bytes[0..4].copy_from_slice(&124u32.to_le_bytes());
            bytes[4..8].copy_from_slice(&(width as i32).to_le_bytes());
            bytes[8..12].copy_from_slice(&(-(height as i32)).to_le_bytes());
            bytes[12..14].copy_from_slice(&1u16.to_le_bytes());
            bytes[14..16].copy_from_slice(&32u16.to_le_bytes());
            bytes[16..20].copy_from_slice(&3u32.to_le_bytes()); // BI_BITFIELDS
            for (offset, field) in [
                (40, 0x00ff_0000u32),
                (44, 0x0000_ff00),
                (48, 0x0000_00ff),
                (52, 0xff00_0000),
                (56, 0x7352_4742),
            ] {
                bytes[offset..offset + 4].copy_from_slice(&field.to_le_bytes());
            }
            for pixel in image.pixels() {
                bytes.extend([pixel[2], pixel[1], pixel[0], pixel[3]]);
            }
            Ok((CF_DIBV5, bytes))
        }
    }
}

pub(crate) struct Listener {
    state: std::sync::Arc<ListenerState>,
}

#[derive(Default)]
struct ListenerState {
    stop: std::sync::atomic::AtomicBool,
    window: std::sync::atomic::AtomicIsize,
    changed: tokio::sync::Notify,
}

const STOP_LISTENER: u32 = 0x8001;

impl Listener {
    pub fn start() -> Self {
        use std::sync::atomic::Ordering;
        use windows::{
            core::w,
            Win32::{
                System::DataExchange::{AddClipboardFormatListener, RemoveClipboardFormatListener},
                UI::WindowsAndMessaging::{
                    CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, HWND_MESSAGE,
                    MSG, WM_CLIPBOARDUPDATE,
                },
            },
        };
        let state = std::sync::Arc::new(ListenerState::default());
        let thread = state.clone();
        std::thread::spawn(move || unsafe {
            // The message-only system window belongs solely to this thread.
            let Ok(window) = CreateWindowExW(
                Default::default(),
                w!("STATIC"),
                PCWSTR::null(),
                Default::default(),
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            ) else {
                return;
            };
            thread.window.store(window.0 as isize, Ordering::Release);
            if !thread.stop.load(Ordering::Acquire) && AddClipboardFormatListener(window).is_ok() {
                let mut message = MSG::default();
                while GetMessageW(&mut message, Some(window), 0, 0).0 > 0 {
                    if message.message == STOP_LISTENER || thread.stop.load(Ordering::Acquire) {
                        break;
                    }
                    if message.message == WM_CLIPBOARDUPDATE {
                        thread.changed.notify_one();
                    } else {
                        DispatchMessageW(&message);
                    }
                }
                let _ = RemoveClipboardFormatListener(window);
            }
            thread.window.store(0, Ordering::Release);
            let _ = DestroyWindow(window);
        });
        Self { state }
    }

    pub async fn wait(&self) {
        let _ = tokio::time::timeout(
            std::time::Duration::from_millis(500),
            self.state.changed.notified(),
        )
        .await;
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering;
        use windows::Win32::{
            Foundation::{LPARAM, WPARAM},
            UI::WindowsAndMessaging::PostMessageW,
        };
        self.state.stop.store(true, Ordering::Release);
        let window = self.state.window.load(Ordering::Acquire);
        if window != 0 {
            // Wake the owner; unregistering and destruction stay on its thread.
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(window as *mut _)),
                    STOP_LISTENER,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    }
}
