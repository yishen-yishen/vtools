use std::{
    fs,
    io::{self, Write},
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

use super::{AppError, AppResult};
use crate::plugins::Preferences;

const DEFAULT_SHORTCUT: &str = if cfg!(target_os = "macos") {
    "Command+Space"
} else {
    "Ctrl+Space"
};
const RECOVERY_GAP: Duration = Duration::from_millis(850);

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
struct SavedSettings {
    schema_version: u32,
    revision: u32,
    shortcut: String,
    #[serde(default)]
    plugins: Preferences,
    #[serde(default)]
    start_at_login: bool,
    #[serde(default)]
    menu_bar_hidden: bool,
    #[serde(default)]
    app_dirs: Vec<String>,
}

impl Default for SavedSettings {
    fn default() -> Self {
        Self {
            schema_version: 1,
            revision: 0,
            shortcut: DEFAULT_SHORTCUT.to_owned(),
            plugins: Preferences::default(),
            start_at_login: false,
            menu_bar_hidden: false,
            app_dirs: Vec::new(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Settings {
    revision: u32,
    shortcut: String,
    registered: bool,
    issue: Option<AppError>,
    plugins: Preferences,
    start_at_login: bool,
    menu_bar_hidden: Option<bool>,
    app_dirs: Vec<String>,
    supports_app_dirs: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Patch {
    shortcut: Option<String>,
    plugins: Option<Preferences>,
    start_at_login: Option<bool>,
    menu_bar_hidden: Option<bool>,
}

#[derive(Default)]
struct State {
    saved: SavedSettings,
    active: Option<Shortcut>,
    last_press: Option<Instant>,
    storage: Option<PathBuf>,
    issue: Option<AppError>,
}

#[derive(Default)]
pub(crate) struct Shortcuts(Mutex<State>);

impl Shortcuts {
    pub fn initialize(&self, app: &AppHandle) {
        let mut state = State::default();
        if let Ok(root) = app.path().app_data_dir() {
            let path = root.join("settings.json");
            match fs::read(&path) {
                Ok(bytes) => match serde_json::from_slice::<SavedSettings>(&bytes) {
                    Ok(saved) if saved.schema_version == 1 && parse(&saved.shortcut).is_ok() => {
                        state.saved = saved;
                        state.storage = Some(path);
                    }
                    _ => state.issue = Some(AppError::StorageError),
                },
                Err(err) if err.kind() == io::ErrorKind::NotFound => state.storage = Some(path),
                Err(_) => state.issue = Some(AppError::StorageError),
            }
        } else {
            state.issue = Some(AppError::StorageError);
        }
        let key = parse(&state.saved.shortcut).expect("validated shortcut");
        if app.global_shortcut().register(key).is_ok() {
            state.active = Some(key);
        } else if state.issue.is_none() {
            state.issue = Some(AppError::HotkeyConflict);
        }
        *self.0.lock().unwrap() = state;
    }

    pub fn reset_latch(&self) {
        self.0.lock().unwrap().last_press = None;
    }

    pub fn revision(&self) -> u32 {
        self.0.lock().unwrap().saved.revision
    }

    pub fn app_dirs(&self) -> Vec<String> {
        self.0.lock().unwrap().saved.app_dirs.clone()
    }

    pub fn change_app_dirs(
        &self,
        app: &AppHandle,
        expected: u32,
        paths: Vec<String>,
    ) -> AppResult<Settings> {
        if paths.len() > 16 {
            return Err(AppError::InvalidInput);
        }
        let (mut next, path) = {
            let state = self.0.lock().unwrap();
            if state.saved.revision != expected {
                return Err(AppError::StaleRevision);
            }
            (
                state.saved.clone(),
                state.storage.clone().ok_or(AppError::StorageError)?,
            )
        };
        next.app_dirs = paths;
        next.revision = next.revision.checked_add(1).ok_or(AppError::StorageError)?;
        write_settings(&path, &next).map_err(|_| AppError::StorageError)?;
        self.0.lock().unwrap().saved = next;
        app.state::<crate::core::apps::Registry>().request_refresh();
        Ok(self.snapshot(app))
    }

    pub fn preferences(&self) -> Preferences {
        self.0.lock().unwrap().saved.plugins.clone()
    }

    pub fn snapshot(&self, app: &AppHandle) -> Settings {
        use tauri_plugin_autostart::ManagerExt;
        let mut settings = self.0.lock().unwrap().snapshot();
        settings.start_at_login = app
            .autolaunch()
            .is_enabled()
            .unwrap_or(settings.start_at_login);
        settings
    }

    pub fn menu_bar_hidden(&self) -> bool {
        self.0.lock().unwrap().saved.menu_bar_hidden
    }

    // Called only on the main thread. The release edge unlocks the shortcut. A
    // long quiet interval also unlocks it if sleep or a lock screen swallowed release.
    pub fn accept_edge(&self, key: Shortcut, edge: ShortcutState) -> bool {
        let mut state = self.0.lock().unwrap();
        if state.active != Some(key) {
            return false;
        }
        if edge == ShortcutState::Released {
            state.last_press = None;
            return false;
        }
        let now = Instant::now();
        let accepted = state
            .last_press
            .is_none_or(|last| now.duration_since(last) >= RECOVERY_GAP);
        state.last_press = Some(now);
        accepted
    }

    pub fn update(
        &self,
        app: &AppHandle,
        expected_revision: u32,
        patch: Patch,
    ) -> AppResult<Settings> {
        use tauri_plugin_autostart::ManagerExt;
        if let Some(plugins) = &patch.plugins {
            plugins.validate()?;
        }
        let (old, next, path, key, previous_autostart, menu_bar_change) = {
            let state = self.0.lock().unwrap();
            if expected_revision != state.saved.revision {
                return Err(AppError::StaleRevision);
            }
            let mut next = state.saved.clone();
            let key = patch.shortcut.as_deref().map(parse).transpose()?;
            let changed_key = key.filter(|key| state.active != Some(*key));
            if let Some(shortcut) = patch.shortcut.filter(|_| changed_key.is_some()) {
                next.shortcut = shortcut.trim().to_owned();
            }
            if let Some(plugins) = patch.plugins {
                next.plugins = plugins;
            }
            if let Some(start_at_login) = patch.start_at_login {
                next.start_at_login = start_at_login;
            }
            let menu_bar_change = patch
                .menu_bar_hidden
                .filter(|hidden| *hidden != next.menu_bar_hidden);
            if let Some(hidden) = menu_bar_change {
                next.menu_bar_hidden = hidden;
            }
            if changed_key.is_none()
                && next.plugins == state.saved.plugins
                && patch.start_at_login.is_none()
                && menu_bar_change.is_none()
            {
                return Ok(state.snapshot());
            }
            let path = state.storage.clone().ok_or(AppError::StorageError)?;
            next.revision = next.revision.checked_add(1).ok_or(AppError::StorageError)?;
            (
                state.active,
                next,
                path,
                changed_key,
                state.saved.start_at_login,
                menu_bar_change,
            )
        };

        let global = app.global_shortcut();
        let mut registered_new = false;
        if let Some(key) = key {
            if !global.is_registered(key) {
                global.register(key).map_err(|_| AppError::HotkeyConflict)?;
                registered_new = true;
            }
        }
        let autostart = app.autolaunch();
        let autostart_before = autostart.is_enabled().unwrap_or(previous_autostart);
        let update_start = |enabled| {
            if enabled {
                autostart.enable()
            } else {
                autostart.disable()
            }
        };
        let autostart_changed =
            patch.start_at_login.is_some() && next.start_at_login != autostart_before;
        let mut menu_bar_applied = false;
        let commit = (|| {
            if autostart_changed {
                update_start(next.start_at_login).map_err(|_| AppError::Unavailable)?;
            }
            if let Some(hidden) = menu_bar_change {
                super::desktop::set_menu_bar_hidden(app, hidden)?;
                menu_bar_applied = true;
            }
            write_settings(&path, &next).map_err(|_| AppError::StorageError)
        })();
        if let Err(error) = commit {
            if let Some(hidden) = menu_bar_change.filter(|_| menu_bar_applied) {
                let _ = super::desktop::set_menu_bar_hidden(app, !hidden);
            }
            if autostart_changed {
                let _ = update_start(autostart_before);
            }
            if let Some(key) = key.filter(|_| registered_new) {
                let _ = global.unregister(key);
            }
            return Err(error);
        }

        let mut state = self.0.lock().unwrap();
        state.saved = next;
        if let Some(key) = key {
            drop(state);
            let issue = old
                .filter(|old| global.unregister(*old).is_err())
                .map(|_| AppError::Unavailable);
            state = self.0.lock().unwrap();
            state.active = Some(key);
            state.last_press = None;
            state.issue = issue;
        }
        Ok(state.snapshot())
    }
}

impl State {
    fn snapshot(&self) -> Settings {
        Settings {
            revision: self.saved.revision,
            shortcut: self.saved.shortcut.clone(),
            registered: self.active.is_some(),
            issue: self.issue,
            plugins: self.saved.plugins.clone(),
            start_at_login: self.saved.start_at_login,
            menu_bar_hidden: cfg!(target_os = "macos").then_some(self.saved.menu_bar_hidden),
            app_dirs: self.saved.app_dirs.clone(),
            supports_app_dirs: cfg!(target_os = "macos"),
        }
    }
}

fn parse(value: &str) -> AppResult<Shortcut> {
    if value.len() > 64 {
        return Err(AppError::InvalidInput);
    }
    let key: Shortcut = value.trim().parse().map_err(|_| AppError::InvalidInput)?;
    if !key
        .mods
        .intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER)
    {
        return Err(AppError::InvalidInput);
    }
    Ok(key)
}

fn write_settings(path: &std::path::Path, settings: &SavedSettings) -> io::Result<()> {
    let parent = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer(file.as_file_mut(), settings)?;
    file.flush()?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn held_key_only_triggers_on_first_press_until_released() {
        let shortcuts = Shortcuts::default();
        let key = parse(DEFAULT_SHORTCUT).unwrap();
        shortcuts.0.lock().unwrap().active = Some(key);
        assert!(shortcuts.accept_edge(key, ShortcutState::Pressed));
        assert!(!shortcuts.accept_edge(key, ShortcutState::Pressed));
        assert!(!shortcuts.accept_edge(key, ShortcutState::Released));
        assert!(shortcuts.accept_edge(key, ShortcutState::Pressed));
    }

    #[test]
    fn settings_patch_accepts_the_frontend_login_toggle() {
        for enabled in [true, false] {
            let patch: Patch = serde_json::from_value(serde_json::json!({
                "startAtLogin": enabled
            }))
            .unwrap();

            assert_eq!(patch.start_at_login, Some(enabled));
            assert!(patch.shortcut.is_none());
            assert!(patch.plugins.is_none());
        }
    }

    #[test]
    fn menu_bar_setting_defaults_to_visible_and_round_trips() {
        let existing: SavedSettings = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1,
            "revision": 0,
            "shortcut": DEFAULT_SHORTCUT
        }))
        .unwrap();
        assert!(!existing.menu_bar_hidden);
        let patch: Patch =
            serde_json::from_value(serde_json::json!({"menuBarHidden": true})).unwrap();
        let updated = SavedSettings {
            menu_bar_hidden: patch.menu_bar_hidden.unwrap(),
            ..existing
        };
        let persisted = serde_json::to_value(updated).unwrap();
        assert_eq!(persisted["menuBarHidden"], true);
    }

    #[test]
    fn replaces_the_settings_file_with_the_new_revision() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("settings.json");
        write_settings(&path, &SavedSettings::default()).unwrap();
        let next = SavedSettings {
            revision: 1,
            shortcut: "Ctrl+Shift+Space".into(),
            ..SavedSettings::default()
        };
        write_settings(&path, &next).unwrap();

        let saved: SavedSettings = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(saved.schema_version, 1);
        assert_eq!(saved.revision, 1);
        assert_eq!(saved.shortcut, next.shortcut);
    }

    #[test]
    fn rejects_bare_keys_and_allows_default() {
        assert_eq!(parse("Space"), Err(AppError::InvalidInput));
        assert!(parse(DEFAULT_SHORTCUT).is_ok());
    }
}
