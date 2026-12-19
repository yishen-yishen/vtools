pub(crate) mod clipboard;
#[cfg(target_os = "macos")]
pub(crate) mod screenshot;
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
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Preferences {
    pub translation_enabled: bool,
    pub account: Account,
    pub target_language: String,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            translation_enabled: true,
            account: Account::Free,
            target_language: "ZH-HANS".into(),
        }
    }
}

impl Preferences {
    pub fn validate(&self) -> AppResult<()> {
        if !translation::valid_target(&self.target_language) {
            return Err(AppError::InvalidInput);
        }
        Ok(())
    }

    pub fn allows(&self, view: View) -> bool {
        match view {
            View::Search
            | View::Clipboard
            | View::ClipboardFavorites
            | View::Shutdown
            | View::Sleep => true,
            View::Translation => self.translation_enabled,
            View::ScreenshotTranslation => cfg!(target_os = "macos") && self.translation_enabled,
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
        id: "command:shutdown",
        title: "关机",
        aliases: &["gj", "关机", "guanji"],
        view: Some(View::Shutdown),
    },
    Command {
        id: "command:sleep",
        title: "睡眠",
        aliases: &["sleep", "sm"],
        view: Some(View::Sleep),
    },
    Command {
        id: "translation.open",
        title: "翻译",
        aliases: &["translate", "translation", "fanyi", "fy"],
        view: Some(View::Translation),
    },
    #[cfg(target_os = "macos")]
    Command {
        id: "translation.screenshot",
        title: "截图翻译",
        aliases: &["screenshot translation", "ocr", "jietufanyi", "jtfy"],
        view: Some(View::ScreenshotTranslation),
    },
    Command {
        id: "clipboard.history",
        title: "剪贴板历史",
        aliases: &["clipboard", "history", "jianqieban", "jqb"],
        view: Some(View::Clipboard),
    },
    Command {
        id: "clipboard.favorites",
        title: "剪贴板收藏",
        aliases: &["clipboard favorites", "favorites", "收藏", "shoucang", "sc"],
        view: Some(View::ClipboardFavorites),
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
    fn command_ids_are_unique() {
        let mut ids = std::collections::HashSet::new();
        assert!(COMMANDS.iter().all(|command| ids.insert(command.id)));
    }
}
