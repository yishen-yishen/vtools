use tauri::{AppHandle, Emitter, EventTarget, Manager, WebviewWindow};

use crate::core::PublicError;
use crate::core::{
    on_main, open_settings,
    shortcut::{Settings, Shortcuts},
    window::{Launcher, Resize, Snapshot},
    AppError, AppResult,
};

fn check_window(caller: &WebviewWindow, label: &str) -> AppResult<()> {
    if caller.label() == label {
        Ok(())
    } else {
        Err(AppError::Unauthorized)
    }
}

#[tauri::command]
pub(crate) async fn launcher_ready(caller: WebviewWindow) -> Result<Snapshot, PublicError> {
    check_window(&caller, "launcher")?;
    Ok(caller.state::<Launcher>().snapshot(caller.app_handle()))
}

#[tauri::command]
pub(crate) async fn launcher_hide(
    caller: WebviewWindow,
    session_id: String,
) -> Result<(), PublicError> {
    check_window(&caller, "launcher")?;
    Ok(on_main(caller.app_handle().clone(), move |app| {
        app.state::<Launcher>().hide(app, Some(&session_id), true)
    })
    .await?)
}

#[tauri::command]
pub(crate) async fn launcher_resize(
    caller: WebviewWindow,
    session_id: String,
    size: Resize,
) -> Result<(), PublicError> {
    check_window(&caller, "launcher")?;
    Ok(on_main(caller.app_handle().clone(), move |app| {
        app.state::<Launcher>().resize(app, &session_id, size)
    })
    .await?)
}

#[tauri::command]
pub(crate) async fn launcher_open_settings(
    caller: WebviewWindow,
    session_id: String,
) -> Result<(), PublicError> {
    check_window(&caller, "launcher")?;
    Ok(open_settings(caller.app_handle().clone(), Some(session_id)).await?)
}

#[tauri::command]
pub(crate) async fn settings_open_link(
    caller: WebviewWindow,
    url: String,
) -> Result<(), PublicError> {
    check_window(&caller, "settings")?;
    match url.as_str() {
        "mailto:yishen@mdashen.com" | "https://github.com/yishen-yishen/vtools" => {
            Ok(on_main(caller.app_handle().clone(), move |_| {
                crate::platform::open_link(&url)
            })
            .await?)
        }
        _ => Err(AppError::InvalidInput.into()),
    }
}

#[tauri::command]
pub(crate) async fn settings_get(caller: WebviewWindow) -> Result<Settings, PublicError> {
    check_window(&caller, "settings")?;
    Ok(on_main(caller.app_handle().clone(), |app| {
        let shortcuts = app.state::<Shortcuts>();
        shortcuts.retry_modifier_monitor(app);
        Ok(shortcuts.snapshot(app))
    })
    .await?)
}

#[tauri::command]
pub(crate) async fn settings_open_clipboard(
    caller: WebviewWindow,
    list: crate::plugins::clipboard::List,
) -> Result<(), PublicError> {
    check_window(&caller, "settings")?;
    Ok(on_main(caller.app_handle().clone(), move |app| {
        if !caller.is_focused().unwrap_or(false) {
            return Ok(());
        }
        app.state::<Launcher>().open_plugin(app, list.view())
    })
    .await?)
}

#[tauri::command]
pub(crate) async fn shortcut_recording(
    caller: WebviewWindow,
    recording: bool,
) -> Result<(), PublicError> {
    check_window(&caller, "settings")?;
    let handle = caller.app_handle().clone();
    Ok(on_main(handle, move |app| {
        app.state::<Shortcuts>()
            .set_recording(recording && caller.is_focused().unwrap_or(false));
        Ok(())
    })
    .await?)
}

#[tauri::command]
pub(crate) async fn settings_update(
    caller: WebviewWindow,
    expected_revision: u32,
    patch: crate::core::shortcut::Patch,
) -> Result<Settings, PublicError> {
    check_window(&caller, "settings")?;
    Ok(on_main(caller.app_handle().clone(), move |app| {
        let shortcuts = app.state::<Shortcuts>();
        let previous = shortcuts.preferences();
        let settings = shortcuts.update(app, expected_revision, patch)?;
        let preferences = shortcuts.preferences();
        if previous != preferences {
            app.state::<crate::plugins::translation::Service>()
                .cancel_all();
            app.state::<Launcher>()
                .return_if_disabled(app, &preferences);
            let _ = app.emit_to(
                EventTarget::webview_window("launcher"),
                "settings://changed",
                shortcuts.revision(),
            );
        }
        Ok(settings)
    })
    .await?)
}

