pub(crate) mod apps;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::*;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub(crate) use windows::*;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
compile_error!("VTools targets macOS and Windows.");

pub(crate) mod clipboard;
pub(crate) mod credentials;
