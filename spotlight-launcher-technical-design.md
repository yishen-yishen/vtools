# macOS / Windows Spotlight 式启动器技术方案

面向 Codex 的实现规格 · 2026-12-03

## 1. 产品范围与交付约定

构建一个供个人使用的常驻桌面启动器。热键呼出搜索框，可用键盘搜索和启动应用。内置翻译和剪贴板历史(通过插件实现)。React 复用界面和交互，Rust 负责业务、数据和原生调用，平台适配层吸收系统行为差异。

| 优先级 | 交付内容 |
| --- | --- |
| P0 启动器核心 | 单实例、托盘救援入口、全局热键、无边框圆角窗口、原生毛玻璃及回退、焦点与多屏、应用发现/图标/启动、键盘导航、中英文模糊搜索、内置插件注册表 |
| P1 完整首版 | 翻译、剪贴板历史（文本、图片、文件）、使用频率和最近使用排序、设置、开机自启动、双平台安装包 |
| 范围外 | 动态第三方插件及市场、插件兼容层、webdav同步（设置、插件、插件设置等）、自动粘贴 |

| 平台  | 测试与发布约定 |
| --- | --- |
| macOS Apple Silicon  | macOS 26，特别验证 Space、全屏和剪贴板隐私 |
| Windows x64      | Windows 11 是主验收环境 |



## 2. 技术栈与架构

| 层 | 技术与职责 |
| --- | --- |
| 宿主 | Tauri 2，macOS 使用 WKWebView，Windows 使用 WebView2 |
| UI | React、TypeScript strict、Vite、Tailwind CSS 4、按需 Radix UI、Zustand。依赖本地打包 |
| Rust | Tokio、serde、tracing、thiserror/anyhow。命令边界统一返回公开错误 |
| 搜索与图标 | nucleo-matcher、pinyin、image。搜索走不可变内存快照 |
| 数据与网络 | rusqlite bundled SQLite、tauri-plugin-store 的 Rust API、reqwest |
| 系统集成 | Tauri global-shortcut、single-instance、autostart 与托盘。macOS 用 objc2 / AppKit / Foundation / Security，Windows 用 windows-rs / Win32 / Shell COM / DWM |
| 工程 | pnpm、Cargo、GitHub Actions。原型阶段选择互相兼容的稳定依赖，提交锁文件和工具链配置 |

采用单仓库、模块化单体。一个应用实例承载 `launcher` 与按需创建的 `settings`，系统 WebView 可以有自己的子进程。Rust IPC 层只做反序列化、调用者与会话校验、调度、公开错误映射。业务层接收平台接口，前端只消费统一 DTO 和可用性状态。

```text
src/
  app/                    本地路由与入口
  windows/{launcher,settings}/
  components/             SearchInput, ResultList, ActionPanel, ShortcutHint
  features/               键盘、会话、设置
  plugins/{translation,clipboard}/
  services/{ipc.ts,events.ts}
  types/
src-tauri/
  src/{lib.rs,main.rs,state.rs,error.rs}
  src/commands/
  src/core/{window,shortcut,search,app_registry,plugin}/
  src/platform/{mod.rs,traits.rs}
  src/platform/{macos,windows}/  apps, icons, window, focus, clipboard, credentials
  src/plugins/{translation,clipboard}/
  src/storage/{database,migrations,repositories}/
  capabilities/
  tauri.conf.json
  tauri.macos.conf.json
  tauri.windows.conf.json
tests/
.github/workflows/
```

Rust 平台模块和 Cargo 依赖用 `cfg(target_os = …)` 隔离。按职责实现 `AppProvider`、`IconProvider`、`WindowController`、`FocusProvider`、`ClipboardProvider`、`CredentialStore`。提供可交换的调度句柄，例如 `AppsHandle::scan/launch`、`ClipboardHandle::read/write/subscribe`。句柄可以跨线程，原生对象留在创建与调用所要求的线程。平台层向上返回扫描快照、图标字节、结构化错误、不透明焦点令牌等普通 Rust 值。避免在锁内等待原生、IO 或网络操作。

- **UI 线程**负责窗口位置、显示、焦点、生命周期。AppKit 工作经 `run_on_main_thread` 等调度机制完成。后台解析 bundle 元数据和编码图标，主线程仅执行必要的 AppKit 调用，并分批处理。
- **Windows Shell STA**负责快捷方式解析、AppsFolder、Shell 图标与启动。独立线程初始化 COM，泵送消息，释放接口后 `CoUninitialize`。启动请求优先于后台图标与扫描，长扫描分批。预估可能阻塞的第三方 Shell 调用，无无限制任务堆积，单次超时后也避免不断创建替代线程。
- **Windows 剪贴板消息线程**拥有监听 HWND 及其消息循环，与 Shell STA 分离。窗口过程只合并通知和排队。
- **搜索、IO、网络**使用独立的受限执行队列。SQLite 由专用线程独占持有连接，捕获、设置和 UI 线程不得同步等待数据库写入。
- **启动与退出**先处理单实例、配置、托盘和热键，再初始化缓存、扫描和启用的插件。预创建隐藏 WebView 时用 ready 握手。退出先停止新任务、移除热键和监听，取消网络，限时完成已排队的持久化并关闭工作线程。

## 3. 全局热键、窗口与焦点

### 3.1 公共窗口体验

启动器初始隐藏并预加载。建议宽 680 逻辑像素，搜索栏高 64，结果行高 48–52，最小高约 80，结果区上限 480，总高上限 600，圆角 12–16。响应式收缩至工作区。搜索栏顶部固定，结果向下展开，超出时区内滚动。默认跟随系统主题，可选浅色与深色。设置窗口使用普通标题栏和独立标签 `settings`。

基础配置为 `visible: false`、`focus: false`、`decorations: false`、`resizable: false`、`alwaysOnTop: true`。保持窗口可聚焦。任务栏/Dock 和背景由平台配置决定。先验证原生材质与 WebView 背景的合成，再启用透明选项，避免同时叠加两套效果。托盘菜单至少有呼出、设置、暂停或恢复剪贴板记录、退出。首次手动打开安装包应用时可呼出，开机启动只驻留。二次手动启动由单实例回调聚焦已存在实例，禁止第二实例建立写库和监听。

### 3.2 热键

