use std::{
    fs::{self, File},
    io::{Read, Seek, SeekFrom},
    path::Path,
};

use serde::Serialize;
use tauri::{
    http::{header, Method, Request, Response, StatusCode},
    AppHandle, Manager, UriSchemeResponder,
};

use super::{get, parse_id, require, Content, History, List};
use crate::core::AppError;

static THUMBNAILS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

const RANGE_LIMIT: u64 = 2 * 1024 * 1024;
const WHOLE_FILE_LIMIT: u64 = 32 * 1024 * 1024;

#[derive(Serialize)]
pub(crate) struct FilePreview {
    name: String,
    kind: Option<&'static str>,
}

impl From<String> for FilePreview {
    fn from(path: String) -> Self {
        let path = Path::new(&path);
        Self {
            name: path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned(),
            kind: media_type(path).map(|(kind, _)| kind),
        }
    }
}

fn media_type(path: &Path) -> Option<(&'static str, &'static str)> {
    if !path.is_absolute() {
        return None;
    }
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(path.components().next()?, Component::Prefix(prefix)
            if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)))
        {
            return None;
        }
    }
    Some(
        match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
            "png" => ("image", "image/png"),
            "jpg" | "jpeg" => ("image", "image/jpeg"),
            "gif" => ("image", "image/gif"),
            "webp" => ("image", "image/webp"),
            "avif" => ("image", "image/avif"),
            "heic" => ("image", "image/heic"),
            "bmp" => ("image", "image/bmp"),
            "mp3" => ("audio", "audio/mpeg"),
            "m4a" => ("audio", "audio/mp4"),
            "aac" => ("audio", "audio/aac"),
            "wav" => ("audio", "audio/wav"),
            "aif" | "aiff" => ("audio", "audio/aiff"),
            "flac" => ("audio", "audio/flac"),
            "oga" | "ogg" | "opus" => ("audio", "audio/ogg"),
            "mp4" | "m4v" => ("video", "video/mp4"),
            "mov" => ("video", "video/quicktime"),
            "webm" => ("video", "video/webm"),
            "ogv" => ("video", "video/ogg"),
            _ => return None,
        },
    )
}

pub(crate) fn serve(app: AppHandle, request: Request<Vec<u8>>, responder: UriSchemeResponder) {
    tauri::async_runtime::spawn(async move {
        let response = resolve(app, request).await.unwrap_or_else(|status| {
            Response::builder()
                .status(status)
                .body(Vec::new())
                .expect("valid status")
        });
        responder.respond(response);
    });
}

async fn resolve(
    app: AppHandle,
    request: Request<Vec<u8>>,
) -> Result<Response<Vec<u8>>, StatusCode> {
    if request.method() != Method::GET && request.method() != Method::HEAD {
        return Err(StatusCode::METHOD_NOT_ALLOWED);
    }
    let key = request.uri().path().trim_start_matches('/');
    let (list, key) = key
        .strip_prefix("favorites-")
        .map_or((List::History, key), |key| (List::Favorites, key));
    let mut parts = key.split('-');
    let session = parts.next().ok_or(StatusCode::NOT_FOUND)?;
    if session.parse::<u64>().is_err() {
        return Err(StatusCode::NOT_FOUND);
    }
    let id =
        parse_id(parts.next().ok_or(StatusCode::NOT_FOUND)?).map_err(|_| StatusCode::NOT_FOUND)?;
    let source = parts.next().ok_or(StatusCode::NOT_FOUND)?;
    if parts.next().is_some() {
        return Err(StatusCode::NOT_FOUND);
    }
    require(&app, session, list.view()).map_err(|_| StatusCode::FORBIDDEN)?;
    let session = session.to_owned();
    if source == "image" {
        let permit = THUMBNAILS
            .acquire()
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        require(&app, &session, list.view()).map_err(|_| StatusCode::FORBIDDEN)?;
        let image = app
            .state::<History>()
            .run(move |db| match get(db, list, id)? {
                Content::Image(bytes) => Ok(bytes),
                _ => Err(AppError::NotFound),
            })
            .await
            .map_err(|_| StatusCode::NOT_FOUND)?;
        let is_head = request.method() == Method::HEAD;
        let response =
            tauri::async_runtime::spawn_blocking(move || image_response(&image, is_head))
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
        drop(permit);
        require(&app, &session, list.view()).map_err(|_| StatusCode::FORBIDDEN)?;
        return Ok(response);
    }
    let index = source.parse::<usize>().map_err(|_| StatusCode::NOT_FOUND)?;
    let file = app
        .state::<History>()
        .run(move |db| match get(db, list, id)? {
            Content::Files(paths) => paths.into_iter().nth(index).ok_or(AppError::NotFound),
            _ => Err(AppError::NotFound),
        })
        .await
        .map_err(|_| StatusCode::NOT_FOUND)?;
    require(&app, &session, list.view()).map_err(|_| StatusCode::FORBIDDEN)?;
    let response = tauri::async_runtime::spawn_blocking(move || read(Path::new(&file), request))
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
    require(&app, &session, list.view()).map_err(|_| StatusCode::FORBIDDEN)?;
    Ok(response)
}

