use serde::Serialize;
use tauri::{
    image::Image,
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    webview::NewWindowResponse,
    AppHandle, Emitter, Manager, RunEvent, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};
use tauri_plugin_global_shortcut::GlobalShortcutExt;
use tokio::sync::oneshot;

use super::{
    apps::{self, Registry},
    shortcut::Shortcuts,
    window::{Launcher, View},
};
use crate::{commands, platform};

pub(crate) type AppResult<T> = Result<T, AppError>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub(crate) enum AppError {
    InvalidInput,
    StaleSession,
    StaleRevision,
    Unauthorized,
    NotFound,
    Timeout,
    Network,
    AuthFailed,
    RateLimited,
    QuotaExceeded,
    Cancelled,
    ClipboardBusy,
    PermissionDenied,
    #[cfg(target_os = "macos")]
    ScreenCapturePermission,
    #[cfg(target_os = "macos")]
    ScreenshotTextTooLong,
    HotkeyConflict,
    HotkeyInputMonitoring,
    StorageError,
    Unavailable,
    Internal,
}

impl AppError {
    pub fn retryable(self) -> bool {
        matches!(
            self,
            Self::StaleRevision
                | Self::HotkeyConflict
                | Self::Unavailable
                | Self::Timeout
                | Self::Network
                | Self::RateLimited
                | Self::ClipboardBusy
        )
    }
}

// Tauri serializes command return errors through this DTO.
#[derive(Serialize)]
pub(crate) struct PublicError {
    code: AppError,
    retryable: bool,
}

impl From<AppError> for PublicError {
    fn from(code: AppError) -> Self {
        Self {
            code,
            retryable: code.retryable(),
        }
    }
}

pub(crate) async fn on_main<T: Send + 'static>(
    app: AppHandle,
    task: impl FnOnce(&AppHandle) -> AppResult<T> + Send + 'static,
) -> AppResult<T> {
    let (tx, rx) = oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let _ = tx.send(task(&handle));
    })
    .map_err(|_| AppError::Unavailable)?;
    rx.await.map_err(|_| AppError::Unavailable)?
}

fn window_builder<'a>(
    app: &'a AppHandle,
    label: &'static str,
) -> WebviewWindowBuilder<'a, tauri::Wry, AppHandle> {
    let initial_origin = if cfg!(dev) {
        app.config().build.dev_url.clone()
    } else {
        None
    };
    WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
        .on_navigation(move |url| {
            if let Some(origin) = &initial_origin {
                return url.origin() == origin.origin()
                    && matches!(url.path(), "/" | "/index.html");
            }
            let trusted_origin = if cfg!(target_os = "windows") {
                url.scheme() == "http" && url.host_str() == Some("tauri.localhost")
            } else {
                url.scheme() == "tauri" && url.host_str() == Some("localhost")
            };
            trusted_origin && url.port().is_none() && matches!(url.path(), "/" | "/index.html")
        })
        .on_new_window(|_, _| NewWindowResponse::Deny)
}

#[derive(Default)]
struct SettingsWindow(tokio::sync::Mutex<()>);

pub(crate) async fn open_settings(app: AppHandle, session_id: Option<String>) -> AppResult<()> {
    let version = on_main(app.clone(), move |app| {
        let launcher = app.state::<Launcher>();
        launcher.hide(app, session_id.as_deref(), false)?;
        Ok(launcher.version())
    })
    .await?;
    let settings = app.state::<SettingsWindow>();
    let _creation = settings.0.lock().await;
    if app.get_webview_window("settings").is_none() {
        let app = app.clone();
        // WebView2 creation must be dispatched from outside the event callback.
        tauri::async_runtime::spawn_blocking(move || {
            window_builder(&app, "settings")
                .title("VTools 设置")
                .inner_size(700.0, 580.0)
                .min_inner_size(480.0, 340.0)
                .center()
                .visible(false)
                .build()
                .map_err(|_| AppError::Unavailable)
        })
        .await
        .map_err(|_| AppError::Internal)??;
    }
    on_main(app.clone(), move |app| {
        if app.state::<Launcher>().version() != version {
            return Err(AppError::StaleSession);
        }
        let window = app
            .get_webview_window("settings")
            .ok_or(AppError::Unavailable)?;
        platform::focus(&window)
    })
    .await
}

const TRAY_ID: &str = "vtools";

pub(super) fn set_menu_bar_hidden(app: &AppHandle, hidden: bool) -> AppResult<()> {
    if !cfg!(target_os = "macos") {
        return Err(AppError::Unavailable);
    }
    app.tray_by_id(TRAY_ID)
        .ok_or(AppError::Unavailable)?
        .set_visible(!hidden)
        .map_err(|_| AppError::Unavailable)
}