#[tauri::command]
pub(crate) async fn search_query(
    caller: WebviewWindow,
    session_id: String,
    request_id: u64,
    text: String,
    limit: Option<usize>,
) -> Result<crate::core::apps::SearchResponse, PublicError> {
    check_window(&caller, "launcher")?;
    Ok(crate::core::apps::Registry::query(
        caller.app_handle().clone(),
        session_id,
        request_id,
        text,
        limit,
    )
    .await?)
}

#[tauri::command]
pub(crate) async fn result_execute(
    caller: WebviewWindow,
    session_id: String,
    request_id: u64,
    result_id: String,
    action_id: String,
) -> Result<&'static str, PublicError> {
    use crate::core::{
        apps::{Authorized, Registry},
        window::View,
    };
    check_window(&caller, "launcher")?;
    let handle = caller.app_handle().clone();
    let id = result_id.clone();
    let session = session_id.clone();
    let target = on_main(handle.clone(), move |app| {
        app.state::<Launcher>()
            .require_view(&session, View::Search)?;
        app.state::<Registry>()
            .authorize(&session, request_id, &id, &action_id)
    })
    .await?;
    match target {
        Authorized::Application(target) => {
            let completion = crate::platform::apps::dispatch_launch(handle.clone(), target)
                .await
                .inspect_err(|error| {
                    if *error == AppError::NotFound {
                        handle.state::<Registry>().request_refresh();
                    }
                })?;

            // A slow launch must not keep the panel open or close a later session.
            let worker = handle.clone();
            tauri::async_runtime::spawn(async move {
                match completion.await {
                    Ok(()) => worker.state::<Registry>().record_launch(result_id),
                    Err(AppError::NotFound) => {
                        worker.state::<Registry>().request_refresh();
                    }
                    Err(error) => tracing::warn!(?error, "application launch failed"),
                }
            });
            on_main(handle, move |app| {
                let launcher = app.state::<Launcher>();
                if launcher.is_current(&session_id) {
                    launcher.hide(app, Some(&session_id), false)?;
                }
                Ok(())
            })
            .await?;
            Ok("executed")
        }
        Authorized::Settings => {
            open_settings(handle, Some(session_id)).await?;
            Ok("executed")
        }
        Authorized::View(View::Shutdown) => {
            on_main(handle, move |app| {
                app.state::<Launcher>()
                    .require_view(&session_id, View::Search)?;
                shutdown(app, Some(&session_id))
            })
            .await?;
            Ok("executed")
        }
        Authorized::View(View::Sleep) => {
            sleep(handle, Some(session_id)).await?;
            Ok("executed")
        }
        Authorized::View(view) => {
            on_main(handle, move |app| {
                crate::plugins::require(app, &session_id, View::Search)?;
                if !app.state::<Shortcuts>().preferences().allows(view) {
                    return Err(AppError::Unavailable);
                }
                app.state::<Launcher>().set_view(app, &session_id, view)
            })
            .await?;
            Ok("viewOpened")
        }
    }
}

