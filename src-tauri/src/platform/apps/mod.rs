use std::{
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use serde::{Deserialize, Serialize};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "macos")]
pub(crate) use macos::*;
#[cfg(target_os = "windows")]
pub(crate) use windows::*;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", content = "value", rename_all = "camelCase")]
pub(crate) enum Target {
    #[cfg(target_os = "macos")]
    Bundle(Vec<u8>),
    #[cfg(target_os = "windows")]
    Shortcut(Vec<u16>),
    #[cfg(target_os = "windows")]
    Shell(Vec<u16>),
}

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Candidate {
    pub name: String,
    pub aliases: Vec<String>,
    pub context: String,
    pub target: Target,
    pub fingerprint: String,
    #[serde(default)]
    pub identity_hint: Option<String>,
}

pub(crate) struct SourceScan {
    pub source: String,
    pub apps: Vec<Candidate>,
    pub complete: bool,
}

pub(super) fn files(
    root: &Path,
    extension: &str,
    max_depth: u8,
    include_symlinks: bool,
) -> (Vec<PathBuf>, bool) {
    let mut paths = Vec::new();
    let mut dirs = vec![(root.to_owned(), 0)];
    let mut complete = true;
    let mut remaining = 20_000u32;
    while let Some((dir, depth)) = dirs.pop() {
        let children = match fs::read_dir(&dir) {
            Ok(children) => children,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound && depth == 0 => continue,
            Err(_) => {
                complete = false;
                continue;
            }
        };
        for child in children {
            if remaining == 0 {
                return (paths, false);
            }
            remaining -= 1;
            let Ok(child) = child else {
                complete = false;
                continue;
            };
            let Ok(kind) = child.file_type() else {
                complete = false;
                continue;
            };
            if kind.is_symlink() && !include_symlinks {
                continue;
            }
            let path = child.path();
            if path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
            {
                paths.push(path);
            } else if kind.is_dir()
                && depth < max_depth
                && !path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
            {
                dirs.push((path, depth + 1));
            }
        }
    }
    (paths, complete)
}

pub(super) fn fingerprint(path: &Path) -> String {
    fs::metadata(path)
        .ok()
        .map(|meta| {
            let stamp = meta
                .modified()
                .ok()
                .and_then(|time| time.duration_since(UNIX_EPOCH).ok());
            format!(
                "{}:{}",
                meta.len(),
                stamp.map(|stamp| stamp.as_nanos()).unwrap_or(0)
            )
        })
        .unwrap_or_default()
}

fn encode_png(icon: image::DynamicImage) -> crate::core::AppResult<Vec<u8>> {
    let mut out = std::io::Cursor::new(Vec::new());
    icon.write_to(&mut out, image::ImageFormat::Png)
        .map_err(|_| crate::core::AppError::Unavailable)?;
    Ok(out.into_inner())
}
