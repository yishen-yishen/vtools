use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{self, Write},
    path::PathBuf,
    sync::Mutex,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

use super::{window::View, AppError, AppResult};
use crate::plugins::{Preferences, COMMANDS};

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
    plugin_shortcuts: BTreeMap<String, String>,
    #[serde(default)]
    plugins: Preferences,
    #[serde(default)]
    start_at_login: bool,
    #[serde(default)]
    menu_bar_hidden: bool,
    #[serde(default)]
    dock_hidden: bool,
    #[serde(default)]
    app_dirs: Vec<String>,
}

impl Default for SavedSettings {
    fn default() -> Self {
        Self {
            schema_version: 1,
            revision: 0,
            shortcut: DEFAULT_SHORTCUT.to_owned(),
            plugin_shortcuts: BTreeMap::new(),
            plugins: Preferences::default(),
            start_at_login: false,
            menu_bar_hidden: false,
            dock_hidden: false,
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
    modifier_monitor_issue: Option<AppError>,
    plugin_shortcuts: Vec<PluginShortcut>,
    issue: Option<AppError>,
    plugins: Preferences,
    start_at_login: bool,
    menu_bar_hidden: Option<bool>,
    dock_hidden: Option<bool>,
    app_dirs: Vec<String>,
    supports_app_dirs: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Patch {
    shortcut: Option<String>,
    plugin_shortcut: Option<PluginShortcutPatch>,
    plugins: Option<Preferences>,
    start_at_login: Option<bool>,
    menu_bar_hidden: Option<bool>,
    dock_hidden: Option<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PluginShortcut {
    id: &'static str,
    title: &'static str,
    keywords: &'static [&'static str],
    enabled: bool,
    shortcut: Option<String>,
    registered: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PluginShortcutPatch {
    id: String,
    shortcut: Option<String>,
}

struct Binding {
    key: Key,
    last_press: Option<Instant>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Key {
    Combination(Shortcut),
    DoubleTap(Modifier),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Modifier {
    Command,
    Control,
    Option,
    Shift,
}

impl Key {
    fn combination(self) -> Option<Shortcut> {
        match self {
            Self::Combination(key) => Some(key),
            Self::DoubleTap(_) => None,
        }
    }
}

#[derive(Default)]
struct State {
    saved: SavedSettings,
    active: HashMap<View, Binding>,
    recording: bool,
    modifier_monitor: bool,
    modifier_monitor_issue: Option<AppError>,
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
        let global = app.global_shortcut();
        for (view, value) in state.saved.bindings() {
            let Ok(key) = parse(value) else {
                continue;
            };
            let registered = match key {
                Key::Combination(key) => !global.is_registered(key) && global.register(key).is_ok(),
                Key::DoubleTap(_) => !state.active.values().any(|binding| binding.key == key),
            };
            if registered {
                state.active.insert(
                    view,
                    Binding {
                        key,
                        last_press: None,
                    },
                );
            } else if view == View::Search && state.issue.is_none() {
                state.issue = Some(AppError::HotkeyConflict);
            }
        }
        *self.0.lock().unwrap() = state;
        self.retry_modifier_monitor(app);
    }

    // Called on the main thread at startup and when settings are refreshed.
    pub fn retry_modifier_monitor(&self, app: &AppHandle) {
        {
            let state = self.0.lock().unwrap();
            if state.modifier_monitor
                || !state
                    .active
                    .values()
                    .any(|binding| matches!(binding.key, Key::DoubleTap(_)))
            {
                return;
            }
        }
        let result = crate::platform::start_modifier_monitor(app, false);
        let mut state = self.0.lock().unwrap();
        state.modifier_monitor = result.is_ok();
        state.modifier_monitor_issue = result.err();
    }

    pub fn reset_latch(&self) {
        for binding in self.0.lock().unwrap().active.values_mut() {
            binding.last_press = None;
        }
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

    #[cfg(target_os = "macos")]
    pub fn dock_hidden(&self) -> bool {
        self.0.lock().unwrap().saved.dock_hidden
    }

    pub fn set_recording(&self, recording: bool) {
        let mut state = self.0.lock().unwrap();
        if state.recording != recording {
            state.recording = recording;
            #[cfg(target_os = "macos")]
            crate::platform::reset_modifier_monitor();
        }
    }

    pub fn is_recording(&self) -> bool {
        self.0.lock().unwrap().recording
    }

    #[cfg(target_os = "macos")]
    pub fn double_tap_target(&self, modifier: Modifier) -> Option<View> {
        let state = self.0.lock().unwrap();
        if state.recording || !state.modifier_monitor {
            return None;
        }
        state
            .active
            .iter()
            .find_map(|(&view, binding)| (binding.key == Key::DoubleTap(modifier)).then_some(view))
    }

    // Called only on the main thread. The release edge unlocks the shortcut. A
    // long quiet interval also unlocks it if sleep or a lock screen swallowed release.
    pub fn accept_edge(&self, key: Shortcut, edge: ShortcutState) -> Option<View> {
        let mut state = self.0.lock().unwrap();
        let (&view, binding) = state
            .active
            .iter_mut()
            .find(|(_, binding)| binding.key == Key::Combination(key))?;
        if edge == ShortcutState::Released {
            binding.last_press = None;
            return None;
        }
        let now = Instant::now();
        let accepted = binding
            .last_press
            .is_none_or(|last| now.duration_since(last) >= RECOVERY_GAP);
        binding.last_press = Some(now);
        accepted.then_some(view)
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
        if patch.dock_hidden.is_some() && !cfg!(target_os = "macos") {
            return Err(AppError::Unavailable);
        }
        let (
            hotkey,
            next,
            path,
            previous_autostart,
            menu_bar_change,
            dock_change,
            modifier_monitor,
        ) = {
            let state = self.0.lock().unwrap();
            if expected_revision != state.saved.revision {
                return Err(AppError::StaleRevision);
            }
            let mut next = state.saved.clone();
            let requested = match (patch.shortcut, patch.plugin_shortcut) {
                (Some(_), Some(_)) => return Err(AppError::InvalidInput),
                (Some(shortcut), None) => Some((View::Search, None, Some(shortcut))),
                (None, Some(change)) => {
                    let (id, view) = COMMANDS
                        .iter()
                        .find_map(|command| {
                            (command.id == change.id).then_some((command.id, command.view?))
                        })
                        .ok_or(AppError::InvalidInput)?;
                    Some((view, Some(id), change.shortcut))
                }
                (None, None) => None,
            };
            let mut hotkey = None;
            if let Some((view, id, shortcut)) = requested {
                let key = shortcut.as_deref().map(parse).transpose()?;
                if !cfg!(target_os = "macos") && matches!(key, Some(Key::DoubleTap(_))) {
                    return Err(AppError::InvalidInput);
                }
                let old = state.active.get(&view).map(|binding| binding.key);
                if let Some(key) = key {
                    state.saved.check_conflict(view, key)?;
                }
                let current = state
                    .saved
                    .bindings()
                    .find_map(|(target, value)| (target == view).then_some(value));
                let needs_monitor =
                    matches!(key, Some(Key::DoubleTap(_))) && !state.modifier_monitor;
                if needs_monitor || key != old || current.map(parse).transpose() != Ok(key) {
                    hotkey = Some((view, old, key));
                    match (id, shortcut) {
                        (None, Some(value)) => next.shortcut = value.trim().to_owned(),
                        (Some(id), Some(value)) => {
                            next.plugin_shortcuts
                                .insert(id.to_owned(), value.trim().to_owned());
                        }
                        (Some(id), None) => {
                            next.plugin_shortcuts.remove(id);
                        }
                        (None, None) => unreachable!("launcher shortcut cannot be cleared"),
                    }
                }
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
            let dock_change = patch
                .dock_hidden
                .filter(|hidden| *hidden != next.dock_hidden);
            if let Some(hidden) = dock_change {
                next.dock_hidden = hidden;
            }
            if hotkey.is_none()
                && next.plugins == state.saved.plugins
                && patch.start_at_login.is_none()
                && menu_bar_change.is_none()
                && dock_change.is_none()
            {
                return Ok(state.snapshot());
            }
            let path = state.storage.clone().ok_or(AppError::StorageError)?;
            next.revision = next.revision.checked_add(1).ok_or(AppError::StorageError)?;
            (
                hotkey,
                next,
                path,
                state.saved.start_at_login,
                menu_bar_change,
                dock_change,
                state.modifier_monitor,
            )
        };

        let global = app.global_shortcut();
        let mut registered_new = None;
        if let Some(key) = hotkey
            .filter(|(_, old, key)| old != key)
            .and_then(|(_, _, key)| key.and_then(Key::combination))
        {
            if !global.is_registered(key) {
                global.register(key).map_err(|_| AppError::HotkeyConflict)?;
                registered_new = Some(key);
            }
        }
        let monitor_attempt =
            if !modifier_monitor && matches!(hotkey, Some((_, _, Some(Key::DoubleTap(_))))) {
                Some(crate::platform::start_modifier_monitor(app, true))
            } else {
                None
            };
        let started_monitor = matches!(monitor_attempt, Some(Ok(())));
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
        let mut dock_applied = false;
        let commit = (|| {
            if autostart_changed {
                update_start(next.start_at_login).map_err(|_| AppError::Unavailable)?;
            }
            if let Some(hidden) = menu_bar_change {
                super::desktop::set_menu_bar_hidden(app, hidden)?;
                menu_bar_applied = true;
            }
            if let Some(hidden) = dock_change {
                super::desktop::set_dock_hidden(hidden)?;
                dock_applied = true;
            }
            write_settings(&path, &next).map_err(|_| AppError::StorageError)
        })();
        if let Err(error) = commit {
            if let Some(hidden) = dock_change.filter(|_| dock_applied) {
                let _ = super::desktop::set_dock_hidden(!hidden);
            }
            if let Some(hidden) = menu_bar_change.filter(|_| menu_bar_applied) {
                let _ = super::desktop::set_menu_bar_hidden(app, !hidden);
            }
            if autostart_changed {
                let _ = update_start(autostart_before);
            }
            if let Some(key) = registered_new {
                let _ = global.unregister(key);
            }
            if started_monitor {
                crate::platform::stop_modifier_monitor();
            }
            return Err(error);
        }

        let mut state = self.0.lock().unwrap();
        state.saved = next;
        if let Some(attempt) = monitor_attempt {
            state.modifier_monitor = attempt.is_ok();
            state.modifier_monitor_issue = attempt.err();
        }
        if let Some((view, old, key)) = hotkey {
            state.active.remove(&view);
            if let Some(key) = key {
                state.active.insert(
                    view,
                    Binding {
                        key,
                        last_press: None,
                    },
                );
            }
            if state.modifier_monitor
                && !state
                    .active
                    .values()
                    .any(|binding| matches!(binding.key, Key::DoubleTap(_)))
            {
                crate::platform::stop_modifier_monitor();
                state.modifier_monitor = false;
                state.modifier_monitor_issue = None;
            }
            drop(state);
            let issue = old
                .filter(|old| Some(*old) != key)
                .and_then(Key::combination)
                .filter(|old| global.unregister(*old).is_err())
                .map(|_| AppError::Unavailable);
            state = self.0.lock().unwrap();
            if view == View::Search || issue.is_some() {
                state.issue = issue;
            }
        }
        Ok(state.snapshot())
    }
}

impl SavedSettings {
    fn bindings(&self) -> impl Iterator<Item = (View, &str)> {
        std::iter::once((View::Search, self.shortcut.as_str())).chain(COMMANDS.iter().filter_map(
            |command| {
                Some((
                    command.view?,
                    self.plugin_shortcuts.get(command.id)?.as_str(),
                ))
            },
        ))
    }

    fn check_conflict(&self, view: View, key: Key) -> AppResult<()> {
        if self
            .bindings()
            .any(|(other, value)| other != view && parse(value) == Ok(key))
        {
            return Err(AppError::HotkeyConflict);
        }
        Ok(())
    }
}

impl State {
    fn is_registered(&self, view: View) -> bool {
        self.active
            .get(&view)
            .is_some_and(|binding| binding.key.combination().is_some() || self.modifier_monitor)
    }

    fn snapshot(&self) -> Settings {
        Settings {
            revision: self.saved.revision,
            shortcut: self.saved.shortcut.clone(),
            registered: self.is_registered(View::Search),
            modifier_monitor_issue: self.modifier_monitor_issue,
            plugin_shortcuts: COMMANDS
                .iter()
                .filter_map(|command| {
                    let view = command.view?;
                    Some(PluginShortcut {
                        id: command.id,
                        title: command.title,
                        keywords: command.aliases,
                        enabled: self.saved.plugins.allows(view),
                        shortcut: self.saved.plugin_shortcuts.get(command.id).cloned(),
                        registered: self.is_registered(view),
                    })
                })
                .collect(),
            issue: self.issue,
            plugins: self.saved.plugins.clone(),
            start_at_login: self.saved.start_at_login,
            menu_bar_hidden: cfg!(target_os = "macos").then_some(self.saved.menu_bar_hidden),
            dock_hidden: cfg!(target_os = "macos").then_some(self.saved.dock_hidden),
            app_dirs: self.saved.app_dirs.clone(),
            supports_app_dirs: cfg!(target_os = "macos"),
        }
    }
}

fn parse(value: &str) -> AppResult<Key> {
    if value.len() > 64 {
        return Err(AppError::InvalidInput);
    }
    let value = value.trim();
    if let Some(modifier) = value.strip_prefix("DoubleTap:") {
        return Ok(Key::DoubleTap(match modifier {
            "Command" => Modifier::Command,
            "Ctrl" => Modifier::Control,
            "Alt" => Modifier::Option,
            "Shift" => Modifier::Shift,
            _ => return Err(AppError::InvalidInput),
        }));
    }
    let key: Shortcut = value.parse().map_err(|_| AppError::InvalidInput)?;
    use tauri_plugin_global_shortcut::Code::*;
    let bare_function_key = key.mods.is_empty()
        && matches!(
            key.key,
            F1 | F2
                | F3
                | F4
                | F5
                | F6
                | F7
                | F8
                | F9
                | F10
                | F11
                | F12
                | F13
                | F14
                | F15
                | F16
                | F17
                | F18
                | F19
                | F20
                | F21
                | F22
                | F23
                | F24
        );
    if !bare_function_key
        && !key
            .mods
            .intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER)
    {
        return Err(AppError::InvalidInput);
    }
    Ok(Key::Combination(key))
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
        shortcuts.0.lock().unwrap().active.insert(
            View::Search,
            Binding {
                key,
                last_press: None,
            },
        );
        assert_eq!(
            shortcuts.accept_edge(key.combination().unwrap(), ShortcutState::Pressed),
            Some(View::Search)
        );
        assert_eq!(
            shortcuts.accept_edge(key.combination().unwrap(), ShortcutState::Pressed),
            None
        );
        assert_eq!(
            shortcuts.accept_edge(key.combination().unwrap(), ShortcutState::Released),
            None
        );
        assert_eq!(
            shortcuts.accept_edge(key.combination().unwrap(), ShortcutState::Pressed),
            Some(View::Search)
        );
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
    fn saved_double_tap_keeps_its_binding_and_needs_a_monitor_to_trigger() {
        let mut saved = SavedSettings::default();
        saved
            .plugin_shortcuts
            .insert("translation.open".into(), "DoubleTap:Command".into());
        let saved: SavedSettings =
            serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
        let key = parse(&saved.plugin_shortcuts["translation.open"]).unwrap();
        assert_eq!(key, Key::DoubleTap(Modifier::Command));
        assert_eq!(
            saved.check_conflict(View::Search, key),
            Err(AppError::HotkeyConflict)
        );
        assert!(saved
            .check_conflict(View::Search, parse("Command+Space").unwrap())
            .is_ok());

        let shortcuts = Shortcuts::default();
        let mut state = shortcuts.0.lock().unwrap();
        state.saved = saved;
        state.active.insert(
            View::Translation,
            Binding {
                key,
                last_press: None,
            },
        );
        assert!(!state.is_registered(View::Translation));
        state.modifier_monitor = true;
        assert!(state.is_registered(View::Translation));
        #[cfg(target_os = "macos")]
        {
            drop(state);
            assert_eq!(
                shortcuts.double_tap_target(Modifier::Command),
                Some(View::Translation)
            );
            shortcuts.set_recording(true);
            assert_eq!(shortcuts.double_tap_target(Modifier::Command), None);
        }
    }

    #[test]
    fn legacy_clipboard_preferences_load_without_reserializing_removed_fields() {
        let settings: SavedSettings = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 2, "shortcut": DEFAULT_SHORTCUT,
            "plugins": {
                "clipboardEnabled": false, "clipboardCapture": false, "excludedApps": ["app"],
                "translationEnabled": false, "account": "pro", "targetLanguage": "EN-US"
            }
        }))
        .unwrap();
        assert!(settings.plugins.allows(View::Clipboard));
        assert!(!settings.plugins.allows(View::Translation));
        assert!(settings.plugin_shortcuts.is_empty());
        assert_eq!(
            serde_json::to_value(settings).unwrap()["plugins"],
            serde_json::json!({
                "translationEnabled": false, "account": "pro", "targetLanguage": "EN-US"
            })
        );
    }

    #[test]
    fn plugin_shortcuts_have_independent_edges_and_reject_duplicate_bindings() {
        let shortcuts = Shortcuts::default();
        let clipboard = parse("Ctrl+Shift+V").unwrap();
        let favorites = parse("Ctrl+Shift+B").unwrap();
        let translation = parse("Alt+Shift+T").unwrap();
        {
            let mut state = shortcuts.0.lock().unwrap();
            state
                .saved
                .plugin_shortcuts
                .insert("clipboard.history".into(), "Ctrl+Shift+V".into());
            state
                .saved
                .plugin_shortcuts
                .insert("clipboard.favorites".into(), "Ctrl+Shift+B".into());
            assert!(
                state
                    .saved
                    .bindings()
                    .any(|(view, key)| view == View::ClipboardFavorites
                        && parse(key) == Ok(favorites))
            );
            assert_eq!(
                state
                    .saved
                    .check_conflict(View::ClipboardFavorites, clipboard),
                Err(AppError::HotkeyConflict)
            );
            assert_eq!(
                state.saved.check_conflict(View::Translation, clipboard),
                Err(AppError::HotkeyConflict)
            );
            assert_eq!(
                state.saved.check_conflict(View::Clipboard, clipboard),
                Ok(())
            );
            assert_eq!(
                state
                    .saved
                    .check_conflict(View::Clipboard, parse(DEFAULT_SHORTCUT).unwrap()),
                Err(AppError::HotkeyConflict)
            );
            for (view, key) in [
                (View::Clipboard, clipboard),
                (View::ClipboardFavorites, favorites),
                (View::Translation, translation),
            ] {
                state.active.insert(
                    view,
                    Binding {
                        key,
                        last_press: None,
                    },
                );
            }
        }
        assert_eq!(
            shortcuts.accept_edge(clipboard.combination().unwrap(), ShortcutState::Pressed),
            Some(View::Clipboard)
        );
        assert_eq!(
            shortcuts.accept_edge(translation.combination().unwrap(), ShortcutState::Pressed),
            Some(View::Translation)
        );
        assert_eq!(
            shortcuts.accept_edge(favorites.combination().unwrap(), ShortcutState::Pressed),
            Some(View::ClipboardFavorites)
        );
        assert_eq!(
            shortcuts.accept_edge(clipboard.combination().unwrap(), ShortcutState::Pressed),
            None
        );
        assert_eq!(
            shortcuts.accept_edge(clipboard.combination().unwrap(), ShortcutState::Released),
            None
        );
        assert_eq!(
            shortcuts.accept_edge(clipboard.combination().unwrap(), ShortcutState::Pressed),
            Some(View::Clipboard)
        );
    }

    #[test]
    fn icon_settings_default_to_visible_and_round_trip() {
        let existing: SavedSettings = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1,
            "revision": 0,
            "shortcut": DEFAULT_SHORTCUT
        }))
        .unwrap();
        assert!(!existing.menu_bar_hidden);
        assert!(!existing.dock_hidden);
        let patch: Patch =
            serde_json::from_value(serde_json::json!({"menuBarHidden": true, "dockHidden": true}))
                .unwrap();
        let updated = SavedSettings {
            menu_bar_hidden: patch.menu_bar_hidden.unwrap(),
            dock_hidden: patch.dock_hidden.unwrap(),
            ..existing
        };
        let persisted = serde_json::to_value(updated).unwrap();
        assert_eq!(persisted["menuBarHidden"], true);
        assert_eq!(persisted["dockHidden"], true);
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
    fn only_function_keys_can_be_registered_without_modifiers() {
        for n in 1..=24 {
            assert!(parse(&format!("F{n}")).is_ok());
        }
        for key in ["Space", "Escape", "K", "Shift+K", "Shift+F2", "F25"] {
            assert_eq!(parse(key), Err(AppError::InvalidInput));
        }
        assert!(parse(DEFAULT_SHORTCUT).is_ok());
    }
}
