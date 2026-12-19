import { Channel, invoke } from '@tauri-apps/api/core'

export interface LauncherSnapshot {
  sessionId: string | null
  state: 'hidden' | 'showing' | 'visible' | 'hiding'
  stateVersion: number
  view: 'search' | 'translation' | 'screenshotTranslation' | 'clipboard' | 'clipboardFavorites'
  theme: 'system'
  configRevision: number
  glass: boolean
}

type ErrorCode = 'INVALID_INPUT' | 'STALE_SESSION' | 'STALE_REVISION' | 'UNAUTHORIZED'
  | 'HOTKEY_CONFLICT' | 'HOTKEY_INPUT_MONITORING' | 'STORAGE_ERROR' | 'UNAVAILABLE' | 'INTERNAL' | 'NOT_FOUND'
  | 'TIMEOUT' | 'NETWORK' | 'AUTH_FAILED' | 'RATE_LIMITED' | 'QUOTA_EXCEEDED' | 'CANCELLED' | 'CLIPBOARD_BUSY' | 'PERMISSION_DENIED'
  | 'SCREEN_CAPTURE_PERMISSION' | 'SCREENSHOT_TEXT_TOO_LONG'

export interface Settings {
  revision: number
  shortcut: string
  registered: boolean
  modifierMonitorIssue: ErrorCode | null
  pluginShortcuts: PluginShortcut[]
  issue: ErrorCode | null
  plugins: PluginPreferences
  startAtLogin: boolean
  menuBarHidden: boolean | null
  dockHidden: boolean | null
  appDirs: string[]
  supportsAppDirs: boolean
}

export type GeneralSetting = 'startAtLogin' | 'menuBarHidden' | 'dockHidden'

export interface PluginShortcut {
  id: string
  title: string
  keywords: string[]
  enabled: boolean
  shortcut: string | null
  registered: boolean
}

export type Account = 'free' | 'pro'

export interface PluginPreferences {
  translationEnabled: boolean
  account: Account
  targetLanguage: string
}

export type ClipboardList = 'history' | 'favorites'

export interface CaptureStatus {
  revision: number
  favoritesRevision: number
  phase: 'starting' | 'recording' | 'permission' | 'unavailable' | 'storageError'
}

export interface ClipboardItem {
  id: string
  kind: 'text' | 'image' | 'files'
  preview: string
  lastSeenAt: number
  favorite: boolean
}

interface ClipboardPage {
  revision: number
  items: ClipboardItem[]
  cursor: string | null
  status: CaptureStatus
}

export type ClipboardDetail = { kind: 'text' | 'image'; value: string }
  | { kind: 'files'; value: { name: string; kind: 'image' | 'audio' | 'video' | null }[] }

export type OcrLine = { text: string; language: string | null }
type ScreenshotCapture = { status: 'cancelled' | 'noText' }
  | { status: 'recognized'; lines: OcrLine[] }

export interface Translation {
  sessionId: string
  requestId: number
  translatedText: string
  detectedSourceLang: string
}

export interface SearchResult {
  id: string
  providerId: 'apps' | 'commands'
  kind: 'application' | 'command' | 'plugin'
  title: string
  subtitle: string | null
  iconKey: string | null
  actions: { id: string; label: string; primary: boolean }[]
}

interface SearchResponse {
  sessionId: string
  requestId: number
  snapshotRevision: number
  results: SearchResult[]
}

export interface AppStatus {
  jobId: number
  revision: number
  phase: 'loading' | 'scanning' | 'ready' | 'partial' | 'storageError'
  count: number
}

const messages: Record<ErrorCode, string> = {
  INVALID_INPUT: '输入内容无效，请检查后重试。',
  STALE_SESSION: '这次启动器会话已结束。',
  STALE_REVISION: '设置已更新，请重试。',
  UNAUTHORIZED: '当前窗口无法执行此操作。',
  SCREEN_CAPTURE_PERMISSION: '请在 macOS「系统设置 → 隐私与安全性 → 屏幕与系统音频录制」中允许 VTools 录制屏幕，再重新框选。',
  SCREENSHOT_TEXT_TOO_LONG: '框选范围内的待翻译文本超过 8 KiB，请缩小范围后重试。',
  HOTKEY_CONFLICT: '无法注册此快捷键，请更换组合键。',
  HOTKEY_INPUT_MONITORING: '当前 VTools 进程未获得「输入监控」权限。如果系统设置已显示开启，请退出 VTools，在「隐私与安全性 → 输入监控」中移除旧条目，再添加当前安装的 VTools.app 并重新打开。',
  STORAGE_ERROR: '无法读取或保存设置。',
  UNAVAILABLE: '操作暂时不可用，请重试。',
  INTERNAL: '操作失败，请重试。',
  NOT_FOUND: '该项目已不可用。',
  TIMEOUT: '操作超时，系统可能已接收请求。',
  NETWORK: '无法连接翻译服务。',
  AUTH_FAILED: '翻译服务拒绝了当前凭据。',
  RATE_LIMITED: '翻译请求过于频繁。',
  QUOTA_EXCEEDED: '翻译额度已用完。',
  CANCELLED: '操作已取消。',
  CLIPBOARD_BUSY: '剪贴板正在被其他应用使用。',
  PERMISSION_DENIED: '系统限制了剪贴板访问，请检查系统隐私设置。',

}