pub(super) fn set_dock_hidden(hidden: bool) -> AppResult<()> {
    #[cfg(target_os = "macos")]
    {
        use objc2::MainThreadMarker;
        use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
        let main = MainThreadMarker::new().ok_or(AppError::Internal)?;
        let policy = if hidden {
            NSApplicationActivationPolicy::Accessory
        } else {
            NSApplicationActivationPolicy::Regular
        };
        NSApplication::sharedApplication(main)
            .setActivationPolicy(policy)
            .then_some(())
            .ok_or(AppError::Unavailable)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = hidden;
        Err(AppError::Unavailable)
    }
}

fn tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "打开启动器", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "设置…", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "退出 VTools", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &settings, &quit])?;
    let icon = if cfg!(target_os = "macos") {
        Image::from_bytes(include_bytes!("../../icons/tray.png"))?
    } else {
        Image::from_bytes(include_bytes!("../../icons/icon.png"))?
    };
    TrayIconBuilder::with_id(TRAY_ID)
        .tooltip("VTools")
        .icon_templated(icon)
        .menu(&menu)
        .on_menu_event(|app, event| {
            let result = match event.id().as_ref() {
                "open" => app.state::<Launcher>().show(app),
                "settings" => {
                    let app = app.clone();
                    tauri::async_runtime::spawn(async move {
                        if let Err(code) = open_settings(app, None).await {
                            tracing::warn!(?code, "settings could not be opened");
                        }
                    });
                    Ok(())
                }
                "quit" => {
                    if app.global_shortcut().unregister_all().is_err() {
                        tracing::warn!("shortcut cleanup failed");
                    }
                    app.exit(0);
                    Ok(())
                }
                _ => Ok(()),
            };
            if let Err(code) = result {
                tracing::warn!(?code, "tray action failed");
            }
        })
        .build(app)?;
    Ok(())
}

fn create_launcher(app: &AppHandle) -> tauri::Result<WebviewWindow> {
    let window = window_builder(app, "launcher")
        .title("VTools")
        .visible(false)
        .focused(false)
        .decorations(false)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .transparent(true)
        .inner_size(680.0, super::window::INITIAL_HEIGHT)
        .build()?;
    platform::configure(&window);
    Ok(window)
}

pub(crate) fn dispatch_shortcut(app: &AppHandle, view: View) {
    let launcher = app.state::<Launcher>();
    let result = match view {
        View::Search => launcher.toggle(app),
        View::Shutdown => commands::shutdown(app, None),
        View::Sleep => {
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(code) = commands::sleep(app, None).await {
                    tracing::warn!(?code, "sleep hotkey action failed");
                }
            });
            return;
        }
        _ => launcher.open_plugin(app, view),
    };
    if let Err(code) = result {
        tracing::warn!(?code, "hotkey action failed");
    }
}

