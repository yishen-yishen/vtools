# VTools 启动器

**简体中文** · [English](README.en.md)

VTools 是 macOS 和 Windows 的常驻启动器。呼出后可以用中英文名称、拼音、首字母或模糊输入搜索本机应用。方向键选择，Enter 打开，Esc 返回或隐藏。

## 本地运行

使用 `.node-version`、`package.json` 和 `rust-toolchain.toml` 中的工具链。macOS 版本面向 macOS 26 及以上，开发需要 Xcode 或命令行工具。Windows 开发需要 MSVC C++ Build Tools、Windows SDK 和 WebView2。

```sh
pnpm install --frozen-lockfile
pnpm dev
```

终端找不到 Cargo 时，脚本会尝试工作区的 `.local/toolchain`。

在 macOS 上调试自动粘贴时，可以用 `pnpm package:test --bundles app` 生成 `.app` 并从 Finder 启动。开发版重新编译后，macOS 可能判定现有辅助功能授权与当前签名不匹配，即使设置中的开关仍显示开启。遇到这种情况，请移除旧条目，再把当前 `.app` 加回「隐私与安全性」中的辅助功能授权列表。

默认热键为 macOS 的 Command+Space 和 Windows 的 Ctrl+Space。热键冲突时可从菜单栏或系统托盘打开启动器、改键。macOS 可在「设置 → 通用」隐藏菜单栏图标。窗口默认采用随系统主题变化的不透明面板。需要验证原生材质时，在启动前设置 `VTOOLS_TRY_GLASS=1`。

在 macOS 上，点击快捷键录制按钮后，可以快速按下并松开 Command、Control、Option 或 Shift 两次。跨应用触发双击快捷键需要在「系统设置 → 隐私与安全性 → 输入监控」中允许 VTools。

## 功能

- 应用索引在后台更新，可以在设置中手动重新扫描。macOS 可通过系统选择器添加安装目录。Windows 索引用户与公共开始菜单快捷方式和 AppsFolder。
- 搜索「翻译」进入 DeepL 表单。设置支持 Free、Pro 和默认目标语言。密钥保存在 macOS Keychain 或由 Windows 当前用户 DPAPI 加密的文件中。只有点击翻译或按下 Cmd/Ctrl+Enter 才会提交文本。
- 剪贴板历史中，文本在列表中显示摘要，图片直接显示缩略图，单击文件条目可预览支持格式的音频或视频。双击或按回车可将条目粘贴到唤起历史前的应用，macOS 自动粘贴需要辅助功能权限。也可以选择「写入剪贴板」后手动粘贴。
- 在剪贴板历史中选中条目并点击「添加到收藏」，可通过「剪贴板收藏」命令单独打开、搜索或移除收藏。收藏保存在本机，历史过期或清空后仍可访问。
- 系统允许访问后会自动在本机采集剪贴板历史，最多保留 200 条、7 天，同时按内容体积修剪。清空历史需在设置中确认。收藏的文件条目保存文件路径，原文件移动或删除后可能无法预览。
- 在「设置 → 插件与命令」点击录制按钮，可为插件和内置命令单独设置、替换或移除全局快捷键。
- 输入 `gj`、`关机` 或 `guanji` 可找到关机命令。macOS 会打开系统关机弹窗，Windows 会向系统发出关机请求。
- 输入 `睡眠`、`sleep` 或 `sm` 可找到睡眠命令。
- 登录启动默认关闭，可在设置启用。以 `--background` 启动时只驻留。卸载前可关闭登录启动。应用数据可从系统的应用数据目录中手动清理，卸载保留个人数据。

## 验证与打包

```sh
pnpm exec eslint src
pnpm exec tsc --noEmit
pnpm exec vitest run
pnpm exec vite build
cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
cargo clippy --manifest-path src-tauri/Cargo.toml --locked --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml --locked
```

在目标系统上运行 `pnpm package:test` 生成 Debug 测试包，或运行 `pnpm package:prod` 生成 Release 生产包。macOS 默认生成 DMG，Windows 默认生成 NSIS 安装程序（EXE）。未签名的 DMG 会在打包时写入 Finder 布局和卷图标，无需桌面会话。

本地 macOS 打包默认使用钥匙串中唯一有效的 Apple Development 证书。首次使用时，在 Xcode → Settings → Apple Accounts 中选择账号和团队，通过 Manage Certificates → ＋ → Apple Development 创建证书。缺少证书时打包会停止。有多个证书时，运行 `security find-identity -v -p codesigning`，将所选证书的 SHA-1 设为 `APPLE_SIGNING_IDENTITY`。首次从临时签名切换时可能需要重新授权。CI 保留原有签名配置。

```sh
CI=true pnpm package:prod --target aarch64-apple-darwin --bundles dmg --ci -- --locked
pnpm package:prod --target x86_64-pc-windows-msvc --bundles nsis --ci -- --locked
```

[双平台制品工作流](.github/workflows/packages.yml)生成开发包和 SHA-256 校验文件。正式分发需要使用受保护的发布环境，为 macOS 应用进行 Developer ID 签名和公证，为 Windows 制品进行 Authenticode 签名和时间戳。Windows 安装包使用联网的 WebView2 Bootstrapper。

## 验收记录

- Apple Silicon macOS 27.2.1 完成 Rust、前端测试和开发包构建。Windows 原生 Shell、剪贴板与 DPAPI 模块通过 MSVC 目标类型检查。
- 双端 T01–T12 实机验收、Windows 安装包运行、DeepL 真实账号调用、热键和搜索 p95、签名与公证仍待记录。验收项目见[技术设计](spotlight-launcher-technical-design.md)。
