# VTools 启动器

**简体中文** · [English](README.en.md) · [开发指南](#开发指南)

VTools 是 macOS 和 Windows 上的键盘启动器。按一次快捷键，就能打开应用、找回复制过的内容，或翻译一段文字。macOS 还支持框选屏幕上的文字直接翻译。

## 快速上手

1. **安装 VTools**

   在 macOS 26 或更高版本上，打开 DMG，将 VTools 拖到「应用程序」后启动。在 Windows 上运行 EXE 安装程序，安装 WebView2 时需要联网。

2. **呼出搜索框**

   macOS 按 <kbd>⌘</kbd> + <kbd>Space</kbd>，Windows 按 <kbd>Ctrl</kbd> + <kbd>Space</kbd>。如果快捷键被占用，从菜单栏或系统托盘打开「设置 → 通用」更换。

3. **搜索应用**

   试试输入 `code`，用 ↑ ↓ 选择应用，按 Enter 打开。按 Esc 返回上一级或隐藏窗口。

<img src="docs/screenshots/launcher.png" width="600" alt="输入 code 后，搜索结果首行选中了 Visual Studio Code，底部显示键盘操作提示">

搜索支持中英文应用名、拼音、首字母和模糊匹配。找不到新安装的应用时，可以在「设置 → 通用 → 应用索引」重新扫描。macOS 还可以添加应用目录，Windows 会索引个人和公共开始菜单快捷方式及 AppsFolder。

## 常用功能

在搜索框输入下列任一关键词，选中命令后按 Enter。下方插件截图使用示例内容。

| 想做什么 | 输入关键词 |
| --- | --- |
| 找回复制过的内容 | `jqb`、`history`、`剪贴板历史` |
| 查找常用片段 | `sc`、`favorites`、`收藏` |
| 翻译文字 | `fy`、`translate`、`翻译` |
| 框选屏幕翻译（仅 macOS） | `ocr`、`jtfy`、`截图翻译` |
| 打开设置 | `settings`、`设置` |
| 让电脑睡眠 | `sm`、`sleep`、`睡眠` |
| 关机 | `gj`、`guanji`、`关机` |

**关机前请先保存工作。** macOS 会显示系统关机对话框，Windows 会直接向系统发送关机请求。

### 剪贴板历史与收藏

在目标输入框中呼出 VTools，输入 `jqb` 打开历史。搜索关键词或用 ↑ ↓ 选择条目，按 Enter 或双击即可粘贴回原应用。若自动粘贴不可用，点「写入剪贴板」，再切回原应用手动粘贴。

<img src="docs/screenshots/clipboard.png" width="600" alt="剪贴板历史选中了项目网址，底部可添加到收藏、删除、写入剪贴板或粘贴">

图中选中了项目网址。点「添加到收藏」，以后就能用 `sc` 找到它。历史也支持图片缩略图，单击文件条目可预览支持的音频或视频。

- **历史**在获得剪贴板访问权限后自动保存在本机，最多保留 7 天、200 条，并受 40 MiB 总量限制。可以在设置中确认清空。
- **收藏**在历史过期或清空后仍会保留。文件收藏保存的是路径，移动或删除原文件可能导致预览失效。

### 文本翻译

首次使用时，打开「设置 → 插件与命令 → 翻译」，选择 DeepL API Free 或 Pro，设置默认目标语言，输入 API 密钥并点击「保存密钥」。

输入 `fy` 打开翻译窗口。可以直接输入文本，也可以点「读取剪贴板」。确认原文后，点「翻译」或按 ⌘/Ctrl + Enter 才会将文本发送给 DeepL。

<img src="docs/screenshots/translation.png" width="600" alt="文本翻译自动检测出英语并翻译成简体中文，译文旁有复制译文按钮">

### 截图翻译（仅 macOS）

输入 `ocr`，拖动鼠标框选文字，按 Esc 可取消。松开鼠标后窗口立即显示，VTools 在本机识别文字，跳过已是目标语言的行，自动将其余文字发送给 DeepL。截图本身不会上传。

<img src="docs/screenshots/ocr.png" width="600" alt="截图翻译窗口上方可修改目标语言，中文译文下方保留两行英文识别原文">

即使所有文字都已是目标语言，窗口也会保留「识别原文」。选择其他目标语言，再点「翻译」，无需重新框选。

### 快捷键与权限

- 在「设置 → 插件与命令」中，可以为每个命令录制、替换或移除全局快捷键。支持单独使用 F2 等功能键。macOS 还支持快速按下并松开两次 Command、Control、Option 或 Shift。
- 「设置 → 通用」中的「开机启动」默认关闭。macOS 还可以分别隐藏菜单栏和 Dock 图标。
- 在「系统设置 → 隐私与安全性」中按需开启 **macOS 权限**。跨应用双击修饰键需要「输入监控」，截图翻译需要屏幕录制权限。自动粘贴需要允许 VTools 控制目标应用，macOS 27.3 请查看 [System & App Protection Override](https://support.apple.com/en-us/149699)，较早版本可查看辅助功能相关设置。
- **DeepL 密钥**保存在 macOS 钥匙串中，Windows 使用当前用户的 DPAPI 加密保存。卸载前可先关闭登录启动，卸载后个人数据仍保留在系统应用数据目录中。

## 开发指南

### 本地运行

Node.js、pnpm 和 Rust 版本分别见 [`.node-version`](.node-version)、[`package.json`](package.json) 和 [`rust-toolchain.toml`](rust-toolchain.toml)。macOS 需要 Xcode 或命令行工具，Windows 需要 MSVC C++ Build Tools、Windows SDK 和 WebView2。

```sh
pnpm install --frozen-lockfile
pnpm dev
```

如果 PATH 中找不到 Cargo，启动脚本会尝试工作区的 `.local/toolchain`。启动前设置 `VTOOLS_TRY_GLASS=1` 可测试原生窗口材质。运行应用时传入 `--background` 可只驻留后台。

### 检查与测试

```sh
pnpm exec eslint src
pnpm exec tsc --noEmit
pnpm exec vitest run
pnpm exec vite build
cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
cargo clippy --manifest-path src-tauri/Cargo.toml --locked --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml --locked
```

### 构建与签名

在目标系统上运行 `pnpm package:test` 生成 Debug 包，或运行 `pnpm package:prod` 生成 Release 包。macOS 默认输出 DMG，Windows 默认输出 NSIS 安装程序。macOS 调试自动粘贴时可用 `pnpm package:test --bundles app` 构建并从 Finder 打开应用。

本地 macOS 打包默认使用钥匙串中唯一有效的 Apple Development 证书。首次使用时，在 Xcode → Settings → Apple Accounts 中选择账号和团队，通过 Manage Certificates → ＋ → Apple Development 创建证书。缺少证书时打包会停止。若有多个证书，运行 `security find-identity -v -p codesigning`，将所选证书的 SHA-1 设为 `APPLE_SIGNING_IDENTITY`。切换签名身份后可能需要重新授权。

以下命令适用于各自平台的 CI 环境。未签名的 DMG 可在无桌面会话时写入 Finder 布局和卷图标。

```sh
CI=true pnpm package:prod --target aarch64-apple-darwin --bundles dmg --ci -- --locked
pnpm package:prod --target x86_64-pc-windows-msvc --bundles nsis --ci -- --locked
```

公开分发时，macOS 应使用 Developer ID 签名并公证，Windows 应使用 Authenticode 签名和时间戳。

### 验证范围

Apple Silicon 上已验证前端和 Rust 测试、DMG 挂载及开发签名。Windows 原生 Shell、剪贴板和 DPAPI 模块通过 MSVC 目标类型检查。双端完整验收、Windows 安装程序实测、真实 DeepL 账号调用、热键与搜索延迟 p95 及发布签名和公证仍待验证。验收用例见[技术设计 T01–T12](spotlight-launcher-technical-design.md)。
