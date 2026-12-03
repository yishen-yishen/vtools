pub(crate) mod clipboard;
pub(crate) mod translation;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::core::{
    shortcut::Shortcuts,
    window::{Launcher, View},
    AppError, AppResult,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Account {
    #[default]
    Free,
    Pro,
}

#[derive(Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Preferences {
    pub translation_enabled: bool,
    pub clipboard_enabled: bool,
    pub clipboard_capture: bool,
    pub account: Account,
    pub target_language: String,
    pub excluded_apps: Vec<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            translation_enabled: true,
            clipboard_enabled: true,
            clipboard_capture: false,
            account: Account::Free,
            target_language: "ZH-HANS".into(),
            excluded_apps: Vec::new(),
        }
    }
}

impl Preferences {
    pub fn validate(&self) -> AppResult<()> {
        if !translation::valid_target(&self.target_language)
            || self.excluded_apps.len() > 80
            || self
                .excluded_apps
                .iter()
                .any(|id| id.trim().is_empty() || id.len() > 256 || id.contains('\0'))
        {
            return Err(AppError::InvalidInput);
        }
        Ok(())
    }

    pub fn allows(&self, view: View) -> bool {
        match view {
            View::Search => true,
            View::Translation => self.translation_enabled,
            View::Clipboard => self.clipboard_enabled,
        }
    }
}

pub(crate) struct Command {
    pub id: &'static str,
    pub title: &'static str,
    pub aliases: &'static [&'static str],
    pub view: Option<View>,
}

pub(crate) const COMMANDS: &[Command] = &[
    Command {
        id: "command:settings",
        title: "打开设置",
        aliases: &["设置", "settings", "preferences"],
        view: None,
    },
    Command {
        id: "translation.open",
        title: "翻译",
        aliases: &["translate", "translation", "fanyi", "fy"],
        view: Some(View::Translation),
    },
    Command {
        id: "clipboard.history",
        title: "剪贴板历史",
        aliases: &["clipboard", "history", "jianqieban", "jqb"],
        view: Some(View::Clipboard),
    },
];

pub(crate) fn require(app: &AppHandle, session: &str, view: View) -> AppResult<Preferences> {
    app.state::<Launcher>().require_view(session, view)?;
    let preferences = app.state::<Shortcuts>().preferences();
    if !preferences.allows(view) {
        return Err(AppError::Unavailable);
    }
    Ok(preferences)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn command_ids_are_unique_and_capture_is_opt_in() {
        let mut ids = std::collections::HashSet::new();
        assert!(COMMANDS.iter().all(|command| ids.insert(command.id)));
        assert!(!Preferences::default().clipboard_capture);
    }
}
