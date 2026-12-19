# VTools Launcher

[简体中文](README.md) · **English**

VTools is a desktop launcher for macOS and Windows. Search installed apps by Chinese or English names, pinyin, initials, or fuzzy matches. Use the arrow keys to select a result, Enter to open it, and Esc to go back or hide the launcher.

## Local development

Use the versions specified in `.node-version`, `package.json`, and `rust-toolchain.toml`. The Mac build targets macOS 26 or later and requires Xcode or the command-line tools to build. Windows development requires MSVC C++ Build Tools, the Windows SDK, and WebView2.

```sh
pnpm install --frozen-lockfile
pnpm dev
```

If Cargo is missing from PATH and the workspace has a toolchain in `.local/toolchain`, the launcher script will try that toolchain.

To debug automatic paste on macOS, run `pnpm package:test --bundles app` and open the resulting `.app` from Finder. Rebuilding a development app can invalidate its existing Accessibility authorization while System Settings still shows the switch as enabled. If that happens, remove the old entry and add the current `.app` back to the Accessibility list under Privacy & Security.

The default shortcut is Command+Space on macOS and Ctrl+Space on Windows. If it conflicts with another shortcut, open the launcher from the menu bar or system tray to change it. On macOS, the menu bar icon can be hidden under **Settings → General**. The launcher uses an opaque panel that follows the system appearance. To test native window materials, set `VTOOLS_TRY_GLASS=1` before launching.

On macOS, click a shortcut recorder, then quickly press and release Command, Control, Option, or Shift twice. To use double-tap shortcuts across apps, allow VTools under **System Settings → Privacy & Security → Input Monitoring**.

## Features

- **App search.** The app index updates in the background and can be rescanned in Settings. On macOS, you can add application directories using the system folder picker. On Windows, VTools indexes user and shared Start menu shortcuts and AppsFolder.
- **Translation.** Search for `translate` to open the DeepL form. Settings support Free and Pro accounts and a default target language. API keys are kept in macOS Keychain or in a file protected by Windows DPAPI for the current user. VTools sends the text to DeepL when you click Translate or press Command/Ctrl+Enter.
- **Clipboard history.** Text entries show a summary, images appear as thumbnails, and files can be selected to preview supported audio and video formats. Double-click an entry or press Enter to paste it into the previous app. Automatic paste on macOS requires Accessibility permission. You can also write an entry to the clipboard and paste it manually.
- **Clipboard favorites.** Select a history entry and add it to favorites. Search for `favorites` to open, search, or remove saved entries. Favorites stay on the device and remain available after history expires or is cleared. File entries store their original paths, so previews can fail if the files are moved or deleted.
- **Clipboard retention.** After the system grants clipboard access, VTools keeps history on the device for up to seven days and 200 entries, subject to a storage size limit. Clearing history requires confirmation in Settings.
- **Command shortcuts.** Record, replace, or remove global shortcuts for individual plugins and built-in commands under **Settings → Plugins and Commands**.
- **Shutdown.** Search for `gj`, `关机`, or `guanji`. On macOS, this opens the system shutdown dialog. On Windows, it sends a shutdown request to the operating system.
- **Sleep.** Search for `睡眠`, `sleep`, or `sm`.
- **Launch at login.** Disabled by default and adjustable in Settings. Start with `--background` to keep the app running without opening the launcher. You can disable launch at login before uninstalling. The uninstaller leaves personal data in the system application data directory, where you can remove it manually.

## Checks and packaging

```sh
pnpm exec eslint src
pnpm exec tsc --noEmit
pnpm exec vitest run
pnpm exec vite build
cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
cargo clippy --manifest-path src-tauri/Cargo.toml --locked --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml --locked
```

On the target operating system, run `pnpm package:test` for a debug package or `pnpm package:prod` for a release package. macOS builds a DMG and Windows builds an NSIS installer (EXE) by default. Unsigned DMGs include a Finder layout and volume icon even when built without a desktop session.

Local macOS packaging uses the single valid Apple Development identity in your keychain. In Xcode → Settings → Apple Accounts, select your account and team, then choose Manage Certificates → + → Apple Development. Packaging stops if no identity is available. For multiple identities, use `security find-identity -v -p codesigning` and set `APPLE_SIGNING_IDENTITY` to the chosen SHA-1. Switching from ad hoc signing may require granting permissions again. CI retains its existing signing configuration.

```sh
CI=true pnpm package:prod --target aarch64-apple-darwin --bundles dmg --ci -- --locked
pnpm package:prod --target x86_64-pc-windows-msvc --bundles nsis --ci -- --locked
```

The [desktop packages workflow](.github/workflows/packages.yml) produces development packages and SHA-256 checksum files. Production distribution requires Developer ID signing and notarization on macOS and Authenticode signing and timestamping on Windows. The Windows installer uses the online WebView2 Bootstrapper.

## Verification status

- Rust tests, frontend tests, and a development package build were completed on Apple Silicon macOS 27.2.1. The Windows Shell, clipboard, and DPAPI modules passed checks targeting MSVC.
- Full desktop acceptance (T01–T12), running the Windows installer, testing with a live DeepL account, measuring p95 shortcut and search latency, and signing and notarization still need verification. See the [technical design (Chinese)](spotlight-launcher-technical-design.md) for the acceptance cases.
