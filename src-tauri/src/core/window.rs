use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use tauri::{
    window::Monitor, AppHandle, Emitter, EventTarget, Manager, PhysicalPosition, PhysicalSize,
    WebviewWindow,
};

use super::{shortcut::Shortcuts, AppError, AppResult};
use crate::platform;

// The search bar is 64 CSS pixels tall plus the panel's two 1px borders.
pub(super) const INITIAL_HEIGHT: f64 = 66.0;
const SEARCH_HEIGHT: f64 = 550.0;
const MAX_HEIGHT: f64 = 600.0;
const FOCUS_GRACE: Duration = Duration::from_millis(250);
const BLUR_DELAY: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum Phase {
    #[default]
    Hidden,
    Showing,
    Visible,
    Hiding,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum View {
    #[default]
    Search,
    Translation,
    ScreenshotTranslation,
    Clipboard,
    ClipboardFavorites,
    Shutdown,
    Sleep,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Resize {
    Search { expanded: bool },
    Plugin { height: f64 },
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Snapshot {
    session_id: Option<String>,
    state: Phase,
    state_version: u64,
    view: View,
    theme: &'static str,
    config_revision: u32,
    glass: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Placement {
    position: PhysicalPosition<i32>,
    size: PhysicalSize<u32>,
}

fn placement(work: Placement, scale: f64, requested: f64) -> Placement {
    let logical = |value: f64| (value * scale).round() as u32;
    let width = logical(680.0).min(work.size.width.saturating_sub(logical(24.0)).max(1));
    let height = logical(requested.clamp(INITIAL_HEIGHT, MAX_HEIGHT)).min(work.size.height.max(1));
    let x = work.size.width.saturating_sub(width) / 2;
    let y = (work.size.height / 4).min(work.size.height.saturating_sub(height));
    Placement {
        position: PhysicalPosition::new(work.position.x + x as i32, work.position.y + y as i32),
        size: PhysicalSize::new(width, height),
    }
}

struct Session {
    id: String,
    opened_at: Instant,
    had_focus: bool,
    blur_grace: Option<Instant>,
    focus_epoch: u64,
    foreground: Option<platform::Foreground>,
    #[cfg(target_os = "macos")]
    from_settings: bool,
    monitor: Option<Monitor>,
    plugin_height: f64,
    search_expanded: bool,
    selecting_screenshot: bool,
    placement: Option<Placement>,
}

#[derive(Default)]
struct State {
    phase: Phase,
    sequence: u64,
    version: u64,
    glass: bool,
    session: Option<Session>,
    view: View,
}

#[derive(Default)]
pub(crate) struct Launcher(Mutex<State>);

impl State {
    fn valid(&self, id: &str) -> bool {
        self.phase == Phase::Visible
            && self
                .session
                .as_ref()
                .is_some_and(|session| session.id == id)
    }
}

impl Launcher {
    pub fn version(&self) -> u64 {
        self.0.lock().unwrap().version
    }

    pub fn snapshot(&self, app: &AppHandle) -> Snapshot {
        let state = self.0.lock().unwrap();
        Snapshot {
            session_id: state.session.as_ref().map(|session| session.id.clone()),
            state: state.phase,
            state_version: state.version,
            view: state.view,
            theme: "system",
            config_revision: app.state::<Shortcuts>().revision(),
            glass: state.glass,
        }
    }

    pub fn is_current(&self, session: &str) -> bool {
        self.0.lock().unwrap().valid(session)
    }

    pub fn require_view(&self, session: &str, view: View) -> AppResult<()> {
        let state = self.0.lock().unwrap();
        if state.valid(session) && state.view == view {
            Ok(())
        } else {
            Err(AppError::StaleSession)
        }
    }

    pub fn translation_foreground(
        &self,
        id: &str,
    ) -> AppResult<Option<(platform::Foreground, u64)>> {
        let state = self.0.lock().unwrap();
        if !state.valid(id) || state.view != View::Translation {
            return Err(AppError::StaleSession);
        }
        Ok(state
            .session
            .as_ref()
            .and_then(|session| session.foreground.clone())
            .map(|target| (target, state.version)))
    }

    pub fn set_view(&self, app: &AppHandle, session: &str, view: View) -> AppResult<()> {
        let mut state = self.0.lock().unwrap();
        if !state.valid(session) {
            return Err(AppError::StaleSession);
        }
        let old = state.view;
        state.view = view;
        state.version += 1;
        drop(state);
        if matches!(old, View::Translation | View::ScreenshotTranslation) && view != old {
            app.state::<crate::plugins::translation::Service>()
                .cancel_all();
        }
        let positioned = if view == View::Search && old != view {
            launcher_window(app).and_then(|window| self.position(&window, false))
        } else {
            Ok(())
        };
        self.emit(app);
        positioned
    }

    #[cfg(target_os = "macos")]
    pub fn begin_screenshot(&self, app: &AppHandle, id: &str) -> AppResult<()> {
        let window = launcher_window(app)?;
        {
            let mut state = self.0.lock().unwrap();
            if !state.valid(id) || state.view != View::ScreenshotTranslation {
                return Err(AppError::StaleSession);
            }
            let session = state.session.as_mut().ok_or(AppError::StaleSession)?;
            if session.selecting_screenshot {
                return Err(AppError::Unavailable);
            }
            session.selecting_screenshot = true;
            session.focus_epoch += 1;
        }
        if window.hide().is_err() {
            self.finish_screenshot(app, id)?;
            return Err(AppError::Unavailable);
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub fn finish_screenshot(&self, app: &AppHandle, id: &str) -> AppResult<()> {
        let mut state = self.0.lock().unwrap();
        if !state.valid(id) {
            return Err(AppError::StaleSession);
        }
        let view = state.view;
        let session = state.session.as_mut().ok_or(AppError::StaleSession)?;
        session.selecting_screenshot = false;
        session.focus_epoch += 1;
        drop(state);
        platform::focus(&launcher_window(app)?)?;
        if view != View::ScreenshotTranslation {
            return Err(AppError::StaleSession);
        }
        Ok(())
    }

    pub fn suppress_blur(&self, session: &str) -> AppResult<()> {
        let mut state = self.0.lock().unwrap();
        if !state.valid(session) {
            return Err(AppError::StaleSession);
        }
        state.session.as_mut().expect("visible session").blur_grace =
            Some(Instant::now() + Duration::from_secs(8));
        Ok(())
    }

    pub fn return_if_disabled(&self, app: &AppHandle, preferences: &crate::plugins::Preferences) {
        let state = self.0.lock().unwrap();
        let session = state
            .session
            .as_ref()
            .filter(|_| !preferences.allows(state.view))
            .map(|session| session.id.clone());
        drop(state);
        if let Some(session) = session {
            let _ = self.set_view(app, &session, View::Search);
        }
    }

    fn emit(&self, app: &AppHandle) {
        if app
            .emit_to(
                EventTarget::webview_window("launcher"),
                "launcher://state",
                self.snapshot(app),
            )
            .is_err()
        {
            tracing::debug!("launcher state event was not delivered");
        }
    }

    pub fn toggle(&self, app: &AppHandle) -> AppResult<()> {
        let visible = self.0.lock().unwrap().phase == Phase::Visible;
        if visible {
            self.hide(app, None, true)
        } else {
            self.show(app)
        }
    }

    // Native window actions run on the main queue. Transition completion is
    // synchronous; queued intents observe the completed phase before acting.
    pub fn show(&self, app: &AppHandle) -> AppResult<()> {
        self.show_view(app, View::Search)
    }

    pub fn open_plugin(&self, app: &AppHandle, view: View) -> AppResult<()> {
        if app.state::<Shortcuts>().preferences().allows(view) {
            self.show_view(app, view)?;
        }
        Ok(())
    }

    fn show_view(&self, app: &AppHandle, view: View) -> AppResult<()> {
        let window = launcher_window(app)?;
        let phase = self.0.lock().unwrap().phase;
        if phase == Phase::Visible {
            if view != View::Search {
                let session = self
                    .snapshot(app)
                    .session_id
                    .ok_or(AppError::StaleSession)?;
                self.set_view(app, &session, view)?;
            }
            return platform::focus(&window);
        }
        if phase != Phase::Hidden {
            return Ok(());
        }

        let monitor = select_monitor(&window);
        #[cfg(target_os = "macos")]
        let from_settings = app
            .get_webview_window("settings")
            .is_some_and(|settings| platform::still_owns_focus(&settings));
        let foreground = platform::capture_foreground();
        #[cfg(target_os = "macos")]
        platform::remember_selection_origin(
            foreground
                .as_ref()
                .filter(|_| app.state::<Shortcuts>().preferences().translation_enabled),
            view == View::Translation,
        );
        let mut state = self.0.lock().unwrap();
        state.sequence += 1;
        state.phase = Phase::Showing;
        state.view = view;
        let id = state.sequence.to_string();
        let had_glass = state.glass;
        state.session = Some(Session {
            id: id.clone(),
            opened_at: Instant::now(),
            had_focus: false,
            blur_grace: None,
            focus_epoch: 0,
            foreground,
            #[cfg(target_os = "macos")]
            from_settings,
            monitor,
            plugin_height: INITIAL_HEIGHT,
            search_expanded: false,
            selecting_screenshot: false,
            placement: None,
        });
        drop(state);

        let positioned = self.position(&window, true);
        // The default CSS panel is opaque. Native materials can be compared on
        // desktop test machines by enabling VTOOLS_TRY_GLASS before launch.
        let glass = platform::set_glass(
            &window,
            had_glass,
            std::env::var("VTOOLS_TRY_GLASS").as_deref() == Ok("1"),
        );
        let shown = positioned.and_then(|_| window.show().map_err(|_| AppError::Unavailable));
        let mut state = self.0.lock().unwrap();
        state.version += 1;
        state.glass = glass;
        if shown.is_ok() {
            state.phase = Phase::Visible;
        } else {
            state.phase = Phase::Hidden;
            state.session = None;
        }
        drop(state);
        self.emit(app);

        shown?;
        if platform::focus(&window).is_err() {
            tracing::warn!("launcher could not request focus");
        }
        if window.is_focused().unwrap_or(false) {
            self.focus_changed(app, true);
        }
        Ok(())
    }

    #[cfg(target_os = "macos")]
    pub fn from_settings(&self, id: &str) -> bool {
        let state = self.0.lock().unwrap();
        state.valid(id) && state.session.as_ref().is_some_and(|s| s.from_settings)
    }

    pub fn close_for_paste(
        &self,
        app: &AppHandle,
        id: &str,
        view: View,
    ) -> AppResult<Option<(platform::Foreground, u64)>> {
        self.require_view(id, view)?;
        let window = launcher_window(app)?;
        let target = self
            .0
            .lock()
            .unwrap()
            .session
            .as_ref()
            .and_then(|session| session.foreground.clone());
        let Some(target) = target.filter(|_| platform::still_owns_focus(&window)) else {
            tracing::debug!("automatic paste has no available previous application");
            return Ok(None);
        };
        self.hide(app, Some(id), true)?;
        Ok(Some((target, self.version())))
    }

    pub fn hide(&self, app: &AppHandle, id: Option<&str>, restore: bool) -> AppResult<()> {
        let window = launcher_window(app)?;
        let mut state = self.0.lock().unwrap();
        if id.is_some_and(|id| !state.valid(id)) {
            return Err(AppError::StaleSession);
        }
        if state.phase != Phase::Visible {
            return Ok(());
        }
        state.phase = Phase::Hiding;
        drop(state);

        let restore = restore && platform::still_owns_focus(&window);
        let hidden = window.hide().map_err(|_| AppError::Unavailable);
        let mut state = self.0.lock().unwrap();
        let target = if hidden.is_ok() {
            state.phase = Phase::Hidden;
            state.view = View::Search;
            state.session.take().and_then(|session| session.foreground)
        } else {
            state.phase = Phase::Visible;
            None
        };
        state.version += 1;
        drop(state);
        self.emit(app);
        if hidden.is_ok() {
            #[cfg(target_os = "macos")]
            platform::remember_selection_origin(None, false);
            app.state::<crate::plugins::translation::Service>()
                .cancel_all();
        }
        if restore {
            if let Some(target) = target {
                platform::restore_foreground(target);
            }
        }
        hidden
    }

    pub fn focus_changed(&self, app: &AppHandle, focused: bool) {
        let mut state = self.0.lock().unwrap();
        if state.phase != Phase::Visible {
            return;
        }
        let session = state.session.as_mut().expect("visible session");
        session.focus_epoch += 1;
        if focused {
            session.had_focus = true;
            return;
        }
        if session.selecting_screenshot || !session.had_focus {
            return;
        }
        let remaining_grace = FOCUS_GRACE.saturating_sub(session.opened_at.elapsed());
        let dialog_grace = session
            .blur_grace
            .map(|until| until.saturating_duration_since(Instant::now()))
            .unwrap_or_default();
        let delay = BLUR_DELAY.max(remaining_grace).max(dialog_grace);
        let (id, epoch) = (session.id.clone(), session.focus_epoch);
        drop(state);
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(delay).await;
            let handle = app.clone();
            let _ = app.run_on_main_thread(move || {
                let launcher = handle.state::<Launcher>();
                let state = launcher.0.lock().unwrap();
                let current = state.valid(&id)
                    && state
                        .session
                        .as_ref()
                        .is_some_and(|session| session.focus_epoch == epoch);
                drop(state);
                if current
                    && launcher_window(&handle)
                        .is_ok_and(|window| matches!(window.is_focused(), Ok(false)))
                {
                    let _ = launcher.hide(&handle, Some(&id), false);
                }
            });
        });
    }

    pub fn resize(&self, app: &AppHandle, id: &str, size: Resize) -> AppResult<()> {
        let mut state = self.0.lock().unwrap();
        if !state.valid(id) {
            return Err(AppError::StaleSession);
        }
        let view = state.view;
        let session = state.session.as_mut().expect("visible session");
        match (view, size) {
            (View::Search, Resize::Search { expanded }) => session.search_expanded = expanded,
            (View::Search, Resize::Plugin { .. }) | (_, Resize::Search { .. }) => return Ok(()),
            (_, Resize::Plugin { height }) => {
                if !height.is_finite() || height <= 0.0 {
                    return Err(AppError::InvalidInput);
                }
                session.plugin_height = height.clamp(INITIAL_HEIGHT, MAX_HEIGHT);
            }
        }
        drop(state);
        self.position(&launcher_window(app)?, false)
    }

    pub fn display_changed(&self, app: &AppHandle) {
        let Ok(window) = launcher_window(app) else {
            return;
        };
        let monitor = window
            .current_monitor()
            .ok()
            .flatten()
            .or_else(|| select_monitor(&window));
        let mut state = self.0.lock().unwrap();
        if state.phase != Phase::Visible {
            return;
        }
        state.session.as_mut().expect("visible session").monitor = monitor;
        drop(state);
        let _ = self.position(&window, false);
    }

    fn position(&self, window: &WebviewWindow, initial: bool) -> AppResult<()> {
        let state = self.0.lock().unwrap();
        let session = state.session.as_ref().ok_or(AppError::StaleSession)?;
        let id = session.id.clone();
        let height = match state.view {
            View::Search if session.search_expanded => SEARCH_HEIGHT,
            View::Search => INITIAL_HEIGHT,
            _ => session.plugin_height,
        };
        let Some(monitor) = &session.monitor else {
            drop(state);
            window
                .set_size(tauri::LogicalSize::new(680.0, height))
                .map_err(|_| AppError::Unavailable)?;
            if initial {
                window.center().map_err(|_| AppError::Unavailable)?;
            }
            return Ok(());
        };
        let work = monitor.work_area();
        let scale = monitor.scale_factor();
        let next = placement(
            Placement {
                position: work.position,
                size: work.size,
            },
            scale,
            height,
        );
        if session.placement == Some(next) {
            return Ok(());
        }
        drop(state);

        // AppKit can move the top edge when resizing. Set the size first,
        // then restore the requested top-left corner before showing the window.
        // On macOS, use the target display's scale before the window moves there.
        #[cfg(target_os = "macos")]
        window
            .set_size(next.size.to_logical::<f64>(scale))
            .and_then(|_| window.set_position(next.position.to_logical::<f64>(scale)))
            .map_err(|_| AppError::Unavailable)?;
        #[cfg(not(target_os = "macos"))]
        window
            .set_position(next.position)
            .and_then(|_| window.set_size(next.size))
            .map_err(|_| AppError::Unavailable)?;

        let mut state = self.0.lock().unwrap();
        if let Some(session) = state.session.as_mut().filter(|session| session.id == id) {
            session.placement = Some(next);
        }
        Ok(())
    }
}

fn launcher_window(app: &AppHandle) -> AppResult<WebviewWindow> {
    app.get_webview_window("launcher")
        .ok_or(AppError::Unavailable)
}

fn select_monitor(window: &WebviewWindow) -> Option<Monitor> {
    #[cfg(target_os = "macos")]
    let under_cursor = platform::monitor_at_cursor(window);
    #[cfg(not(target_os = "macos"))]
    let under_cursor = window
        .cursor_position()
        .ok()
        .and_then(|cursor| window.monitor_from_point(cursor.x, cursor.y).ok().flatten());
    under_cursor
        .or_else(|| window.primary_monitor().ok().flatten())
        .or_else(|| window.current_monitor().ok().flatten())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placement_respects_dpi_negative_coordinates_and_work_area() {
        let work = Placement {
            position: PhysicalPosition::new(-1900, 24),
            size: PhysicalSize::new(1800, 1000),
        };
        let small = placement(work, 1.5, INITIAL_HEIGHT);
        assert_eq!(small.position, PhysicalPosition::new(-1510, 274));
        assert_eq!(small.size, PhysicalSize::new(1020, 99));
        let expanded = placement(work, 1.5, 400.0);
        assert_eq!(expanded.position, small.position);
        assert_eq!(expanded.size, PhysicalSize::new(1020, 600));
        let tall = placement(work, 1.5, 750.0);
        assert_eq!(tall.position, PhysicalPosition::new(-1510, 124));
        assert_eq!(tall.size, PhysicalSize::new(1020, 900));
    }

    #[test]
    fn stale_sessions_cannot_act_on_visible_windows() {
        let state = State {
            phase: Phase::Visible,
            session: Some(Session {
                id: "2".into(),
                opened_at: Instant::now(),
                foreground: None,
                #[cfg(target_os = "macos")]
                from_settings: false,
                had_focus: false,
                blur_grace: None,
                focus_epoch: 0,
                monitor: None,
                plugin_height: INITIAL_HEIGHT,
                search_expanded: false,
                selecting_screenshot: false,
                placement: None,
            }),
            ..Default::default()
        };
        assert!(!state.valid("1"));
        assert!(state.valid("2"));
    }
}
