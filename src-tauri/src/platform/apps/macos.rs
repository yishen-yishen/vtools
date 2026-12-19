use std::{
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    time::Duration,
};

use block2::RcBlock;
use objc2_app_kit::{NSRunningApplication, NSWorkspace, NSWorkspaceOpenConfiguration};
use objc2_foundation::{NSBundle, NSError, NSString, NSURL};
use tauri::AppHandle;
use tokio::sync::oneshot;

use super::{Candidate, SourceScan, Target};
use crate::core::{on_main, AppError, AppResult};

fn roots(custom: &[String]) -> Vec<(String, PathBuf)> {
    let mut roots = vec![
        ("applications".into(), PathBuf::from("/Applications")),
        ("system".into(), PathBuf::from("/System/Applications")),
        (
            "utilities".into(),
            PathBuf::from("/System/Applications/Utilities"),
        ),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        roots.push(("user".into(), PathBuf::from(home).join("Applications")));
    }
    roots.extend(
        custom
            .iter()
            .map(|path| (source_id(path), PathBuf::from(path))),
    );
    roots
}

pub(crate) fn watch_roots(custom: &[String]) -> Vec<PathBuf> {
    roots(custom).into_iter().map(|(_, root)| root).collect()
}

pub(crate) fn scan(custom: &[String]) -> Vec<SourceScan> {
    roots(custom)
        .into_iter()
        .map(|(source, root)| {
            // Safari can be installed as an .app symlink. Include bundle links
            // as candidates while the scanner still avoids traversing directory links.
            let (paths, complete) = super::files(&root, "app", 2, true);
            SourceScan {
                source,
                complete,
                apps: paths.into_iter().filter_map(candidate).collect(),
            }
        })
        .collect()
}

fn source_id(path: &str) -> String {
    format!("custom-{}", crate::core::apps::hash(path.as_bytes()))
}

pub(crate) fn keep_source(source: &str, custom: &[String]) -> bool {
    !source.starts_with("custom-") || custom.iter().any(|path| source_id(path) == source)
}

pub(crate) async fn pick_folder(app: AppHandle) -> AppResult<Option<String>> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
    on_main(app, |_| {
        let marker = MainThreadMarker::new().ok_or(AppError::Internal)?;
        let panel = NSOpenPanel::openPanel(marker);
        panel.setCanChooseDirectories(true);
        panel.setCanChooseFiles(false);
        panel.setAllowsMultipleSelection(false);
        if panel.runModal() != NSModalResponseOK {
            return Ok(None);
        }
        let path = panel
            .URL()
            .and_then(|url| url.path())
            .ok_or(AppError::NotFound)?
            .to_string();
        let path = Path::new(&path)
            .canonicalize()
            .map_err(|_| AppError::NotFound)?;
        if !path.is_dir() {
            return Err(AppError::InvalidInput);
        }
        Ok(path.to_str().map(str::to_owned))
    })
    .await
}

fn candidate(path: PathBuf) -> Option<Candidate> {
    let path = path.canonicalize().ok()?;
    if path.extension() != Some(OsStr::new("app")) {
        return None;
    }
    let info = path.join("Contents/Info.plist");
    let value = plist::Value::from_file(&info).ok()?;
    let meta = value.as_dictionary()?;
    let get = |key| meta.get(key).and_then(plist::Value::as_string);
    if get("CFBundleIdentifier") == Some("io.vtools.launcher")
        || meta
            .get("LSBackgroundOnly")
            .and_then(plist::Value::as_boolean)
            == Some(true)
    {
        return None;
    }
    let executable = Path::new(get("CFBundleExecutable")?);
    if executable.components().count() != 1
        || !path.join("Contents/MacOS").join(executable).is_file()
    {
        return None;
    }
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let base = get("CFBundleDisplayName")
        .or_else(|| get("CFBundleName"))
        .unwrap_or(&stem);
    let localized = objc2::rc::autoreleasepool(|_| localized_name(&path));
    let context = path.parent()?.file_name()?.to_string_lossy().into_owned();
    let version = get("CFBundleVersion").unwrap_or_default();
    let icon_version = icon_resource(&path, meta)
        .map(|path| super::fingerprint(&path))
        .unwrap_or_default();
    Some(Candidate {
        name: localized.unwrap_or_else(|| base.to_owned()),
        aliases: [
            Some(stem.as_str()),
            Some(base),
            get("CFBundleName"),
            get("CFBundleIdentifier"),
        ]
        .into_iter()
        .flatten()
        .map(str::to_owned)
        .collect(),
        context,
        target: Target::Bundle(path.as_os_str().as_bytes().to_vec()),
        fingerprint: format!("{}:{version}:{icon_version}", super::fingerprint(&info)),
        identity_hint: None,
    })
}

