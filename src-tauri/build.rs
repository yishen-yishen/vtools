fn main() {
    let manifest = tauri_build::AppManifest::new().commands(&[
        "launcher_ready",
        "launcher_hide",
        "launcher_resize",
        "launcher_open_settings",
        "settings_get",
        "settings_update",
        "shortcut_recording",
        "search_query",
        "app_icon",
        "result_execute",
        "apps_status",
        "apps_refresh",
        "apps_add_folder",
        "apps_remove_folder",
        "translation_configured",
        "launcher_back",
        "translation_read_clipboard",
        "translation_submit",
        "translation_cancel",
        "translation_copy",
        "clipboard_query",
        "clipboard_get",
        "clipboard_restore",
        "clipboard_delete",
        "translation_set_credential",
        "translation_clear_credential",
        "clipboard_clear",
        "clipboard_check_permission",
    ]);
    tauri_build::try_build(tauri_build::Attributes::new().app_manifest(manifest))
        .expect("failed to generate Tauri permissions");
}
