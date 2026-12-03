use std::{
    fs,
    io::{Read, Write},
    path::PathBuf,
    sync::Arc,
};

use tauri::{
    http::{Request, Response, StatusCode},
    AppHandle, Manager, UriSchemeResponder,
};

use super::{Registry, Target};
use crate::{
    core::{AppError, AppResult},
    platform::apps,
};

pub(crate) fn serve(app: AppHandle, request: Request<Vec<u8>>, respond: UriSchemeResponder) {
    let valid = request.method() == "GET"
        && request.uri().query().is_none()
        && request.uri().port().is_none()
        && ((request.uri().scheme_str() == Some("app-icon")
            && request.uri().host() == Some("localhost"))
            || (request.uri().scheme_str() == Some("http")
                && request.uri().host() == Some("app-icon.localhost")));
    let key = request.uri().path().strip_prefix('/').unwrap_or_default();
    if !valid
        || key.len() != 64
        || !key
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        respond.respond(response(StatusCode::NOT_FOUND, Vec::new()));
        return;
    }
    let key = key.to_owned();
    tauri::async_runtime::spawn(async move {
        let result = get(&app, &key).await;
        respond.respond(match result {
            Ok(bytes) => response(StatusCode::OK, bytes),
            Err(AppError::Unavailable) => response(StatusCode::SERVICE_UNAVAILABLE, Vec::new()),
            Err(_) => response(StatusCode::NOT_FOUND, Vec::new()),
        });
    });
}

fn response(code: StatusCode, bytes: Vec<u8>) -> Response<Vec<u8>> {
    Response::builder()
        .status(code)
        .header("Content-Type", "image/png")
        .header("X-Content-Type-Options", "nosniff")
        .header(
            "Cache-Control",
            if code == StatusCode::OK {
                "private, max-age=86400, immutable"
            } else {
                "no-store"
            },
        )
        .body(bytes)
        .expect("static image headers")
}

pub(crate) async fn get(app: &AppHandle, key: &str) -> AppResult<Vec<u8>> {
    let state = app.state::<Registry>();
    let target = {
        let snapshot = state.snapshot.read().unwrap();
        snapshot
            .entries
            .iter()
            .find(|entry| entry.icon_key == key)
            .map(|entry| entry.app.target.clone())
    }
    .ok_or(AppError::NotFound)?;
    if state.icon_failures.lock().unwrap().contains(key) {
        return Err(AppError::NotFound);
    }
    let _pending = state
        .icon_pending
        .try_acquire()
        .map_err(|_| AppError::Unavailable)?;
    let flight = state
        .icon_flight
        .lock()
        .unwrap()
        .entry(key.to_owned())
        .or_default()
        .clone();
    let guard = flight.lock().await;
    let result = if state.icon_failures.lock().unwrap().contains(key) {
        Err(AppError::NotFound)
    } else {
        let _permit = state
            .icon_jobs
            .acquire()
            .await
            .map_err(|_| AppError::Unavailable)?;
        load_or_extract(
            app,
            state
                .cache_dir
                .get()
                .map(|dir| dir.join(format!("{key}.png"))),
            target,
        )
        .await
    };
    if matches!(result, Err(AppError::NotFound)) {
        state.icon_failures.lock().unwrap().insert(key.to_owned());
    }
    drop(guard);
    let mut flights = state.icon_flight.lock().unwrap();
    if Arc::strong_count(&flight) == 2 {
        flights.remove(key);
    }
    result
}

async fn load_or_extract(
    app: &AppHandle,
    path: Option<PathBuf>,
    target: Target,
) -> AppResult<Vec<u8>> {
    if let Some(file) = path.clone() {
        if let Some(bytes) = tauri::async_runtime::spawn_blocking(move || read(&file))
            .await
            .ok()
            .flatten()
        {
            return Ok(bytes);
        }
    }
    let bytes = apps::icon(app.clone(), target).await?;
    if let Some(path) = path {
        let copy = bytes.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || {
            if let Some(parent) = path.parent() {
                if fs::create_dir_all(parent).is_ok()
                    && fs::symlink_metadata(parent).is_ok_and(|meta| !is_link(&meta))
                {
                    if let Ok(mut file) = tempfile::NamedTempFile::new_in(parent) {
                        if file.write_all(&copy).is_ok() {
                            let _ = file.persist(path);
                        }
                    }
                }
            }
        })
        .await;
    }
    Ok(bytes)
}

fn read(path: &std::path::Path) -> Option<Vec<u8>> {
    let parent = path.parent()?;
    if is_link(&fs::symlink_metadata(parent).ok()?) || is_link(&fs::symlink_metadata(path).ok()?) {
        return None;
    }
    let canonical = path.canonicalize().ok()?;
    if canonical.parent()? != parent.canonicalize().ok()? {
        return None;
    }
    let mut bytes = Vec::new();
    let file = fs::File::open(canonical).ok()?;
    file.take(512 * 1024).read_to_end(&mut bytes).ok()?;
    let valid = image::load_from_memory_with_format(&bytes, image::ImageFormat::Png)
        .is_ok_and(|image| image.width() == 128 && image.height() == 128);
    valid.then_some(bytes)
}

fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(target_os = "windows"))]
    {
        meta.file_type().is_symlink()
    }
}

pub(super) fn prune(dir: Option<&PathBuf>) {
    let Some(dir) = dir else { return };
    if !fs::symlink_metadata(dir).is_ok_and(|meta| !is_link(&meta)) {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut entries = entries
        .flatten()
        .filter_map(|entry| {
            let meta = entry.metadata().ok()?;
            if !meta.is_file()
                || is_link(&fs::symlink_metadata(entry.path()).ok()?)
                || entry.path().extension()? != "png"
            {
                return None;
            }
            Some((
                entry.path(),
                meta.accessed().or_else(|_| meta.modified()).ok()?,
                meta.len(),
            ))
        })
        .collect::<Vec<_>>();
    let mut total: u64 = entries.iter().map(|(_, _, len)| *len).sum();
    entries.sort_unstable_by_key(|(_, accessed, _)| *accessed);
    for (file, _, len) in entries {
        if total <= 64 * 1024 * 1024 {
            break;
        }
        if fs::remove_file(file).is_ok() {
            total = total.saturating_sub(len);
        }
    }
}