fn image_response(image: &[u8], head: bool) -> Result<Response<Vec<u8>>, StatusCode> {
    let bytes = crate::platform::clipboard::thumbnail(image)
        .map_err(|_| StatusCode::UNSUPPORTED_MEDIA_TYPE)?;
    Response::builder()
        .header(header::CONTENT_TYPE, "image/png")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::CONTENT_LENGTH, bytes.len())
        .body(if head { Vec::new() } else { bytes })
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

fn read(path: &Path, request: Request<Vec<u8>>) -> Result<Response<Vec<u8>>, StatusCode> {
    let (_, mime) = media_type(path).ok_or(StatusCode::UNSUPPORTED_MEDIA_TYPE)?;
    let canonical = fs::canonicalize(path).map_err(|_| StatusCode::NOT_FOUND)?;
    if media_type(&canonical) != media_type(path) {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    if !canonical
        .metadata()
        .is_ok_and(|metadata| metadata.is_file())
    {
        return Err(StatusCode::NOT_FOUND);
    }
    let mut file = File::open(canonical).map_err(|_| StatusCode::NOT_FOUND)?;
    let metadata = file.metadata().map_err(|_| StatusCode::NOT_FOUND)?;
    if !metadata.is_file() {
        return Err(StatusCode::NOT_FOUND);
    }
    let size = metadata.len();
    let mut response = Response::builder()
        .header(header::CONTENT_TYPE, mime)
        .header(header::ACCEPT_RANGES, "bytes")
        .header(header::CACHE_CONTROL, "no-store")
        .header("X-Content-Type-Options", "nosniff");
    let (start, length) = if let Some(value) = request.headers().get(header::RANGE) {
        let Some((start, end)) = value
            .to_str()
            .ok()
            .and_then(|value| byte_range(value, size))
        else {
            return response
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{size}"))
                .body(Vec::new())
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR);
        };
        response = response
            .status(StatusCode::PARTIAL_CONTENT)
            .header(header::CONTENT_RANGE, format!("bytes {start}-{end}/{size}"));
        (start, end + 1 - start)
    } else {
        if size > WHOLE_FILE_LIMIT && request.method() != Method::HEAD {
            return Err(StatusCode::PAYLOAD_TOO_LARGE);
        }
        (0, size)
    };
    let mut bytes = Vec::new();
    if request.method() != Method::HEAD {
        file.seek(SeekFrom::Start(start))
            .map_err(|_| StatusCode::NOT_FOUND)?;
        file.take(length)
            .read_to_end(&mut bytes)
            .map_err(|_| StatusCode::NOT_FOUND)?;
        if bytes.len() as u64 != length {
            return Err(StatusCode::NOT_FOUND);
        }
    }
    response
        .header(header::CONTENT_LENGTH, length)
        .body(bytes)
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

fn byte_range(value: &str, size: u64) -> Option<(u64, u64)> {
    if size == 0 || value.contains(',') {
        return None;
    }
    let (start, end) = value.strip_prefix("bytes=")?.split_once('-')?;
    if start.is_empty() {
        let suffix = end.parse::<u64>().ok()?.min(size).min(RANGE_LIMIT);
        return (suffix > 0).then_some((size - suffix, size - 1));
    }
    let start = start.parse::<u64>().ok()?;
    let end = if end.is_empty() {
        size - 1
    } else {
        end.parse::<u64>().ok()?.min(size - 1)
    };
    (start <= end).then_some((start, end.min(start.saturating_add(RANGE_LIMIT - 1))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tall_images_keep_their_aspect_ratio_in_inline_previews() {
        let source = image::DynamicImage::new_rgba8(300, 1200);
        let mut png = std::io::Cursor::new(Vec::new());
        source.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let response = image_response(png.get_ref(), false).unwrap();
        let thumbnail =
            image::load_from_memory_with_format(response.body(), image::ImageFormat::Png).unwrap();
        assert_eq!((thumbnail.width(), thumbnail.height()), (48, 192));
        assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
    }

    #[test]
    fn serves_real_media_and_limits_ranges() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("sample.WAV");
        fs::write(&path, b"1234567890").unwrap();
        let request = Request::builder()
            .header(header::RANGE, "bytes=2-4")
            .body(Vec::new())
            .unwrap();
        let response = read(&path, request).unwrap();
        assert_eq!(response.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(response.headers()[header::CONTENT_TYPE], "audio/wav");
        assert_eq!(response.headers()[header::CONTENT_RANGE], "bytes 2-4/10");
        assert_eq!(response.body(), b"345");
        assert_eq!(byte_range("bytes=-2", 10), Some((8, 9)));
        assert_eq!(
            byte_range("bytes=0-", RANGE_LIMIT * 2),
            Some((0, RANGE_LIMIT - 1))
        );
        assert_eq!(byte_range("bytes=10-", 10), None);
        assert_eq!(byte_range("bytes=0-1,2-3", 10), None);
    }
}