export function describeError(error: unknown, invalidInput = messages.INVALID_INPUT): string {
  if (typeof error === 'object' && error !== null && 'code' in error
      && typeof error.code === 'string' && Object.hasOwn(messages, error.code)) {
    return error.code === 'INVALID_INPUT' ? invalidInput : messages[error.code as ErrorCode]
  }
  return messages.INTERNAL
}

export const ipc = {
  ready: () => invoke<LauncherSnapshot>('launcher_ready'),
  back: (sessionId: string) => invoke<void>('launcher_back', { sessionId }),
  hide: (sessionId: string) => invoke<void>('launcher_hide', { sessionId }),
  resize: (sessionId: string, size: { kind: 'search'; expanded: boolean } | { kind: 'plugin'; height: number }) =>
    invoke<void>('launcher_resize', { sessionId, size }),
  openSettings: (sessionId: string) => invoke<void>('launcher_open_settings', { sessionId }),
  appIcon: (sessionId: string, key: string) => invoke<ArrayBuffer | number[]>('app_icon', { sessionId, key }),
  search: (sessionId: string, requestId: number, text: string) =>
    invoke<SearchResponse>('search_query', { sessionId, requestId, text }),
  execute: (sessionId: string, requestId: number, resultId: string, actionId: string) =>
    invoke<'executed' | 'viewOpened'>('result_execute', { sessionId, requestId, resultId, actionId }),
  appStatus: () => invoke<AppStatus>('apps_status'),
  refreshApps: () => invoke<{ jobId: number }>('apps_refresh'),
  addAppFolder: (expectedRevision: number) => invoke<Settings>('apps_add_folder', { expectedRevision }),
  removeAppFolder: (expectedRevision: number, index: number) => invoke<Settings>('apps_remove_folder', { expectedRevision, index }),
  openSettingsLink: (url: string) => invoke<void>('settings_open_link', { url }),
  settings: () => invoke<Settings>('settings_get'),
  updateShortcut: (expectedRevision: number, shortcut: string) =>
    invoke<Settings>('settings_update', { expectedRevision, patch: { shortcut } }),
  openSettingsClipboard: (list: ClipboardList) => invoke<void>('settings_open_clipboard', { list }),
  recordHotkey: (recording: boolean) => invoke<void>('shortcut_recording', { recording }),
  updatePluginShortcut: (expectedRevision: number, id: string, shortcut: string | null) =>
    invoke<Settings>('settings_update', { expectedRevision, patch: { pluginShortcut: { id, shortcut } } }),
  updateGeneralSetting: (expectedRevision: number, patch: Partial<Record<GeneralSetting, boolean>>) =>
    invoke<Settings>('settings_update', { expectedRevision, patch }),
  updatePreferences: (expectedRevision: number, plugins: PluginPreferences) =>
    invoke<Settings>('settings_update', { expectedRevision, patch: { plugins } }),
  translationConfigured: (sessionId?: string, account?: Account) =>
    invoke<{ configured: boolean; targetLanguage: string }>('translation_configured', { sessionId, account }),
  setCredential: (account: Account, secret: string) =>
    invoke<{ configured: boolean }>('translation_set_credential', { account, secret }),
  clearCredential: (account: Account) =>
    invoke<{ configured: boolean }>('translation_clear_credential', { account }),
  captureTranslation: (sessionId: string, onRecognizing: () => void) =>
    invoke<ScreenshotCapture>('translation_capture', { sessionId, onRecognizing: new Channel<null>(onRecognizing) }),
  translationClipboard: (sessionId: string) => invoke<string>('translation_read_clipboard', { sessionId }),
  translationSelection: (sessionId: string) => invoke<string | null>('translation_read_selection', { sessionId }),
  translate: (sessionId: string, requestId: number, text: string, sourceLang: string | undefined, targetLang: string) =>
    invoke<Translation>('translation_submit', { request: { sessionId, requestId, text, sourceLang, targetLang } }),
  cancelTranslation: (sessionId: string, requestId: number) =>
    invoke<void>('translation_cancel', { sessionId, requestId }),
  copyTranslation: (sessionId: string, requestId: number) =>
    invoke<void>('translation_copy', { sessionId, requestId }),
  clipboardPage: (sessionId: string, text: string, list: ClipboardList, cursor?: string) =>
    invoke<ClipboardPage>('clipboard_query', { sessionId, text, list, cursor }),
  clipboardDetail: (sessionId: string, id: string, list: ClipboardList) =>
    invoke<ClipboardDetail>('clipboard_get', { sessionId, id, list }),
  restoreClipboard: (sessionId: string, requestId: number, id: string, paste: boolean, list: ClipboardList) =>
    invoke<'pasted' | 'copied' | 'permissionRequired'>('clipboard_restore', { sessionId, requestId, id, paste, list }),
  deleteClipboard: (sessionId: string, requestId: number, id: string, list: ClipboardList) =>
    invoke<void>('clipboard_delete', { sessionId, requestId, id, list }),
  addClipboardFavorite: (sessionId: string, requestId: number, id: string) =>
    invoke<void>('clipboard_add_favorite', { sessionId, requestId, id }),
  clearClipboard: () => invoke<number>('clipboard_clear'),
  clipboardPermissions: () => invoke<CaptureStatus>('clipboard_check_permission'),
}
