use serde::{Deserialize, Serialize};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "macos")]
pub(crate) use macos::*;
#[cfg(target_os = "windows")]
pub(crate) use windows::*;

pub(crate) const PRIVATE_FORMAT: &str = "io.vtools.launcher.clipboard";
pub(crate) const MAX_TEXT: usize = 128 * 1024;
pub(crate) const MAX_IMAGE: usize = 4 * 1024 * 1024;
pub(crate) const MAX_FILES: usize = 40;

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub(crate) enum Content {
    Text(String),
    Image(Vec<u8>),
    Files(Vec<String>),
}

pub(crate) struct Sample {
    pub sequence: u64,
    pub content: Option<Content>,
}

fn normalize_image(bytes: &[u8], format: image::ImageFormat) -> crate::core::AppResult<Vec<u8>> {
    png(decode_image(bytes, format)?)
}

pub(crate) fn thumbnail(bytes: &[u8]) -> crate::core::AppResult<Vec<u8>> {
    let image = decode_image(bytes, image::ImageFormat::Png)?;
    png(image.thumbnail(384, 192))
}

fn decode_image(
    bytes: &[u8],
    format: image::ImageFormat,
) -> crate::core::AppResult<image::DynamicImage> {
    use crate::core::AppError;
    if bytes.len() > MAX_IMAGE {
        return Err(AppError::InvalidInput);
    }
    let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().map_err(|_| AppError::Unavailable)
}

fn png(image: image::DynamicImage) -> crate::core::AppResult<Vec<u8>> {
    use crate::core::AppError;
    let mut bytes = std::io::Cursor::new(Vec::new());
    image
        .write_to(&mut bytes, image::ImageFormat::Png)
        .map_err(|_| AppError::Unavailable)?;
    let bytes = bytes.into_inner();
    if bytes.len() > MAX_IMAGE {
        return Err(AppError::InvalidInput);
    }
    Ok(bytes)
}
