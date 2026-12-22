# VTools Launcher

[简体中文](README.md) · **English** · [Developer guide](#developer-guide)

VTools is a keyboard launcher for macOS and Windows. Use one shortcut to open apps, find something you copied earlier, or translate text. On macOS, you can also select an area of the screen to translate the text inside it.

## Quick start

1. **Install VTools.** On macOS 26 or later, open the DMG, drag VTools into Applications, and launch it. On Windows, run the EXE installer. Installing WebView2 requires an internet connection.
2. **Open the launcher.** Press <kbd>⌘</kbd> + <kbd>Space</kbd> on macOS or <kbd>Ctrl</kbd> + <kbd>Space</kbd> on Windows. If another app uses that shortcut, open **Settings → General** from the menu bar or system tray to change it.
3. **Find an app.** Try typing `code`. Use ↑ and ↓ to select a result and press Enter to open it. Press Esc to go back or hide the launcher.

<img src="docs/screenshots/launcher.png" width="600" alt="Searching for code selects Visual Studio Code. The footer shows the navigation keys.">

Search supports Chinese and English names, pinyin, initials, and fuzzy matching. If a newly installed app is missing, rescan under **Settings → General → App Index**. On macOS, you can add application folders. On Windows, VTools indexes personal and shared Start menu shortcuts and AppsFolder.

## Features

Type any keyword below, select the command, and press Enter. The screenshots show the Chinese interface. Plugin examples use sample data.

| Task | Search terms |
| --- | --- |
| Find something you copied | `jqb`, `history`, `剪贴板历史` |
| Find a saved snippet | `sc`, `favorites`, `收藏` |
| Translate text | `fy`, `translate`, `翻译` |
| Translate part of the screen (macOS only) | `ocr`, `jtfy`, `截图翻译` |
| Open settings | `settings`, `设置` |
| Put the computer to sleep | `sm`, `sleep`, `睡眠` |
| Shut down | `gj`, `guanji`, `关机` |

**Save your work before choosing Shut Down.** On macOS, VTools opens the system shutdown dialog. On Windows, it sends a shutdown request directly to the operating system.

### Clipboard history and favorites

With the cursor in the destination field, open VTools and type `jqb`. Search your history or use ↑ and ↓ to select an entry. Press Enter or double-click to paste it into the previous app. If automatic paste is unavailable, choose **Write to Clipboard** (写入剪贴板), switch back, and paste manually.

<img src="docs/screenshots/clipboard.png" width="600" alt="Clipboard history with the project URL selected and actions to save, delete, copy, or paste it.">

To keep the project URL shown above, click **Add to Favorites** (添加到收藏). Type `sc` to find it later. History also shows image thumbnails. Select a file to preview supported audio or video formats.

- **History** is stored locally once you grant clipboard access. VTools keeps up to 200 entries for up to seven days, subject to a 40 MiB total limit. Clearing history requires confirmation in Settings.
- **Favorites** remain available after history expires or is cleared. File favorites store paths, so moving or deleting the original can break previews.

### Text translation

Open **Settings → Plugins and Commands → Translation**. Choose DeepL API Free or Pro, set your default target language, enter your API key, and click **Save Key** (保存密钥).

Type `fy` to open the translator. Enter text or click **Read Clipboard** (读取剪贴板). VTools sends the text to DeepL only when you click **Translate** (翻译) or press ⌘/Ctrl + Enter.

<img src="docs/screenshots/translation.png" width="600" alt="The translator detects English and shows a Simplified Chinese translation with a Copy Translation button.">

### Screenshot translation (macOS only)

Type `ocr` and drag to select text on the screen. Press Esc to cancel. When you release the mouse, the window opens immediately. VTools recognizes text locally, skips lines already in the target language, and automatically sends the remaining text to DeepL. The screenshot stays on your Mac.

<img src="docs/screenshots/ocr.png" width="600" alt="The target language selector appears above the translation and two lines of recognized English text.">

The original text (识别原文) stays visible even if every line already matches the target language. Choose another language and click **Translate** (翻译) to reuse the same selection.

### Shortcuts and permissions

- **Settings → Plugins and Commands** lets you record, replace, or remove a global shortcut for each command. You can use a single function key such as F2. On macOS, you can also double-tap Command, Control, Option, or Shift.
- **Settings → General** lets you enable launch at login, which is off by default. On macOS, you can hide the menu bar and Dock icons independently.
- **macOS permissions** are under **System Settings → Privacy & Security**. Double-tapping modifiers across apps requires Input Monitoring. Screenshot translation requires screen recording access. Automatic paste needs permission to control the destination app. On macOS 27.3, see [System & App Protection Override](https://support.apple.com/en-us/149699). On earlier versions, check the accessibility controls.
- **Data and removal.** VTools stores your DeepL key in macOS Keychain or encrypts it with Windows DPAPI for the current user. You can turn off launch at login before uninstalling. Personal data stays in the system application data directory after uninstalling.

## Developer guide

### Local development

Use the Node.js, pnpm, and Rust versions in [`.node-version`](.node-version), [`package.json`](package.json), and [`rust-toolchain.toml`](rust-toolchain.toml). macOS requires Xcode or the command-line tools. Windows requires MSVC C++ Build Tools, the Windows SDK, and WebView2.

```sh
pnpm install --frozen-lockfile
pnpm dev
```

If Cargo is missing from PATH, the launcher script checks `.local/toolchain` in the workspace. Set `VTOOLS_TRY_GLASS=1` before launching to test native window materials. Pass `--background` to the app to start it without opening the launcher.

### Checks and tests

```sh
pnpm exec eslint src
pnpm exec tsc --noEmit
pnpm exec vitest run
pnpm exec vite build
cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
cargo clippy --manifest-path src-tauri/Cargo.toml --locked --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml --locked
```

### Building and signing

On the target OS, run `pnpm package:test` for a debug build or `pnpm package:prod` for a release build. The default outputs are a DMG on macOS and an NSIS installer on Windows. To debug automatic paste on macOS, run `pnpm package:test --bundles app` and launch the app from Finder.

Local macOS packaging defaults to the single valid Apple Development identity in your keychain. In Xcode → Settings → Apple Accounts, select your account and team, then choose Manage Certificates → + → Apple Development. Packaging stops if no identity is available. If you have several, run `security find-identity -v -p codesigning` and set `APPLE_SIGNING_IDENTITY` to the chosen SHA-1. Changing signing identities may require granting permissions again.

Run each CI command on its corresponding platform. Unsigned DMGs can include the Finder layout and volume icon without a desktop session.

```sh
CI=true pnpm package:prod --target aarch64-apple-darwin --bundles dmg --ci -- --locked
pnpm package:prod --target x86_64-pc-windows-msvc --bundles nsis --ci -- --locked
```

For public distribution, use Developer ID signing and notarization on macOS and Authenticode signing and timestamping on Windows.

### Verification status

Frontend and Rust tests, DMG mounting, and development signatures have been verified on Apple Silicon. The Windows Shell, clipboard, and DPAPI modules passed MSVC target type checks. Full desktop acceptance on both platforms, the Windows installer, live DeepL requests, p95 shortcut and search latency, distribution signing, and notarization still need verification. See [acceptance cases T01–T12 in the technical design (Chinese)](spotlight-launcher-technical-design.md).