fn icon_resource(bundle: &Path, metadata: &plist::Dictionary) -> Option<PathBuf> {
    let resources = bundle.join("Contents/Resources");
    for key in ["CFBundleIconFile", "CFBundleIconName"] {
        let Some(name) = metadata.get(key).and_then(plist::Value::as_string) else {
            continue;
        };
        let name = Path::new(name);
        if !matches!(
            name.components().next(),
            Some(std::path::Component::Normal(_))
        ) || name.components().count() != 1
        {
            continue;
        }
        let path = resources.join(name);
        let candidates = [path.clone(), path.with_extension("icns")];
        if let Some(path) = candidates
            .into_iter()
            .filter_map(|path| path.canonicalize().ok())
            .find(|path| {
                path.starts_with(&resources)
                    && path.extension().is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("icns") || ext.eq_ignore_ascii_case("png")
                    })
                    && std::fs::metadata(path)
                        .is_ok_and(|meta| meta.is_file() && meta.len() <= 16 * 1024 * 1024)
            })
        {
            return Some(path);
        }
    }
    None
}

fn localized_name(path: &Path) -> Option<String> {
    let url = NSURL::from_file_path(path)?;
    let bundle = NSBundle::bundleWithURL(&url)?;
    ["CFBundleDisplayName", "CFBundleName"]
        .into_iter()
        .find_map(|key| {
            bundle
                .objectForInfoDictionaryKey(&NSString::from_str(key))?
                .downcast::<NSString>()
                .ok()
                .map(|name| name.to_string())
        })
}

fn bundle(target: Target) -> AppResult<PathBuf> {
    let Target::Bundle(bytes) = target;
    let path = PathBuf::from(OsString::from_vec(bytes));
    if path.extension() != Some(OsStr::new("app"))
        || !path.is_absolute()
        || path.canonicalize().ok().as_ref() != Some(&path)
        || !path.join("Contents/Info.plist").is_file()
    {
        return Err(AppError::NotFound);
    }
    Ok(path)
}

pub(crate) async fn dispatch_launch(
    app: AppHandle,
    target: Target,
) -> AppResult<impl std::future::Future<Output = AppResult<()>>> {
    let path = tauri::async_runtime::spawn_blocking(move || bundle(target))
        .await
        .map_err(|_| AppError::Internal)??;
    let (send, receive) = oneshot::channel();
    on_main(app, move |_| {
        let url = NSURL::from_file_path(&path).ok_or(AppError::InvalidInput)?;
        let configuration = NSWorkspaceOpenConfiguration::new();
        configuration.setActivates(true);
        configuration.setCreatesNewApplicationInstance(false);
        let send = std::cell::Cell::new(Some(send));
        let completion = RcBlock::new(
            move |running: *mut NSRunningApplication, error: *mut NSError| {
                if let Some(send) = send.take() {
                    let _ = send.send(if !running.is_null() && error.is_null() {
                        Ok(())
                    } else {
                        Err(AppError::Unavailable)
                    });
                }
            },
        );
        NSWorkspace::sharedWorkspace().openApplicationAtURL_configuration_completionHandler(
            &url,
            &configuration,
            Some(&completion),
        );
        Ok(())
    })
    .await?;
    Ok(async move {
        tokio::time::timeout(Duration::from_secs(8), receive)
            .await
            .map_err(|_| AppError::Timeout)?
            .map_err(|_| AppError::Unavailable)?
    })
}

