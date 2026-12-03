pub(crate) mod apps;
mod desktop;
pub(crate) mod shortcut;
pub(crate) mod window;

pub(crate) use desktop::{on_main, open_settings, run, AppError, AppResult, PublicError};
