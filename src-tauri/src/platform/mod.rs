pub(crate) mod apps;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub(crate) use macos::*;

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub(crate) use windows::*;

#[cfg(target_os = "windows")]
pub(crate) fn start_modifier_monitor(_: &tauri::AppHandle, _: bool) -> crate::core::AppResult<()> {
    Err(crate::core::AppError::InvalidInput)
}

#[cfg(target_os = "windows")]
pub(crate) fn stop_modifier_monitor() {}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
compile_error!("VTools targets macOS and Windows.");

pub(crate) mod clipboard;
pub(crate) mod credentials;