pub(crate) async fn icon(app: AppHandle, target: Target) -> AppResult<Vec<u8>> {
    let (path, resource) = tauri::async_runtime::spawn_blocking(move || {
        let path = bundle(target)?;
        let resource = plist::Value::from_file(path.join("Contents/Info.plist"))
            .ok()
            .and_then(|plist| icon_resource(&path, plist.as_dictionary()?))
            .and_then(|file| std::fs::read(file).ok())
            .filter(|bytes| bytes.len() <= 16 * 1024 * 1024);
        Ok((path, resource))
    })
    .await
    .map_err(|_| AppError::Internal)??;
    let png = on_main(app, move |_| {
        use objc2::AnyThread;
        use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSImage};
        use objc2_foundation::NSDictionary;

        let name = NSString::from_str(path.to_str().ok_or(AppError::InvalidInput)?);
        let icon = resource
            .and_then(|bytes| {
                NSImage::initWithData(
                    NSImage::alloc(),
                    &objc2_foundation::NSData::with_bytes(&bytes),
                )
            })
            .unwrap_or_else(|| NSWorkspace::sharedWorkspace().iconForFile(&name));
        let tiff = icon.TIFFRepresentation().ok_or(AppError::NotFound)?;
        if tiff.len() > 16 * 1024 * 1024 {
            return Err(AppError::Unavailable);
        }
        // AppKit understands the TIFF variants and image representations that
        // NSWorkspace produces. Convert them to PNG before crossing threads.
        let bitmap = NSBitmapImageRep::initWithData(NSBitmapImageRep::alloc(), &tiff)
            .ok_or(AppError::Unavailable)?;
        // The properties dictionary is intentionally empty.
        let png = unsafe {
            bitmap.representationUsingType_properties(
                NSBitmapImageFileType::PNG,
                &NSDictionary::new(),
            )
        }
        .ok_or(AppError::Unavailable)?;
        Ok(png.to_vec())
    })
    .await?;
    tauri::async_runtime::spawn_blocking(move || {
        let icon = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
            .map_err(|_| AppError::Unavailable)?;
        super::encode_png(icon.resize_exact(128, 128, image::imageops::FilterType::Triangle))
    })
    .await
    .map_err(|_| AppError::Internal)?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indexes_symlinked_app_bundles_without_traversing_directory_links() {
        use std::{fs, os::unix::fs::symlink};

        let root = tempfile::tempdir().unwrap();
        let applications = root.path().join("Applications");
        let cryptex = root.path().join("Cryptex");
        let bundle = cryptex.join("Browser.app");
        fs::create_dir(&applications).unwrap();
        fs::create_dir_all(bundle.join("Contents/MacOS")).unwrap();
        fs::write(bundle.join("Contents/MacOS/Browser"), b"").unwrap();
        let metadata = plist::Dictionary::from_iter([
            ("CFBundleIdentifier".to_owned(), "example.browser"),
            ("CFBundleExecutable".to_owned(), "Browser"),
        ]);
        plist::Value::Dictionary(metadata)
            .to_file_xml(bundle.join("Contents/Info.plist"))
            .unwrap();
        let link = applications.join("Browser.app");
        symlink(&bundle, &link).unwrap();
        symlink(&cryptex, applications.join("Linked Folder")).unwrap();
        symlink(
            cryptex.join("Missing.app"),
            applications.join("Missing.app"),
        )
        .unwrap();

        let (paths, complete) = super::super::files(&applications, "app", 2, true);
        assert!(complete);
        let apps: Vec<_> = paths.into_iter().filter_map(candidate).collect();
        assert_eq!(apps.len(), 1);
        let canonical = bundle.canonicalize().unwrap();
        assert_eq!(
            self::bundle(apps.into_iter().next().unwrap().target).unwrap(),
            canonical
        );
    }

    #[test]
    fn finds_declared_bundle_icon_without_leaving_resources() {
        let root = tempfile::tempdir().unwrap();
        let bundle = root.path().canonicalize().unwrap();
        let resources = bundle.join("Contents/Resources");
        std::fs::create_dir_all(&resources).unwrap();
        let icon = resources.join("AppIcon.icns");
        std::fs::write(&icon, b"icon").unwrap();
        let mut metadata = plist::Dictionary::new();
        metadata.insert(
            "CFBundleIconFile".to_owned(),
            plist::Value::String("AppIcon".to_owned()),
        );
        assert_eq!(icon_resource(&bundle, &metadata), Some(icon));

        let outside = bundle.join("Outside.icns");
        std::fs::write(&outside, b"outside").unwrap();
        std::os::unix::fs::symlink(outside, resources.join("External.icns")).unwrap();
        metadata.insert(
            "CFBundleIconFile".to_owned(),
            plist::Value::String("External".to_owned()),
        );
        assert_eq!(icon_resource(&bundle, &metadata), None);
    }
}