macOS 默认 cmd+Space，Windows 默认 ctrl+Space。Windows 的系统窗口菜单、PowerToys 以及输入法可能竞争这些组合。注册冲突时通过托盘提供设置，明确显示当前未注册状态。

热键由 Rust 注册和处理。只在 Pressed 边沿触发，使用 Released 解锁。原型测锁屏、休眠后丢失 release 的情形，恢复时清理门闩，并结合实际插件行为限制重触发。事务换键时先注册新组合，校验成功再提交设置并移除旧键。同一组合为无操作。持久化失败应撤销新注册，最终状态以实际注册结果为准，向设置页报告失败。托盘入口永远可用。参考 [Tauri Global Shortcut](https://v2.tauri.app/plugin/global-shortcut/)。

### 3.3 Rust 状态机

`Hidden → Showing → Visible → Hiding → Hidden`。所有事件进入同一个控制器，包含热键、托盘、窗口焦点、IPC、原生完成回调和定时器。过渡期间合并为最新的显隐意图。每次呼出生成 `sessionId`。定时器、搜索、DOM 聚焦请求和视图动作均携带会话标识。过期回调不得隐藏、移动或聚焦当前会话。

1. 捕获原前台应用/窗口及鼠标所在显示器，固定该次会话的搜索栏锚点。
2. 创建会话，将查询、选择、插件视图重置，设置窗口位置与初始高度，显示并尝试原生聚焦。
3. Rust 推送当前会话状态。UI 已 ready 时立即对搜索框聚焦，冷启动时 ready 响应补齐状态。窗口可见但 Windows 前台激活失败时仍允许鼠标点击。
4. Rust 收到 `WindowEvent::Focused(false)` 后启动约 100ms 的可取消复核。只有会话仍有效、曾确实获焦且仍失焦时才隐藏。恢复焦点取消计时。显示初期设置有界保护，原生对话框用有超时的抑制令牌。对输入法候选窗实测和处理，不能单靠浏览器 blur 或持续抑制隐藏。
5. 隐藏复用同一 WebView。系统点击切出、Alt+Tab、用户在别处已取得焦点时尊重用户选择。再次呼出时旧会话异步结果作废。

| 隐藏原因 | 后续行为 |
| --- | --- |
| 顶层 Esc、热键 | 当启动器仍拥有焦点且原目标有效时，尽力恢复原前台 |
| 失焦 | 由用户的新前台窗口继续持有焦点 |
| 启动应用 | 保存本次目标后隐藏并按系统方式启动。失败且尚未开始其他会话、用户未切到别处时，可在新会话恢复查询并显示错误，否则经托盘反馈 |
| 剪贴板历史恢复 | 写入成功后隐藏，尽力恢复原前台。用户自行粘贴。写入失败留在当前视图 |
| 打开设置 | 隐藏启动器并聚焦设置。设置的系统对话框归设置窗口管理 |

### 3.4 macOS 原生行为

- 默认使用 Tauri 创建的 `NSWindow`，通过 Tauri 原生句柄在 AppKit 主线程配置浮动层级、阴影及 `Accessory` 激活策略。验证无边框窗口能成为 key window，必要时调用 AppKit 的 `makeKeyAndOrderFront` 和可用的应用激活 API；再由前端设置 DOM 焦点。
- 实测普通桌面、多个 Space、全屏应用与多显示器。候选策略为 `canJoinAllSpaces` 加 `fullScreenAuxiliary`。把 `moveToActiveSpace` 作为独立策略评估。只有普通窗口无法满足核心行为时才评估自建 NSPanel 宿主与 WebView 绑定，禁止修改已创建窗口的运行时类。
- 优先验证 Tauri window effects 与 `NSVisualEffectView` 窗后材质。macOS 26 可在 AppKit/Tauri 所选版本公开支持并实测后使用 Liquid Glass。降低透明度或材质不可用时使用同主题不透明背景。若透明 WebView 依赖 Tauri `macOSPrivateApi` / Cargo `macos-private-api`，在 Stage 0 记录结果并按站外分发验证，本方案采用站外分发路径。
- 前台记录来自 `NSWorkspace.frontmostApplication`。恢复前验证 `NSRunningApplication` 的存活和身份，避免 PID 复用。首版恢复应用级焦点。
- 使用 `NSScreen.visibleFrame` 作为工作区来源。将 AppKit 的 points 与左下角原点转换集中在平台层，覆盖菜单栏、Dock、Retina 和竖排显示器。参考 [AppKit 窗口空间行为](https://developer.apple.com/documentation/appkit/nswindow/collectionbehavior-swift.struct/canjoinallspaces)、[NSVisualEffectView](https://developer.apple.com/documentation/appkit/nsvisualeffectview)、[Tauri 配置](https://v2.tauri.app/reference/config/)。

### 3.5 Windows 原生行为

- 宿主为 HWND。优先用 Tauri 的显示、聚焦和跳过任务栏能力。需要时验证 `WS_EX_TOOLWINDOW`、`SetWindowPos` 和 `ShowWindow`；启动器必须可接收键盘。DWM 圆角仅在兼容窗口样式上使用，其他组合用主题背景及安全回退。
- 先经 Tauri 聚焦，必要时调用一次 `SetForegroundWindow`，用 `GetForegroundWindow` 核验前台结果。激活被拒绝时允许点击。无输入注入、无限抢焦点或线程输入附加技巧。原 HWND 恢复前检查存在性与 PID，必要时放弃。UAC 安全桌面和受系统保护的焦点场景遵循系统行为。
- Windows 11 build 22621 及以上先验证 Tauri 效果或公开 DWM `DWMWA_SYSTEMBACKDROP_TYPE = DWMSBT_TRANSIENTWINDOW`，后者对应 Desktop Acrylic。一次只启用一种路径并核验 WebView 合成。较旧 Win11、Win10、关闭透明、远程会话或原生绘制异常可直接使用不透明主题。CSS `backdrop-filter` 仅作为 WebView 内容层效果。
- 使用 `MonitorFromPoint` 与 `GetMonitorInfoW.rcWork` 获得工作区。响应 `WM_DPICHANGED` 或 Tauri 对应事件。尺寸从 DIP 转为目标屏物理像素后再定位，保留负坐标。参考 [Windows 前台窗口限制](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-setforegroundwindow)、[DWM 背景材质](https://learn.microsoft.com/en-us/windows/win32/api/dwmapi/ne-dwmapi-dwm_systembackdrop_type)。

两端默认选鼠标所在屏，取不到时回退到前台窗口屏或主屏。窗口水平居中，顶部锚点约在工作区高度的 25%，按实际窗口高限制在工作区，可用空间不足时缩减结果区域。显示拓扑变化时重算锚点。设备比例变更与 IPC 高度更新可合并，React 以 CSS 逻辑像素上报内容高，Rust 去重、校验、限高。

## 4. 应用发现、启动与图标

### 4.1 共享注册表

`AppInfo = { id, displayName, aliases, disambiguation?, source, iconKey?, target, fingerprint }`。平台内部的 `LaunchTarget` 是带类型的枚举，包含 Mac bundle、Windows 快捷方式、Shell 项、用户配置的 EXE。可序列化键由平台命名空间和规范身份构成。Mac 以规范 bundle 路径区分同 Bundle ID 的多个副本，Windows 优先用确认过的 AUMID 或 Shell 身份，快捷方式以规范路径为后备。稳定 ID 可由版本化身份字节做哈希，不依赖展示名称或扫描次序，原生路径保留平台的无损表示。UI 只拿稳定 ID 和展示字段。

启动即加载上次成功的快照，后台扫描并原子替换。按来源跟踪成功、部分失败和缺失，成功来源可删除已经不存在的条目，扫描失败来源保留旧数据并显示可重试状态。每次扫描至多一个运行，可合并一次尾随刷新，安装目录变化约 750ms 合并，另设低频校验与手动刷新。扫描根有界，忽略循环链接、包内部和递归上限以外的内容。启动前核验目标仍满足现有配置；条目失效触发扫描。只有原生 API 报告接受请求时才记录一次使用；该结果表示系统接受调用。

### 4.2 macOS

1. 扫描 `/Applications`、`~/Applications`、`/System/Applications` 和 `/System/Applications/Utilities`，支持用户显式添加的应用安装目录。默认检查根及有限子目录，例如 Utilities，识别 `.app` 即停止深入。
2. 使用 NSBundle/系统显示名或 plist 元数据解析 `CFBundleIdentifier`、`CFBundleDisplayName`、`CFBundleName`、`CFBundleExecutable`，将本地化名作为主名，原名和 bundle 文件名作为别名。过滤自身、内部辅助程序和 `LSBackgroundOnly`。保留可交互的 `LSUIElement` 菜单栏应用。规范化路径用于去重，同名副本用父目录或版本区分。
3. `NSWorkspace.openApplication(at:configuration:completionHandler:)` 传指定 bundle URL，配置 `activates=true`、`createsNewApplicationInstance=false`，按系统语义启动或激活。处理回调错误及超时，超时只标记结果未知，禁止自动再次启动。通过指定路径表达所选副本。
4. 监控已配置目录的安装变化，合并后校验，休眠唤醒可低频刷新。图标用 `NSWorkspace.icon(forFile:)` 获取 `NSImage`，以合适的表示转透明 PNG。参考 [NSWorkspace 启动 API](https://developer.apple.com/documentation/appkit/nsworkspace/openapplication(at:configuration:completionhandler:))。

### 4.3 Windows

1. Shell STA 用 `SHGetKnownFolderPath(FOLDERID_Programs / FOLDERID_CommonPrograms)` 获取用户和公共开始菜单实际路径，枚举受限深度的 `.lnk`。后续可选桌面快捷方式和用户通过原生选择器添加的本地 EXE。系统目录按 Known Folder 定位。
2. 通过 `IPersistFile` / `IShellLinkW` 读取路径、参数、工作目录、图标信息，避免交互式或联网 Resolve。过滤已确认的卸载、非应用和缺失记录，避免因语言或空文件路径误删有效 Shell 项。启动原始快捷方式，保留安装器定义的参数和工作目录。
3. 用 `FOLDERID_AppsFolder` 的 Shell 命名空间枚举项，提取显示名、解析身份以及能取得的 AUMID。AppsFolder 同时可能包含 Win32 与打包条目。仅在身份能确认时与 .lnk 合并，保留有独特参数/工作目录的入口；同名不直接合并。PowerShell `Get-StartApps` 用于开发对照。
4. 快捷方式和用户已配置的 EXE 用 `ShellExecuteExW` 的标准打开语义；Shell 命名空间项使用由已验证身份重新解析出的 Shell 项或 PIDL 走 Shell 调用；适用的打包应用用 `IApplicationActivationManager::ActivateApplication`。仅在明确没有提交启动时才切换启动方法。对 Win32 已打开实例，是否再起实例由目标程序决定。保留 Windows 的 UAC 行为，启动器以普通用户运行。
5. 监听开始菜单目录，结合低频刷新、手动刷新更新 AppsFolder。图标首选 `IShellItemImageFactory::GetImage` 的 icon 模式，按条目回退至 `SHGetFileInfoW` 或 `ExtractIconExW`。区分句柄所有权并释放 HBITMAP/HICON，正确处理 Alpha、预乘 Alpha 和无 Alpha 的图标掩码。参考 [Known Folders](https://learn.microsoft.com/en-us/windows/win32/shell/known-folders)、[Windows 应用激活 API](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-iapplicationactivationmanager-activateapplication)。

### 4.4 图标加载与缓存

默认 128×128 PNG，UI 显示 32–40 逻辑像素。键包含 app ID、来源指纹、缓存格式版本和像素尺寸。P0 可用来源更新时间或版本，加快捷方式图标位置等相关信息。磁盘缓存检查后才原生提取，同键合并请求、可见行优先、后台队列有界。原子写临时文件并改名。失败显示占位并负缓存，刷新后允许重试。有界磁盘缓存按最近访问清理，默认预算 64 MiB。

图标使用只读的专用 `app-icon` Tauri 协议，前端通过平台适配过的资源 URL 使用键。协议只接收固定格式哈希并查询/构造受控缓存文件名，拒绝路径穿越、任意主机、查询参数与范围外键，禁止跟随越界链接或 Windows 重解析点。返回正确的 PNG MIME。键就绪后向启动器发通知，旧键可自然回收。应用搜索 IPC 无图标字节，无任意本地文件 URL。

## 5. 搜索、排序与键盘操作

全局搜索调用 `AppSearchProvider` 和 `CommandSearchProvider`。剪贴板文本只在其专用视图搜索，翻译只在专用视图发起请求。Provider 实现 `search(query, snapshot, limit)` 并返回同一分数区间中的命中质量和稳定 ID，聚合器负责排序、限制和动作投影。输入在前端合并约 20ms，结果按 `sessionId + requestId` 过滤。后台保留最新查询，限制并发，支持协作取消。默认最多 20 条，硬上限 50。

- 索引时对显示名、别名建立 Unicode NFKC、大小写折叠、空白与分隔符折叠后的索引字段，另生成汉字拼音全拼及首字母。保留原文本与字符映射；拼音命中可省略高亮。首版可通过别名修正多音字。
- 排序先确定相关性档位：完整名称/命令命中、前缀、词首、拼音/首字母、子序列模糊。用 nucleo-matcher 算档内匹配质量。每项取最佳别名命中，避免因别名多而堆分。使用频率和最近使用仅在同档内加有界权重，例如在 0–100 分上加 0–10 分。其次用上次启动时间、规范名、稳定 ID 打破并列。
- 空查询显示近期使用应用和固定命令，无近期记录时显示稳定排序的应用。正常输入期间保留仍存在的选中项，否则选第一条。异步刷新保持滚动和选择可预测。
- 主视图方向键导航、Enter 执行主动作、Tab 按正常焦点顺序移动。可选动作面板用 Cmd/Ctrl+K，Cmd/Ctrl+, 打开设置。Esc 依次关闭候选/动作面板、返回插件上一级、关闭启动器。多行翻译表单用显式按钮或 Cmd/Ctrl+Enter 提交，普通 Enter 换行。
- 中文输入时以 composition 事件和 `isComposing` 识别 IME，实测 WKWebView / WebView2 对组合结束同一键事件的差异。候选期间 Enter、Esc、上下键留给 IME。搜索可用组合完成后的文本触发。
- 搜索框和结果列表使用一致的 combobox/listbox 语义及 `aria-activedescendant`，高亮保持可视，状态有文字反馈。验证键盘、读屏、深浅色和降低透明度。

## 6. 内置插件系统

这里的插件是编译进发行版的可信功能模块。Rust 工厂表在构建时注册服务，React 静态路由表绑定页面。扩展一个功能只需要添加 Rust 实现、页面、注册表项与契约测试。无独立插件进程、通用脚本桥或运行时加载入口。

| 类型 | ID 示例 | 用途 |
| --- | --- | --- |
| 插件 | `translation`、`clipboard` | 启停、设置与服务归属 |
| 命令 | `translation.open`、`clipboard.history` | 全局搜索词条和页面入口 |
| 内部能力 | `clipboard.readOnDemand`、`clipboard.history`、`clipboard.write`、`network.translate` | 业务授权及启停约束 |
| 页面 | `translation.form`、`clipboard.list` | 前端注册的固定视图标识 |

```ts
type BuiltinCommand = {
  id: string
  pluginId: 'translation' | 'clipboard'
  title: string
  keywords: string[]
  view: 'translation.form' | 'clipboard.list'
}
```

Rust 的注册描述包括稳定 ID、默认启用状态、设置 schema、命令列表与所需能力。TS 用编译期映射将 view 转成 List、Form 或 Detail 页面。宿主在启动时检查 ID 唯一性，契约测试校验 Rust 声明的每个 view 都有 React 实现。默认两插件的命令均可出现在搜索中，历史采集单独默认关闭，翻译服务在配置凭据前显示设置入口。

- **生命周期**：注册 → 加载设置 → 按需启动服务 → 激活视图 → 关闭视图；停用插件时先撤下搜索入口并撤销能力，停止监听、取消任务，再使打开的视图退回启动器主界面。插件停用或退出进程时释放资源。重启服务前增加 generation，旧任务不得提交写入或 UI 更新。
- **能力与实现**：能力由宿主托管，插件只获得它声明的服务句柄。命令权限和插件启用状态在 Rust 执行时再次检查。错误和服务状态统一投影为 `ready`、`disabled`、`needsSetup` 或 `unavailable`，保留明确恢复入口。
- **导航**：主结果的操作只接受注册过的动作。打开插件时保存原搜索状态，Esc 退回时恢复查询和选中项；重新呼出时从干净会话开始。
- **扩展流程**：定义 ID、动作和 DTO → 写业务逻辑与 fake → 绑定组件 → 补 settings/schema 和能力判断 → 运行注册表检查与双端打包冒烟。涉及原生能力时扩展职责明确的平台接口。

## 7. 翻译插件

### 7.1 行为和一版实现

搜索“翻译 / translate / fanyi”进入表单。源文本来自手动键入、系统标准粘贴或点击“读取当前剪贴板”。可选源语言默认自动检测，目标语言记住上次设置，初始跟随应用语言，默认简体中文。支持交换已明确的源/目标语言和复制译文。复制经同一 Rust 剪贴板写入服务，源文本或语言变更后，旧译文和复制操作立即失效。

第一版接入用户自备密钥的 DeepL API。设置页选 Free 或 Pro，使用固定的两个官方 HTTPS 主机，语言代码由 provider 能力映射，例如简体目标 `ZH-HANS`；语言列表与映射契约以实际端点和账号支持为准。测试使用模拟 provider。后续可在不改表单和 IPC 的前提下，增加新的 `TranslationProvider`。参考 [DeepL Translate API](https://developers.deepl.com/api-reference/translate/request-translation)。

```text
TranslationRequest  = { sessionId, requestId, text, sourceLang?, targetLang }
TranslationResponse = { sessionId, requestId, translatedText, detectedSourceLang? }
```

### 7.2 请求、取消与错误

- 用户点击翻译或按 Cmd/Ctrl+Enter 后才提交。首个配置页面明确说明所选服务会接收待翻译文本。读取剪贴板只填表单，即使开启历史记录也不会自动发送历史内容。
- Rust 校验非空、编码长度和语言枚举。默认上限 8 KiB UTF-8；超限保留草稿并提示缩短。以 serde 生成 JSON，reqwest 复用客户端，禁跨域重定向，连接超时约 3s，请求总超时约 12s，响应体有界，校验正常 HTTPS 证书。
- 每会话一个活动请求。新提交、修改文本/语言、退回、隐藏、插件停用均取消当前任务或使结果失效。取消本地任务时上游仍可能已处理，遇到超时/断线/429 由用户决定是否重试，避免潜在重复计费。复制译文仅允许对应当前完成请求。
- 前端呈现配置缺失、认证失败、配额耗尽、限流、网络超时、服务异常和取消。限流可显示受限的重试等待时间。Rust 输出稳定错误码及本地化提示所需字段，服务端原始响应体仅在内存中解析。
- Keychain 按 APP ID、provider 和账户类型存 Generic Password 项。Windows 使用当前用户 DPAPI 加密的小文件，原子替换；加密结果和配置的关联不一致时按缺凭据恢复。密钥只可设置、替换或清除，WebView 查询只得到 `configured`。保存成功后清空输入框，凭据和译文不进入日志或崩溃附加信息。默认无翻译历史。参考 [Apple Keychain](https://developer.apple.com/documentation/security/ksecclassgenericpassword)、[Windows DPAPI](https://learn.microsoft.com/en-us/windows/win32/api/dpapi/nf-dpapi-cryptprotectdata)。

## 8. 剪贴板历史插件

### 8.1 产品行为

首次只展示启用说明；采集需用户显式开启。按纯文本搜索、查看条目、复制到当前系统剪贴板、删除单条和清空。历史列表按 `lastSeenAt DESC, id DESC`，查询基于本地归一化文本匹配。分页默认 30 条，上限 50，使用不透明游标；库变化时递增 revision，发现过期游标就刷新，避免重复或缺项。列表仅返回截断的纯文本预览；详情按 ID 返回。有焦点时 Enter 复制并尝试返回原应用，失败留在当前页面。清空需要 UI 二次确认。

默认保留最近 **200 条、7 天。哈希按原始 UTF-8 内容计算；重收同文时更新最后出现时间，保留稳定 ID。采集开启、恢复或清空后以当前系统序号为基准，下一次变化才可能入库。

### 8.2 统一采集管线

```text
系统变更 → 版本去重 → 检查启用、权限、格式与排除标记
        → 有界文本读取 → 校验大小及自身写入来源
        → 当前采集 generation 校验 → DB 事务 upsert + 修剪
        → 向当前视图发送无文本的 revision 变化通知
```

- 这是尽力采集当前剪贴板状态。密集复制时可能合并中间快照，外部应用可能延迟提供数据。轮询与消息队列均有界，优先保持 UI 和热键响应。
- 明确跳过已知敏感/临时剪贴板标记和用户排除的来源。Windows 使用有可信数据时的剪贴板所有者进程身份，macOS 只能把前台应用当作近似线索，记录来源的置信度，未知时不以来源承诺拦截密码。默认记录仅限设备本地。暂停是处理敏感内容时可依赖的用户控制。
- 采集、清空、单条删除、手动写入有明确序列。暂停/清空先递增 generation，数据库写入前检查，清空屏障之前排队的事件不能重新入库。待写任务与写入监听串行化，按系统版本戳和应用自己的剪贴板标志确认自写；不能仅凭最近相同文本判断自写。
- 应用管理的删除覆盖 SQLite、WAL 管理与内存预览缓存。系统当前剪贴板、Windows 自身的历史及已存在的系统备份由操作系统管理。

### 8.3 macOS

使用 `NSPasteboard.general.changeCount` 按约 500ms 轮询。只在采集已启用、已恢复且系统条件允许时读文本。将 AppKit 操作调度到相应线程，活跃轮询使用可取消计时器，应用退出或暂停时停止。读取前后比较 changeCount；如果变更则丢弃不一致快照并等下一次采样。读取到支持的纯文本类型后及时复制给 Rust worker。遵循常见的临时或隐藏类型约定，例如 `org.nspasteboard.TransientType`、`org.nspasteboard.ConcealedType`，按约定跳过。应用写入 text item 时可带私有标识，记录本次 changeCount。

在支持 `accessBehavior` 的系统上运行时探测。按系统设置处理允许、拒绝、询问；避免由每次后台轮询重复触发提示。首次启用由用户发起操作验证访问，权限未确定、撤销或读取受阻时暂停后台读取并提供恢复入口。翻译视图继续提供系统标准粘贴；程序化读取失败时给出简短提示。把系统隐私提示出现时的窗口失焦列入实机验收。参考 [NSPasteboard changeCount](https://developer.apple.com/documentation/appkit/nspasteboard/changecount)、[AppKit 剪贴板隐私更新](https://developer.apple.com/documentation/updates/appkit?changes=_5&language=objc)。

### 8.4 Windows

专用 HWND 注册 `AddClipboardFormatListener`，接收 `WM_CLIPBOARDUPDATE`；移除监听后销毁窗口。用 `GetClipboardSequenceNumber` 比较版本，按当前版本合并重复通知。读取时用 `OpenClipboard` / `GetClipboardData(CF_UNICODETEXT)` / `CloseClipboard`，按 GlobalSize 和终止符安全界定 UTF-16 读取范围，小范围复制后立即关闭。系统剪贴板被占用时在有界窗口内退避重试，例如 20/50/100ms，版本改变时改处理较新内容。考虑延迟渲染和消息线程可能暂时被系统调用阻塞，UI 保持独立。

检查约定中的 `ExcludeClipboardContentFromMonitorProcessing` 以及 `CanIncludeInClipboardHistory`、`CanUploadToCloudClipboard` 的明确禁用标记，尊重来源偏好。写入时使用真实的自有 HWND 打开剪贴板，预分配全局内存后再清空当前内容，成功的 `SetClipboardData` 转移句柄所有权；失败则释放应用所有的句柄并报告，有些失败可能发生在系统剪贴板已清空之后。应用写入附加私有来源标志，首版也为历史恢复写入设置适用的本机历史/云剪贴板禁用标记。读取到的系统句柄由系统持有。参考 [剪贴板监听](https://learn.microsoft.com/en-us/windows/win32/api/winuser/nf-winuser-addclipboardformatlistener)、[剪贴板操作](https://learn.microsoft.com/en-us/windows/win32/dataxchg/clipboard-operations)、[剪贴板格式与历史标记](https://learn.microsoft.com/en-us/windows/win32/dataxchg/clipboard-formats)。

## 9. IPC 契约

`src/services/ipc.ts` 统一封装 Tauri invoke，`events.ts` 负责前端订阅与拆卸。Serde DTO 一律 camelCase，枚举用显式字符串或 kind 判别联合，ID 与时间避免 JS 精度丢失：应用 ID、会话 ID、游标为字符串，requestId 为当前视图递增的安全整数，时间为 UTC Unix 毫秒安全整数。读状态可重入。所有 mutation 按业务资源串行化，非幂等动作利用 `sessionId + requestId` 去重，禁止客户端自动重放应用启动、剪贴板写入或翻译提交。

| 命令 | 窗口 | 请求与响应 |
| --- | --- | --- |
| `launcher_ready` | launcher | 无入参 → 最新快照 `{ sessionId?, state, view, theme, configRevision }` |
| `launcher_hide`、`launcher_resize` | launcher | `{ sessionId, … }` → ack。hide 只可表达 UI 的 Esc 意图，resize 接受经限高的逻辑像素 |
| `launcher_open_settings`、`launcher_back` | launcher | `{ sessionId }` → ack。逻辑由 Rust 控制器裁决 |
| `search_query` | launcher | `{ sessionId, requestId, text, limit? }` → 同 ID + `{ snapshotRevision, results }` |
| `result_execute` | launcher | `{ sessionId, requestId, resultId, actionId }` → `executed / viewOpened`。按会话最近有效结果、当前注册表与动作白名单复核 |
| `icons_prefetch` | launcher | `{ sessionId, keys }` → ack，限数量、字符和所属结果 |
| `apps_refresh` | settings | 无入参 → `{ jobId }`。进度使用事件，重复请求可合并 |
| `settings_get`、`settings_update` | settings | 读脱敏配置；写 `{ expectedRevision, patch }` → 新配置和 revision，过期更新返回冲突 |
| `translation_set_credential`、`translation_clear_credential` | settings | 固定账号类型 + 密钥（仅写时） → `{ configured }` |
| `translation_read_clipboard` | launcher | `{ sessionId }` → 有界文本。仅当前翻译视图的显式动作 |
| `translation_submit`、`translation_cancel`、`translation_copy` | launcher | 当前会话和 requestId；提交返回译文，取消/复制返回 ack。复制由 Rust 参照当前成功结果写入剪贴板 |
| `clipboard_query`、`clipboard_get` | launcher | 当前会话 + 查询或 ID → 分页摘要或详情；仅当前历史视图可调用 |
| `clipboard_restore`、`clipboard_delete` | launcher | `{ sessionId, requestId, id }` → ack；按当前视图、能力及条目状态复核 |
| `clipboard_clear` | settings | 已在 UI 确认 → `{ revision }`，并应用采集屏障 |

```ts
type SearchResult = {
  id: string
  providerId: 'apps' | 'commands'
  kind: 'application' | 'command'
  title: string
  subtitle?: string
  iconKey?: string
  actions: { id: string; label: string; primary: boolean }[]
}

type AppError = {
  code: 'INVALID_INPUT' | 'STALE_SESSION' | 'STALE_REVISION' |
    'UNAUTHORIZED' | 'NOT_FOUND' | 'HOTKEY_CONFLICT' | 'UNAVAILABLE' |
    'PERMISSION_DENIED' | 'CLIPBOARD_BUSY' | 'STORAGE_ERROR' |
    'AUTH_FAILED' | 'RATE_LIMITED' | 'QUOTA_EXCEEDED' | 'NETWORK' |
    'TIMEOUT' | 'CANCELLED' | 'INTERNAL'
  retryable: boolean
  retryAfterMs?: number
}
```

窗口事件使用定向发送，UI 先建立监听再 ready。事件包括 `launcher://state` 与 `launcher://view`（会话 + 状态版本）、`apps://status`（jobId、revision、阶段）、`icons://ready`（键列表）、`clipboard://changed`（revision、采集状态）、`settings://changed`（仅 revision）。事件是刷新提示，窗口重建或错过事件可通过读取命令恢复一致状态。客户端只处理当前会话与更新版本。事件不携带原始路径、剪贴板正文、译文或凭据。命令错误经过本地化映射，UI 可用 code 区分分支。

## 10. 数据、迁移与恢复

通过 Tauri 路径解析用户应用数据与缓存目录，不依赖启动目录。固定 bundle identifier 保持升级路径一致。区分：

- **状态** `launcher.db`、`settings.json` 及 Windows DPAPI 凭据文件。macOS 密钥在 Keychain。
- **缓存** `icons/<hash>.png` 独立于状态，丢失可重建。生产日志落在本地日志目录，滚动保留 7 天或总计 16 MiB，超过任一阈值即回收。

| 对象 | 字段或约束 |
| --- | --- |
| `apps` | `id TEXT PRIMARY KEY, platform TEXT, source TEXT, display_name TEXT, aliases_json TEXT, target_json TEXT, fingerprint TEXT, icon_key TEXT NULL, scanned_at INTEGER`。平台目标序列化有版本且保留本机路径身份 |
| `app_usage` | `app_id TEXT PRIMARY KEY, launch_count INTEGER, last_launched_at INTEGER`。与扫描快照独立，应用暂时消失后可保留有限期使用记录 |
| `clipboard_items` | `id INTEGER PRIMARY KEY AUTOINCREMENT, content_digest BLOB UNIQUE, text TEXT, byte_len INTEGER, first_seen_at INTEGER, last_seen_at INTEGER, source_app TEXT NULL, source_confidence TEXT NULL`。加 `(last_seen_at DESC, id DESC)` 索引。UI 中 id 转为字符串 |
| `settings.json` | `schemaVersion, revision, shortcut, appearance, startAtLogin, plugins`。插件设置含开关、翻译账号类型与默认语言、剪贴板采集和排除项。密钥与剪贴板正文不写入设置 |

- SQLite 使用单写者与事务，启用 WAL、foreign_keys 和 busy timeout。扫描按来源批量提交之后才替换内存快照，应用使用计数用原子 upsert，剪贴板插入与去重、修剪同事务提交。
- `PRAGMA user_version` 记录顺序迁移，迁移与版本更新同事务完成。配置迁移先解析旧字段再写入可原子提交的新文件。Stage 0 验证所选 store 的保存语义，必要时用 Rust 原子文件写入。升级测试使用旧版本夹具。数据库/设置版本较新时禁止降级写入。打开失败保留原文件，提供明确的恢复与重新初始化步骤。
- 历史过期在启动、启用以及低频定时任务中执行。可启用 `secure_delete`，清空后适当 checkpoint/truncate 处理 WAL。删除验收以应用不可再读和可控数据库文件处理为准。不承诺对 SSD、备份或外部程序实现物理擦除。首版平衡个人使用和复杂度，历史正文保存在用户目录的 SQLite 中。依赖系统账号和磁盘安全，应用级加密是后续需求。
- 启动状态或数据库损坏不能使托盘和快捷键配置入口失联。可用时继续使用内存应用索引，状态页显示受影响的功能。图标和扫描失败独立降级。配置与操作系统状态分离时，设置读回实际热键/自启动状态并明确展示失败。

## 11. 安全、隐私与运维边界

| 边界 | 实施要求 |
| --- | --- |
| 窗口权限 | `launcher`、`settings` 使用显式指定的 Tauri capability ID，精确窗口标签，只有必要核心权限。应用自定义命令默认可从所有窗口调用，使用 AppManifest 权限定义限制，并在 Rust 命令入口用可信 WebViewWindow label 二次校验。测试命令从错误窗口调用时会被拒绝 |
| WebView | 只加载自身打包页面。生产阻止远程导航、新窗口及非预期协议。CSP 按两端 IPC origin、图标协议和本地静态资源收紧，禁止远程脚本。搜索名、剪贴板正文与翻译结果作为纯文本渲染 |
| 启动动作 | 仅接受已注册 ID 与允许动作，Rust 依据本地可信注册表获取目标。对用户添加的路径使用原生选择器，复核类型及有效性。无通用 shell、命令行、URL 或任意路径 IPC |
| 网络 | 翻译仅由 Rust 访问固定 HTTPS 端点。超时、并发、输入长度与响应体均有限制。默认无遥测、无后台翻译 |                                                             |
| 日志 | Rust 只记录错误码、耗时、条数和短期诊断 ID。凭据、剪贴板正文、翻译内容、完整应用路径与网络响应不能进入生产日志。性能测量使用合成数据 |
| FFI | 将 unsafe 缩小到平台模块，说明指针与原生句柄的来源、所有权、线程和生命周期。为 COM、HICON、HBITMAP、剪贴板内存和监听注册写清成败路径资源归属 |

参考 [Tauri Capabilities](https://v2.tauri.app/security/capabilities/) 和 [Tauri 配置](https://v2.tauri.app/reference/config/)。

## 12. 测试与性能验收

CI 运行前端单测和 Rust 单测/集成测试。原生层以 mock 平台或夹具测试纯逻辑，人工或带桌面会话的测试机承担原生交互验证。设下列测试 ID 作为开发任务和验收证据的共同索引。

| ID | 测试 | 通过条件 |
| --- | --- | --- |
| T01 | 双端热键、改键、冲突、长按、退出和重启 | 连按能按状态切换；长按只触发一次；冲突保留旧键或显示不可用；托盘可恢复；退出释放热键 |
| T02 | 显隐与焦点竞争 | 快速交替呼出/隐藏、搜索未完成即退出、打开设置、鼠标切出、修饰键切换，旧会话无权影响新会话；主动切出后不抢回焦点 |
| T03 | 原生窗口 | 两端普通桌面下获得键盘焦点；无白闪、标题栏和任务栏/Dock 噪声；支持环境有原生玻璃，禁用透明或不支持时仍清晰可用 |
| T04 | 多屏/系统限制 | macOS 全屏、不同 Space、混合 Retina；Windows Win10/Win11、100%/125%/150%/200%、负坐标、全屏和前台拒绝。验证锚点、工作区限高与可点击降级，记录 OS 限制和复现条件 |
| T05 | IME 和键盘 | 中英混输、候选期间 Enter/Esc/方向键、IME 取消、Esc 回退、读屏高亮和多行表单均符合预期 |
| T06 | macOS 应用 | 本地化命名、菜单栏应用、同 Bundle ID 多副本、安装/删除后更新、图标和应用启动通过；损坏 bundle 不阻塞扫描 |
| T07 | Windows 应用 | 用户和公共 .lnk、带参数或工作目录的 .lnk、至少一个 Store/MSIX 应用、同名不同目标、失效项、图标和启动通过 |
| T08 | 搜索与图标 | 英文、中文、拼音和首字母命中；排序稳定；安装变化后图标与条目更新；慢图标、坏 PNG 或旧缓存无碍首屏 |
| T09 | 翻译 | fake provider 覆盖成功、取消、过期响应、超时、429、配额、认证、错误响应；真机以自备 key 验证一轮；隐藏或新提交后旧结果不覆盖；无后台发送 |
| T10 | 剪贴板 | 验证外部复制、密集变更、纯文本去重、历史写回、防自写循环、清空并发、重启保留和过期。macOS 验证允许/拒绝流程，Windows 验证锁占用与延迟渲染 |
| T11 | IPC 和持久化 | 错误窗口、过期会话、非法 ID、重复执行、坏图标键与越界访问被拒绝；旧数据库/配置迁移、故障注入、过期设置 revision 和丢失凭据可恢复 |
| T12 | 安装与后台 | 安装、覆盖升级、开机自启动和关闭自启动、单实例、托盘退出、卸载和重装；Windows 测缺 WebView2 或预设运行环境，macOS 验签与新用户启动 |

性能指标为首版工程预算，使用 Release 包测量。每次记录 CPU、RAM、OS、WebView、屏幕比例、材料配置与样本规模。热键至少 50 次，搜索至少 100 次，报告 p50/p95。搜索测约 2,000 条合成应用，另外跑一次真实应用样本。可测试环境中使用端到端埋点或外部录制验证可见时间，避免用 Rust `show()` 返回值当首帧。

| 指标 | 目标与测法 |
| --- | --- |
| 热呼出 | p95 ≤ 100ms，热键回调到窗口首帧可见且输入可用。视觉显示与 DOM 可输入分别记时。被系统拒焦点的数据单独记录并核验降级 |
| 应用搜索 | p95 ≤ 30ms，从已提交 IPC 查询到对应 DOM 更新，不含前端输入合并。单独记录输入到结果上屏总耗时，图标完成不在搜索链路内 |
| 后台空闲 | 5 分钟采样记录应用进程及其可归属 WebView 进程的 CPU 和内存。CPU 平均 ≤ 单逻辑核 1% 为目标，分别测试历史采集关闭及开启且剪贴板静止 |
| 常驻内存 | 尽量控制到 100 MiB 量级。记录宿主与 WebView 进程树的量测口径和数值，以 Stage 0 基线定位变化；发布前确认反复呼出和使用插件后无持续增长 |
| 失败恢复 | 快捷键冲突、数据库短时忙、权限拒绝、网络超时、图标失败和焦点拒绝后仍能通过托盘或热键继续使用可用功能 |

## 13. 本地开发、构建与发布

- macOS 安装 Xcode/Command Line Tools 与 Rust 目标，部署目标设为 macOS 26。Apple Silicon 构建 `aarch64-apple-darwin`，Intel 构建 `x86_64-apple-darwin`。如做 universal，先验证双架构依赖、宿主签名和两端运行。
- Windows 安装 MSVC C++ Build Tools、Windows SDK 和 WebView2 Runtime，用 `x86_64-pc-windows-msvc` 构建。在原生 Windows runner 产 NSIS 安装包，默认当前用户范围。WebView2 默认用 Evergreen bootstrapper，安装流程明确网络依赖；需要离线包时选带离线运行时安装的配置并单独验证。
- 锁定 Node LTS、pnpm 和 Rust 工具链，仓库提交 lockfile。前端构建命令、Tauri devUrl 和 dist 路径由项目统一配置。自启动初始关闭，用户开启后由官方 autostart 插件或验证过的平台后端注册。macOS 验证登录启动及应用放置在稳定安装路径，Windows 验证当前用户启动入口，传 `--background` 并检查无界面抢焦点。
- 生产 CI 在两端运行 fmt、lint、类型检查、单测和目标平台 build。按工具链、目标架构与 lockfile 设置缓存键。PR 无签名密钥，tag 发布使用受保护的密钥与 CI 环境。两端分别产物、校验和与手动冒烟记录归档。

建议在仓库创建后使用下列命令，其中前端 scripts 由 Stage 0 明确定义：

```sh
pnpm install --frozen-lockfile
pnpm lint
pnpm typecheck
pnpm test
cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
cargo clippy --manifest-path src-tauri/Cargo.toml --locked --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml --locked
pnpm tauri dev
pnpm tauri build --target aarch64-apple-darwin --bundles dmg
pnpm tauri build --target x86_64-apple-darwin --bundles dmg
pnpm tauri build --target x86_64-pc-windows-msvc --bundles nsis
```

macOS 外部分发采用 Developer ID 签名、Hardened Runtime、公证并 staple，验证 Gatekeeper。Windows 对外制品使用经过验证的 Authenticode 签名和时间戳，签名后仍应测试 SmartScreen 的真实体验。缺分发凭据时可交付明确标记的开发验证包，正式外部制品和对应验收保持待完成。稳定 bundle identifier、版本号、升级数据策略，自更新留待后续。卸载验证取消后台入口，个人数据是否保留及如何手动清空由文档说明。参考 [Tauri 开发环境](https://v2.tauri.app/start/prerequisites/)、[macOS 签名](https://v2.tauri.app/distribute/sign/macos/)、[Windows Installer](https://v2.tauri.app/distribute/windows-installer/)。

## 14. Codex 实施顺序与交付门槛

| 阶段 | 提交内容 | 进入下一阶段前 |
| --- | --- | --- |
| 0 双端原型 | 初始化项目、锁定依赖、接通预创建 WebView、托盘、热键、焦点状态机与最小定位。每个平台独立小样验证原生效果、输入法和焦点 | T01–T05 的核心路径有双端真机记录。明确最低系统回退、全屏边界、透明配置和 p95 基线。普通前台场景热键焦点失败应先解决 |
| 1 启动器 MVP | 应用注册表、缓存快照、两端发现/启动、图标、排序、键盘与设置入口 | T06–T08 通过。离线可搜索和启动应用，Store 应用与多个 Mac 副本有实测 |
| 2 内置插件骨架 | 静态注册表、两视图路由、生命周期、能力和错误契约、主窗口/设置权限 | fake 插件服务可验证禁用后命令撤下、旧任务停止、Esc 返回和窗口权限 |
| 3 翻译 | Provider、凭据、表单、显式剪贴板读取、取消、复制 | T09 通过。无凭据时设置入口可用。可用付费/免费账号凭据只由测试者本地提供 |
| 4 剪贴板历史 | 双端监听、隐私控制、去重/过期/分页、托盘暂停、写回、存储迁移 | T10–T11 通过。默认不采集、权限拒绝有恢复路径、暂停和清空无晚到任务回写 |
| 5 制品 | 自启动、签名/安装、版本升级、双端测试记录与使用说明 | T01–T12 回归，按架构标注实际验证状态，复核首版范围，留存性能、安装和签名证据 |

### 最终验收清单

- [ ] macOS 与 Windows 安装包可在兼容基线或明确标记的测试机安装，升级后设置、应用使用记录和已开启的剪贴板历史可读。
- [ ] 初次启动、单实例、托盘、退出、快捷键改键及开机自启动行为有验证记录。
- [ ] 任一普通前台应用中可快捷呼出、打字、选中和启动应用；再次热键、Esc、失焦遵循窗口状态机；输入法与多屏不会触发非预期操作。
- [ ] 窗口原生毛玻璃的支持环境和不透明回退均达到可用要求，兼容矩阵记录全屏、Space、UAC 和前台限制。
- [ ] 中英文、拼音与首字母可搜索已索引的应用及内置命令。Windows 和 macOS 采用各自的标准应用启动方式。动态图标加载无明显卡顿。
- [ ] 翻译仅发送明确提交的文本；剪贴板历史只有用户启用后开始采集，支持暂停、删除、清空和写回。
- [ ] 发布包没有文件索引器、通用执行 IPC 或动态第三方插件加载能力，两个 WebView 的权限有反向测试。
- [ ] 交付版本含可复现构建说明、版本匹配的安装包、测试结果和已知平台差异。无真机结果的版本或架构明确标记。

实现时以每个阶段的入口、状态转换、错误路径和验收 ID 为提交边界。窗口原型未通过验收时，先记录最小复现、系统版本、原生调用返回值与回退结果，解决普通桌面下的核心问题后再扩建业务功能。此文中的窗口尺寸、默认快捷键、保留策略、翻译 provider 和性能预算是首版实现默认值。
