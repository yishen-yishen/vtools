pub(crate) mod apps;
mod desktop;
pub(crate) mod shortcut;
pub(crate) mod window;

#[cfg(target_os = "macos")]
pub(crate) use desktop::dispatch_shortcut;
pub(crate) use desktop::{on_main, open_settings, run, AppError, AppResult, PublicError};