pub(crate) fn run() {
    tracing_subscriber::fmt().with_target(false).init();
    let _ = rustls::crypto::ring::default_provider().install_default();
    let app = tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            if !args.iter().any(|arg| arg == "--background") {
                let handle = app.clone();
                let _ = app.run_on_main_thread(move || {
                    if let Err(code) = handle.state::<Launcher>().show(&handle) {
                        tracing::warn!(?code, "second instance could not show the launcher");
                    }
                });
            }
        }))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, key, event| {
                    let handle = app.clone();
                    let key = *key;
                    let _ = app.run_on_main_thread(move || {
                        let shortcuts = handle.state::<Shortcuts>();
                        if let Some(view) = shortcuts.accept_edge(key, event.state) {
                            if shortcuts.is_recording()
                                && handle
                                    .get_webview_window("settings")
                                    .is_some_and(|window| window.is_focused().unwrap_or(false))
                            {
                                let command = crate::plugins::COMMANDS
                                    .iter()
                                    .find(|command| command.view == Some(view));
                                let _ = handle.emit_to(
                                    "settings",
                                    "shortcut://occupied",
                                    command.map(|command| command.id),
                                );
                                return;
                            }
                            dispatch_shortcut(&handle, view);
                        }
                    });
                })
                .build(),
        )
        .register_asynchronous_uri_scheme_protocol("app-icon", |context, request, responder| {
            if context.webview_label() == "launcher" {
                apps::serve(context.app_handle().clone(), request, responder);
            } else {
                responder.respond(
                    tauri::http::Response::builder()
                        .status(404)
                        .body(Vec::new())
                        .unwrap(),
                );
            }
        })
        .register_asynchronous_uri_scheme_protocol(
            "clipboard-preview",
            |context, request, responder| {
                if context.webview_label() == "launcher" {
                    crate::plugins::clipboard::preview::serve(
                        context.app_handle().clone(),
                        request,
                        responder,
                    );
                } else {
                    responder.respond(
                        tauri::http::Response::builder()
                            .status(403)
                            .body(Vec::new())
                            .unwrap(),
                    );
                }
            },
        )
        .plugin(
            tauri_plugin_autostart::Builder::new()
                .app_name("io.vtools.launcher")
                .arg("--background")
                .build(),
        )
        .manage(crate::plugins::translation::Service::default())
        .manage(crate::plugins::clipboard::History::default())
        .manage(Registry::default())
        .manage(Launcher::default())
        .manage(Shortcuts::default())
        .manage(SettingsWindow::default())
        .setup(|app| {
            tray(app.handle())?;
            let shortcuts = app.state::<Shortcuts>();
            shortcuts.initialize(app.handle());
            if cfg!(target_os = "macos") && shortcuts.menu_bar_hidden() {
                if let Err(code) = set_menu_bar_hidden(app.handle(), true) {
                    tracing::warn!(?code, "could not hide menu bar icon");
                }
            }
            #[cfg(target_os = "macos")]
            {
                let policy = if shortcuts.dock_hidden() {
                    tauri::ActivationPolicy::Accessory
                } else {
                    tauri::ActivationPolicy::Regular
                };
                app.set_activation_policy(policy);
            }
            create_launcher(app.handle())?;
            app.state::<Registry>().start(app.handle());
            app.state::<crate::plugins::clipboard::History>()
                .start(app.handle());
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "settings"
                && matches!(event, WindowEvent::Focused(false) | WindowEvent::Destroyed)
            {
                window.state::<Shortcuts>().set_recording(false);
            }
            if window.label() != "launcher" {
                return;
            }
            let app = window.app_handle();
            let launcher = app.state::<Launcher>();
            match event {
                WindowEvent::Focused(focused) => launcher.focus_changed(app, *focused),
                WindowEvent::ScaleFactorChanged { .. } => launcher.display_changed(app),
                WindowEvent::CloseRequested { api, .. } => {
                    api.prevent_close();
                    if let Err(code) = launcher.hide(app, None, false) {
                        tracing::warn!(?code, "close action failed");
                    }
                }
                _ => {}
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::launcher_ready,
            commands::launcher_hide,
            commands::launcher_resize,
            commands::launcher_open_settings,
            commands::settings_get,
            commands::settings_open_link,
            commands::settings_open_clipboard,
            commands::settings_update,
            commands::shortcut_recording,
            commands::search_query,
            commands::app_icon,
            commands::result_execute,
            commands::apps_status,
            commands::apps_refresh,
            commands::apps_add_folder,
            commands::apps_remove_folder,
            commands::launcher_back,
            commands::translation_configured,
            commands::translation_set_credential,
            commands::translation_clear_credential,
            commands::translation_read_clipboard,
            commands::translation_read_selection,
            commands::translation_submit,
            commands::translation_capture,
            commands::translation_cancel,
            commands::translation_copy,
            commands::clipboard_query,
            commands::clipboard_get,
            commands::clipboard_restore,
            commands::clipboard_delete,
            commands::clipboard_add_favorite,
            commands::clipboard_clear,
            commands::clipboard_check_permission
        ])
        .build(tauri::generate_context!())
        .expect("failed to initialize VTools");

    app.run(|app, event| match event {
        RunEvent::Ready if !std::env::args_os().any(|arg| arg == "--background") => {
            if let Err(code) = app.state::<Launcher>().show(app) {
                tracing::warn!(?code, "initial show failed");
            }
        }
        RunEvent::Resumed => {
            let shortcuts = app.state::<Shortcuts>();
            shortcuts.reset_latch();
            shortcuts.retry_modifier_monitor(app);
        }
        #[cfg(target_os = "macos")]
        RunEvent::Exit => platform::stop_modifier_monitor(),
        RunEvent::ExitRequested {
            api, code: None, ..
        } => api.prevent_exit(),
        #[cfg(target_os = "macos")]
        RunEvent::Reopen { .. } => {
            if let Err(code) = app.state::<Launcher>().show(app) {
                tracing::warn!(?code, "reopen action failed");
            }
        }
        _ => {}
    });
}