#[tauri::command]
pub(crate) async fn apps_status(
    caller: WebviewWindow,
) -> Result<crate::core::apps::Status, PublicError> {
    check_window(&caller, "settings")?;
    Ok(caller.state::<crate::core::apps::Registry>().status())
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ScanJob {
    job_id: u64,
}

#[tauri::command]
pub(crate) async fn apps_refresh(caller: WebviewWindow) -> Result<ScanJob, PublicError> {
    check_window(&caller, "settings")?;
    Ok(ScanJob {
        job_id: caller
            .state::<crate::core::apps::Registry>()
            .request_refresh(),
    })
}

use crate::plugins::{self, clipboard::History, translation, Account};
use crate::{
    core::window::View,
    platform::{clipboard, credentials},
};

#[tauri::command]
pub(crate) async fn launcher_back(
    caller: WebviewWindow,
    session_id: String,
) -> Result<(), PublicError> {
    check_window(&caller, "launcher")?;
    Ok(on_main(caller.app_handle().clone(), move |app| {
        app.state::<Launcher>()
            .set_view(app, &session_id, View::Search)
    })
    .await?)
}

pub(crate) fn shutdown(app: &AppHandle, session_id: Option<&str>) -> AppResult<()> {
    crate::platform::request_shutdown()?;
    app.state::<Launcher>().hide(app, session_id, false)
}

pub(crate) async fn sleep(app: AppHandle, session_id: Option<String>) -> AppResult<()> {
    let version = on_main(app.clone(), move |app| {
        let launcher = app.state::<Launcher>();
        if let Some(session_id) = session_id {
            launcher.require_view(&session_id, View::Search)?;
        }
        Ok(launcher.version())
    })
    .await?;

    // A system sleep request can block until the computer wakes.
    tauri::async_runtime::spawn_blocking(crate::platform::request_sleep)
        .await
        .map_err(|_| AppError::Internal)??;

    on_main(app, move |app| {
        let launcher = app.state::<Launcher>();
        if launcher.version() == version {
            launcher.hide(app, None, false)?;
        }
        Ok(())
    })
    .await
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Configured {
    configured: bool,
    target_language: String,
}

#[tauri::command]
pub(crate) async fn translation_configured(
    caller: WebviewWindow,
    session_id: Option<String>,
    account: Option<Account>,
) -> Result<Configured, PublicError> {
    let app = caller.app_handle().clone();
    let account = if caller.label() == "settings" {
        account.unwrap_or_else(|| app.state::<Shortcuts>().preferences().account)
    } else {
        check_window(&caller, "launcher")?;
        translation::current_view(&app, &session_id.ok_or(AppError::StaleSession)?)?;
        app.state::<Shortcuts>().preferences().account
    };
    let target_language = app.state::<Shortcuts>().preferences().target_language;
    Ok(Configured {
        configured: credentials::read(app, account).await?.is_some(),
        target_language,
    })
}

fn valid_deepl_key(secret: &str) -> bool {
    // DeepL Free keys include the suffix in the Authorization header.
    let token = secret.strip_suffix(":fx").unwrap_or(secret);
    secret.len() <= 256
        && token.len() >= 4
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

#[tauri::command]
pub(crate) async fn translation_set_credential(
    caller: WebviewWindow,
    account: Account,
    secret: String,
) -> Result<Configured, PublicError> {
    check_window(&caller, "settings")?;
    let secret = secret.trim();
    if !valid_deepl_key(secret) {
        return Err(AppError::InvalidInput.into());
    }
    credentials::write(
        caller.app_handle().clone(),
        account,
        Some(secret.to_owned()),
    )
    .await?;
    caller.state::<translation::Service>().cancel_all();
    Ok(Configured {
        configured: true,
        target_language: caller.state::<Shortcuts>().preferences().target_language,
    })
}

#[tauri::command]
pub(crate) async fn translation_clear_credential(
    caller: WebviewWindow,
    account: Account,
) -> Result<Configured, PublicError> {
    check_window(&caller, "settings")?;
    credentials::write(caller.app_handle().clone(), account, None).await?;
    caller.state::<translation::Service>().cancel_all();
    Ok(Configured {
        configured: false,
        target_language: caller.state::<Shortcuts>().preferences().target_language,
    })
}

#[tauri::command]
pub(crate) async fn translation_read_selection(
    caller: WebviewWindow,
    session_id: String,
) -> Result<Option<String>, PublicError> {
    check_window(&caller, "launcher")?;
    let app = caller.app_handle().clone();
    plugins::require(&app, &session_id, View::Translation)?;
    let launcher = app.state::<Launcher>();
    let Some((target, version)) = launcher.translation_foreground(&session_id)? else {
        return Ok(None);
    };
    #[cfg(target_os = "macos")]
    let text = on_main(app.clone(), move |app| {
        let launcher = app.state::<Launcher>();
        if launcher.version() != version {
            return Err(AppError::StaleSession);
        }
        Ok(crate::platform::selected_text(
            &target,
            translation::MAX_TEXT,
        ))
    })
    .await?;
    #[cfg(target_os = "windows")]
    let text = tauri::async_runtime::spawn_blocking(move || {
        crate::platform::selected_text(&target, translation::MAX_TEXT)
    })
    .await
    .map_err(|_| AppError::Unavailable)?;
    plugins::require(&app, &session_id, View::Translation)?;
    if launcher.version() != version {
        return Err(AppError::StaleSession.into());
    }
    Ok(text.filter(|text| text.len() <= translation::MAX_TEXT && !text.trim().is_empty()))
}

#[tauri::command]
pub(crate) async fn translation_read_clipboard(
    caller: WebviewWindow,
    session_id: String,
) -> Result<String, PublicError> {
    check_window(&caller, "launcher")?;
    let app = caller.app_handle().clone();
    plugins::require(&app, &session_id, View::Translation)?;
    app.state::<Launcher>().suppress_blur(&session_id)?;
    let text = clipboard::read_text(app.clone(), 8192).await?;
    plugins::require(&app, &session_id, View::Translation)?;
    Ok(text)
}

#[tauri::command]
pub(crate) async fn translation_capture(
    caller: WebviewWindow,
    session_id: String,
    on_recognizing: tauri::ipc::Channel<()>,
) -> Result<ScreenshotCapture, PublicError> {
    check_window(&caller, "launcher")?;
    #[cfg(target_os = "macos")]
    {
        Ok(
            plugins::screenshot::capture(caller.app_handle().clone(), session_id, on_recognizing)
                .await?,
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (session_id, on_recognizing);
        Err(AppError::Unavailable.into())
    }
}

#[derive(serde::Serialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub(crate) enum ScreenshotCapture {
    #[cfg(target_os = "macos")]
    Cancelled,
    #[cfg(target_os = "macos")]
    NoText,
    #[cfg(target_os = "macos")]
    Recognized { lines: Vec<OcrLine> },
}

#[cfg(target_os = "macos")]
#[derive(serde::Serialize)]
pub(crate) struct OcrLine {
    pub text: String,
    pub language: Option<String>,
}

#[tauri::command]
pub(crate) async fn translation_submit(
    caller: WebviewWindow,
    request: translation::Request,
) -> Result<translation::Translation, PublicError> {
    check_window(&caller, "launcher")?;
    Ok(translation::Service::submit(caller.app_handle().clone(), request).await?)
}

#[tauri::command]
pub(crate) async fn translation_cancel(
    caller: WebviewWindow,
    session_id: String,
    request_id: u64,
) -> Result<(), PublicError> {
    check_window(&caller, "launcher")?;
    translation::current_view(caller.app_handle(), &session_id)?;
    if request_id >= 1 << 53 {
        return Err(AppError::InvalidInput.into());
    }
    caller
        .state::<translation::Service>()
        .cancel(&session_id, request_id);
    Ok(())
}

#[tauri::command]
pub(crate) async fn translation_copy(
    caller: WebviewWindow,
    session_id: String,
    request_id: u64,
) -> Result<(), PublicError> {
    check_window(&caller, "launcher")?;
    Ok(translation::Service::copy(caller.app_handle().clone(), session_id, request_id).await?)
}

#[tauri::command]
pub(crate) async fn clipboard_query(
    caller: WebviewWindow,
    session_id: String,
    text: String,
    cursor: Option<String>,
    list: Option<plugins::clipboard::List>,
) -> Result<plugins::clipboard::Page, PublicError> {
    check_window(&caller, "launcher")?;
    Ok(History::query(
        caller.app_handle().clone(),
        session_id,
        text,
        cursor,
        list.unwrap_or_default(),
    )
    .await?)
}

#[tauri::command]
pub(crate) async fn clipboard_get(
    caller: WebviewWindow,
    session_id: String,
    id: String,
    list: Option<plugins::clipboard::List>,
) -> Result<plugins::clipboard::Detail, PublicError> {
    check_window(&caller, "launcher")?;
    Ok(History::detail(
        caller.app_handle().clone(),
        session_id,
        id,
        list.unwrap_or_default(),
    )
    .await?)
}

#[tauri::command]
pub(crate) async fn clipboard_restore(
    caller: WebviewWindow,
    session_id: String,
    request_id: u64,
    id: String,
    list: Option<plugins::clipboard::List>,
    paste: Option<bool>,
) -> Result<plugins::clipboard::PasteOutcome, PublicError> {
    check_window(&caller, "launcher")?;
    Ok(History::restore(
        caller.app_handle().clone(),
        session_id,
        request_id,
        id,
        paste.unwrap_or(false),
        list.unwrap_or_default(),
    )
    .await?)
}

#[tauri::command]
pub(crate) async fn clipboard_delete(
    caller: WebviewWindow,
    session_id: String,
    request_id: u64,
    id: String,
    list: Option<plugins::clipboard::List>,
) -> Result<(), PublicError> {
    check_window(&caller, "launcher")?;
    Ok(History::delete(
        caller.app_handle().clone(),
        session_id,
        request_id,
        id,
        list.unwrap_or_default(),
    )
    .await?)
}

#[tauri::command]
pub(crate) async fn clipboard_add_favorite(
    caller: WebviewWindow,
    session_id: String,
    request_id: u64,
    id: String,
) -> Result<(), PublicError> {
    check_window(&caller, "launcher")?;
    Ok(History::add_favorite(caller.app_handle().clone(), session_id, request_id, id).await?)
}

#[tauri::command]
pub(crate) async fn clipboard_clear(caller: WebviewWindow) -> Result<u64, PublicError> {
    check_window(&caller, "settings")?;
    Ok(History::clear(caller.app_handle().clone()).await?)
}

#[tauri::command]
pub(crate) async fn clipboard_check_permission(
    caller: WebviewWindow,
) -> Result<plugins::clipboard::CaptureStatus, PublicError> {
    check_window(&caller, "settings")?;
    match clipboard::read_text(caller.app_handle().clone(), 8192).await {
        Ok(_) | Err(AppError::NotFound | AppError::InvalidInput) => {}
        Err(error) => return Err(error.into()),
    }
    let history = caller.state::<History>();
    history.barrier();
    Ok(history.status())
}

#[tauri::command]
pub(crate) async fn apps_add_folder(
    caller: WebviewWindow,
    expected_revision: u32,
) -> Result<Settings, PublicError> {
    check_window(&caller, "settings")?;
    let app = caller.app_handle().clone();
    let selected = crate::platform::apps::pick_folder(app.clone()).await?;
    Ok(on_main(app, move |app| {
        let shortcuts = app.state::<Shortcuts>();
        let mut paths = shortcuts.app_dirs();
        if let Some(selected) = selected.filter(|selected| !paths.contains(selected)) {
            paths.push(selected);
            return shortcuts.change_app_dirs(app, expected_revision, paths);
        }
        Ok(shortcuts.snapshot(app))
    })
    .await?)
}

#[tauri::command]
pub(crate) async fn apps_remove_folder(
    caller: WebviewWindow,
    expected_revision: u32,
    index: usize,
) -> Result<Settings, PublicError> {
    check_window(&caller, "settings")?;
    Ok(on_main(caller.app_handle().clone(), move |app| {
        let shortcuts = app.state::<Shortcuts>();
        let mut paths = shortcuts.app_dirs();
        if index >= paths.len() {
            return Err(AppError::NotFound);
        }
        paths.remove(index);
        shortcuts.change_app_dirs(app, expected_revision, paths)
    })
    .await?)
}

#[cfg(test)]
mod tests {
    #[test]
    fn deepl_keys_allow_the_free_suffix_only_at_the_end() {
        assert!(super::valid_deepl_key("example-key:fx"));
        assert!(super::valid_deepl_key("example-key"));
        assert!(!super::valid_deepl_key(":fx"));
        assert!(!super::valid_deepl_key("example:fx:fx"));
        assert!(!super::valid_deepl_key("example\nkey"));
    }

    #[test]
    fn capabilities_scope_sensitive_commands_to_their_intended_window() {
        fn permissions(json: &str, window: &str) -> Vec<String> {
            let value: serde_json::Value = serde_json::from_str(json).unwrap();
            assert_eq!(value["windows"], serde_json::json!([window]));
            value["permissions"]
                .as_array()
                .unwrap()
                .iter()
                .map(|permission| permission.as_str().unwrap().to_owned())
                .collect()
        }
        let launcher = permissions(include_str!("../capabilities/launcher.json"), "launcher");
        let settings = permissions(include_str!("../capabilities/settings.json"), "settings");
        for command in [
            "allow-result-execute",
            "allow-translation-submit",
            "allow-translation-capture",
            "allow-translation-read-selection",
            "allow-clipboard-get",
            "allow-clipboard-add-favorite",
        ] {
            assert!(launcher.iter().any(|permission| permission == command));
            assert!(!settings.iter().any(|permission| permission == command));
        }
        for command in [
            "allow-settings-update",
            "allow-settings-open-link",
            "allow-shortcut-recording",
            "allow-translation-set-credential",
            "allow-clipboard-clear",
        ] {
            assert!(settings.iter().any(|permission| permission == command));
            assert!(!launcher.iter().any(|permission| permission == command));
        }
    }
}

#[tauri::command]
pub(crate) async fn app_icon(
    caller: WebviewWindow,
    session_id: String,
    key: String,
) -> Result<tauri::ipc::Response, PublicError> {
    check_window(&caller, "launcher")?;
    caller
        .state::<Launcher>()
        .require_view(&session_id, View::Search)?;
    caller
        .state::<crate::core::apps::Registry>()
        .authorize_icon(&session_id, &key)?;
    let bytes = crate::core::apps::get_icon(caller.app_handle(), &key).await?;
    Ok(tauri::ipc::Response::new(bytes))
}
