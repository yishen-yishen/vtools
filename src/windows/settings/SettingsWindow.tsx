import { getCurrentWindow } from '@tauri-apps/api/window'
import { useCallback, useEffect, useRef, useState, type FormEvent, type KeyboardEvent, type MouseEvent, type ReactNode } from 'react'
import { subscribe } from '../../services/events'
import {
  clipboardShortcut, formatShortcut, isModifierDoubleTap, ModifierDoubleTapRecorder, recordShortcut,
} from './record-shortcut'
import { targetLanguages } from '../../plugins/languages'
import { describeError, ipc, type AppStatus, type GeneralSetting, type CaptureStatus, type PluginPreferences, type Settings } from '../../services/ipc'
import { useEscape } from '../useEscape'

const pages = [
  { id: 'general', title: '通用' },
  { id: 'plugins', title: '插件与命令' },
  { id: 'about', title: '关于' },
] as const

type Page = (typeof pages)[number]['id']

export function SettingsWindow() {
  const [settings, setSettings] = useState<Settings>()
  const [page, setPage] = useState<Page>('general')
  const [error, setError] = useState('')
  const content = useRef<HTMLElement>(null)

  useEscape(true, () => {
    if (cancelRecording) {
      cancelRecording()
      return
    }
    void getCurrentWindow().close().catch((failure) => setError(describeError(failure)))
  })

  const acceptSettings = useCallback((incoming: Settings) => {
    setSettings((current) => !current || incoming.revision >= current.revision ? incoming : current)
  }, [])

  const refreshSettings = useCallback(async () => {
    acceptSettings(await ipc.settings())
  }, [acceptSettings])

  useEffect(() => {
    let disposed = false
    void ipc.settings().then((incoming) => {
      if (!disposed) acceptSettings(incoming)
    }).catch((failure) => { if (!disposed) setError(describeError(failure)) })
    return () => { disposed = true }
  }, [acceptSettings])

  useEffect(() => subscribe<number>('settings://changed', () => {
    void refreshSettings().catch(() => undefined)
  }), [refreshSettings])

  useEffect(() => {
    const refresh = () => { void refreshSettings().catch(() => undefined) }
    window.addEventListener('focus', refresh)
    return () => window.removeEventListener('focus', refresh)
  }, [refreshSettings])

  function navigate(next: Page) {
    setPage(next)
    if (content.current) content.current.scrollTop = 0
  }

  return (
    <main className="settings">
      <nav className="settings-sidebar" aria-label="设置分类">
        {pages.map(({ id, title }) => (
          <button key={id} type="button" aria-current={page === id ? 'page' : undefined}
            onClick={() => navigate(id)}>{title}</button>
        ))}
      </nav>
      <section ref={content} className="settings-content" aria-labelledby="settings-page-title">
        <h1 id="settings-page-title">{pages.find(({ id }) => id === page)?.title}</h1>
        {error && page !== 'about' && <p className="message error" role="alert">{error}</p>}
        <div className="settings-group" hidden={page !== 'general'}>
          <GeneralToggle title="开机启动" description="登录后自动启动 VTools。"
            field="startAtLogin" settings={settings} onSave={acceptSettings} onRefresh={refreshSettings} />
          {typeof settings?.menuBarHidden === 'boolean' && (
            <GeneralToggle title="隐藏菜单栏图标" description="隐藏后仍可用快捷键或从 Finder 打开 VTools。"
              field="menuBarHidden" settings={settings} onSave={acceptSettings} onRefresh={refreshSettings} />
          )}
          {typeof settings?.dockHidden === 'boolean' && (
            <GeneralToggle title="隐藏 Dock 栏图标" description="隐藏后仍可用快捷键或从 Finder 打开 VTools。"
              field="dockHidden" settings={settings} onSave={acceptSettings} onRefresh={refreshSettings} />
          )}
          <ShortcutSetting settings={settings} onSave={acceptSettings} onRefresh={refreshSettings} />
          <AppIndex settings={settings} onChange={acceptSettings} />
        </div>
        <div className="settings-group" hidden={page !== 'plugins'}>
          {settings && <PluginShortcuts settings={settings} onSave={acceptSettings} onRefresh={refreshSettings} />}
          {settings && <PreferencesPanel active={page === 'plugins'} settings={settings}
            onSave={acceptSettings} onRefresh={refreshSettings} />}
        </div>
        {page === 'about' && <About />}
      </section>
    </main>
  )
}

function About() {
  const [error, setError] = useState('')
  const email = 'yishen@mdashen.com'
  const github = 'https://github.com/yishen-yishen/vtools'

  function openLink(event: MouseEvent<HTMLAnchorElement>) {
    event.preventDefault()
    const { href, protocol } = event.currentTarget
    setError('')
    void ipc.openSettingsLink(href).catch(() => setError(protocol === 'mailto:'
      ? '无法打开邮件客户端，请检查默认邮件应用。'
      : '无法打开仓库，请检查默认浏览器。'))
  }

  return (
    <section className="settings-card settings-about">
      <h2>VTools</h2>
      <dl>
        <dt>作者</dt>
        <dd><a className="text-button" href={`mailto:${email}`} onClick={openLink}>{email}</a></dd>
        <dt>GitHub</dt>
        <dd><a className="text-button" href={github} onClick={openLink}>{github}</a></dd>
      </dl>
      {error && <p className="message error" role="alert">{error}</p>}
    </section>
  )
}

type SettingProps = {
  settings?: Settings
  onSave: (settings: Settings) => void
  onRefresh: () => Promise<void>
}

function GeneralToggle({ field, title, description, settings, onSave, onRefresh }: SettingProps & {
  field: GeneralSetting
  title: string
  description: string
}) {
  const [saving, setSaving] = useState(false)
  const [error, setError] = useState('')

  async function change(enabled: boolean) {
    if (!settings || saving) return
    setSaving(true)
    setError('')
    try {
      const patch = { [field]: enabled }
      onSave(await ipc.updateGeneralSetting(settings.revision, patch))
    } catch (failure) {
      await onRefresh().catch(() => undefined)
      setError(describeError(failure))
    } finally {
      setSaving(false)
    }
  }

  return (
    <section className="settings-card" aria-labelledby={`${field}-title`}>
      <label className="settings-row">
        <span><span id={`${field}-title`} className="settings-label">{title}</span>
          <span className="settings-description">{description}</span></span>
        <input type="checkbox" checked={settings?.[field] ?? false} disabled={!settings || saving}
          aria-labelledby={`${field}-title`} onChange={(event) => void change(event.target.checked)} />
      </label>
      {error && <p className="message error" role="alert">{error}</p>}
    </section>
  )
}

function ShortcutSetting({ settings, onSave, onRefresh }: SettingProps) {
  return (
    <section className="settings-card" aria-labelledby="shortcut-title">
      <ShortcutRecorder title="全局快捷键" shortcut={settings?.shortcut} registered={settings?.registered}
        issue={settings?.issue} monitorIssue={settings?.modifierMonitorIssue} onRefresh={onRefresh}
        label={<div><h2 id="shortcut-title">快捷键</h2>
          <p className="settings-description">在任意应用中呼出或隐藏 VTools。</p></div>}
        save={settings && (async (value) => { if (value !== null) onSave(await ipc.updateShortcut(settings.revision, value)) })} />
    </section>
  )
}

function PluginShortcuts({ settings, onSave, onRefresh }: SettingProps & { settings: Settings }) {
  return (
    <section className="settings-card" aria-labelledby="plugin-shortcuts-title">
      {settings.pluginShortcuts.map((command) => (
        <div className="plugin-shortcut-row" key={command.id}>
          <ShortcutRecorder id={command.id} title={command.title} shortcut={command.shortcut}
            registered={command.registered} monitorIssue={settings.modifierMonitorIssue} onRefresh={onRefresh}
            label={<div><span className="settings-label">{command.title}</span>
              <p className="settings-description">搜索关键词：{command.keywords.join('、')}</p>
              {!command.enabled && <span className="settings-description">命令已停用</span>}</div>}
            save={async (value) => onSave(await ipc.updatePluginShortcut(settings.revision, command.id, value))} />
        </div>
      ))}
    </section>
  )
}

let recordingRequest = Promise.resolve()
let cancelRecording: (() => void) | undefined

function ShortcutRecorder({ id = null, title, label, shortcut, registered, issue, monitorIssue, save, onRefresh }: {
  id?: string | null
  title: string
  label: ReactNode
  shortcut?: string | null
  registered?: boolean
  issue?: Settings['issue']
  monitorIssue?: Settings['modifierMonitorIssue']
  save?: (value: string | null) => Promise<void>
  onRefresh: () => Promise<void>
}) {
  const [saving, setSaving] = useState(false)
  const [recording, setRecording] = useState(false)
  const recordingRef = useRef(false)
  const modifierTaps = useRef(new ModifierDoubleTapRecorder())
  const [error, setError] = useState('')
  const mac = navigator.platform.startsWith('Mac')

  const record = useCallback((enabled: boolean) => {
    if (recordingRef.current === enabled) return
    recordingRef.current = enabled
    cancelRecording = enabled ? () => record(false) : undefined
    modifierTaps.current.reset()
    setRecording(enabled)
    recordingRequest = recordingRequest.then(() => ipc.recordHotkey(enabled)).catch(() => undefined)
  }, [])

  useEffect(() => subscribe<string | null>('shortcut://occupied', (owner) => {
    if (!recordingRef.current) return
    record(false)
    if (owner !== id) setError('此快捷键已分配给其他命令。')
  }), [id, record])
  useEffect(() => {
    const cancel = () => record(false)
    window.addEventListener('blur', cancel)
    return () => {
      window.removeEventListener('blur', cancel)
      cancel()
    }
  }, [record])

  async function commit(value: string | null) {
    if (!save || saving) return
    setSaving(true)
    setError('')
    try {
      await save(value)
    } catch (failure) {
      await onRefresh().catch(() => undefined)
      setError(describeError(failure, '请按单个 F 功能键，或使用包含 Command、Ctrl 或 Alt 的组合键。'))
    } finally {
      setSaving(false)
    }
  }

  function capture(event: KeyboardEvent<HTMLButtonElement>) {
    if (!recordingRef.current || event.nativeEvent.isComposing) return
    const plain = !event.metaKey && !event.ctrlKey && !event.altKey
    if (plain && event.key === 'Tab') {
      record(false)
      return
    }
    if (mac) modifierTaps.current.keyDown(event.nativeEvent)
    const value = recordShortcut(event.nativeEvent, mac ? 'Command' : 'Super')
    if (value || event.code === 'Space' || event.code === 'Enter') event.preventDefault()
    if (value) {
      record(false)
      void commit(value)
    }
  }

  function captureRelease(event: KeyboardEvent<HTMLButtonElement>) {
    if (!mac || !recordingRef.current) return
    const value = modifierTaps.current.keyUp(event.nativeEvent)
    if (value) {
      event.preventDefault()
      record(false)
      void commit(value)
    }
  }

  return (
    <>
      <div className="settings-row">
        {label}
        <div className="shortcut-controls">
          <button type="button" className="shortcut-recorder" aria-pressed={recording}
            aria-label={recording ? `正在录制${title}` : `录制${title}，当前为 ${shortcut ? formatShortcut(shortcut, mac) : '未设置'}`}
            disabled={!save || saving} onKeyDown={capture} onKeyUp={captureRelease} onBlur={() => record(false)}
            onClick={(event) => {
              event.currentTarget.focus()
              setError('')
              record(!recordingRef.current)
            }}>
            {recording ? '录制' : shortcut ? formatShortcut(shortcut, mac) : id ? '快捷键' : '读取中…'}
          </button>
          {id && shortcut && !recording && <button type="button" className="shortcut-remove" aria-label={`移除${title}快捷键`}
            disabled={saving} onClick={() => { record(false); void commit(null) }}>×</button>}
        </div>
      </div>
      {!recording && (saving || (shortcut && (!id || !registered))) && (
        <p className={registered ? 'registration registered' : 'registration'} role="status">
          <span aria-hidden="true" />
          {saving ? '正在保存…' : registered ? '快捷键已注册'
            : mac && shortcut && isModifierDoubleTap(shortcut)
              ? monitorIssue === 'HOTKEY_INPUT_MONITORING'
                ? describeError({ code: monitorIssue })
                : '双击修饰键监听未启动，返回设置窗口时会重新尝试。'
              : '当前快捷键未注册'}
        </p>
      )}
      {error && <p className="message error" role="alert">{error}</p>}
      {issue && !error && <p className="message error" role="alert">{describeError({ code: issue })}</p>}
    </>
  )
}

function AppIndex({ settings, onChange }: { settings?: Settings; onChange: (settings: Settings) => void }) {
  const [status, setStatus] = useState<AppStatus>()
  const [error, setError] = useState('')
  const [requested, setRequested] = useState(false)
  const [choosing, setChoosing] = useState(false)
  useEffect(() => {
    let disposed = false
    const receive = (incoming: AppStatus) => {
      if (disposed) return
      setStatus((previous) => !previous || incoming.revision >= previous.revision ? incoming : previous)
      if (incoming.phase !== 'scanning') setRequested(false)
    }
    const cleanup = subscribe<AppStatus>('apps://status', receive)
    void ipc.appStatus().then(receive).catch((failure) => {
      if (!disposed) setError(describeError(failure))
    })
    return () => { disposed = true; cleanup() }
  }, [])

  async function refresh() {
    setError('')
    setRequested(true)
    try {
      await ipc.refreshApps()
    } catch (failure) {
      setError(describeError(failure))
      setRequested(false)
    }
  }

  async function folders(work: () => Promise<Settings>) {
    setError('')
    setChoosing(true)
    try { onChange(await work()) }
    catch (failure) { setError(describeError(failure)) }
    finally { setChoosing(false) }
  }

  const working = requested || status?.phase === 'scanning' || status?.phase === 'loading'
  const text = working ? '正在扫描应用…'
    : status?.phase === 'partial' ? `已索引 ${status.count} 个应用，部分来源需要重试`
    : status?.phase === 'storageError' ? `当前可搜索 ${status.count} 个应用，无法保存索引`
    : status ? `已索引 ${status.count} 个应用` : '正在读取索引…'
  return (
    <section className="settings-card" aria-labelledby="app-index-title">
      <div className="app-index"><div>
        <h2 id="app-index-title">应用索引</h2>
        <p role="status">{text}</p>
        {error && <p role="alert">{error}</p>}
      </div>
      <button type="button" disabled={working} onClick={() => void refresh()}>重新扫描</button>
      </div>
      {settings?.supportsAppDirs && (
        <div className="folder-settings">
          {settings.appDirs.map((path, index) => (
            <div className="folder-row" key={path}>
              <span title={path}>{path}</span>
              <button type="button" className="plugin-button" disabled={choosing}
                onClick={() => void folders(() => ipc.removeAppFolder(settings.revision, index))}>移除</button>
            </div>
          ))}
          <button type="button" className="plugin-button" disabled={choosing}
            onClick={() => void folders(() => ipc.addAppFolder(settings.revision))}>添加应用目录</button>
        </div>
      )}
    </section>
  )
}

function PreferencesPanel({ active, settings, onSave, onRefresh }: SettingProps & { active: boolean; settings: Settings }) {
  const [draft, setDraft] = useState(settings.plugins)
  const [key, setKey] = useState('')
  const keyInput = useRef<HTMLInputElement>(null)
  const [keyError, setKeyError] = useState('')
  const [configured, setConfigured] = useState<boolean>()
  const [working, setWorking] = useState(false)
  const [message, setMessage] = useState('')
  const [error, setError] = useState('')
  const [confirmClear, setConfirmClear] = useState(false)
  const [capture, setCapture] = useState<CaptureStatus>()

  useEffect(() => subscribe<CaptureStatus>('clipboard://changed', setCapture), [])

  useEffect(() => {
    if (!active) return
    let live = true
    void ipc.translationConfigured(undefined, draft.account).then((data) => {
      if (live) setConfigured(data.configured)
    }).catch((failure) => { if (live) setError(describeError(failure)) })
    return () => { live = false }
  }, [active, draft.account])

  function change<K extends keyof PluginPreferences>(name: K, value: PluginPreferences[K]) {
    setDraft((previous) => ({ ...previous, [name]: value }))
  }

  async function action(work: () => Promise<void>, onFailure?: (failure: unknown) => void) {
    if (working) return
    setWorking(true)
    setMessage('')
    setKeyError('')
    setError('')
    try { await work() }
    catch (failure) {
      if (onFailure) onFailure(failure)
      else setError(describeError(failure))
    }
    finally { setWorking(false) }
  }

  function handleKeyShortcut(event: KeyboardEvent<HTMLInputElement>) {
    const list = clipboardShortcut(event.nativeEvent, settings.pluginShortcuts, navigator.platform.startsWith('Mac'))
    if (!list) return
    event.preventDefault()
    if (!event.repeat) {
      void ipc.openSettingsClipboard(list).catch((failure) => setKeyError(describeError(failure)))
    }
  }

  function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    void action(async () => {
      const next = await ipc.updatePreferences(settings.revision, draft).catch(async (failure) => {
        await onRefresh().catch(() => undefined)
        throw failure
      })
      onSave(next)
      setDraft(next.plugins)
      setMessage('设置已保存。')
    })
  }

  return (
    <section className="plugin-preferences">
      <form onSubmit={save} className="preference-form">
        <fieldset>
          <legend>翻译</legend>
          <label className="check-row"><input type="checkbox" checked={draft.translationEnabled}
            onChange={(event) => change('translationEnabled', event.target.checked)} />启用翻译命令</label>
          <div className="preference-row">
            <label>DeepL 账号<select value={draft.account} onChange={(event) => {
              setConfigured(undefined); setKey(''); setKeyError(''); change('account', event.target.value as 'free' | 'pro')
            }}><option value="free">Free</option><option value="pro">Pro</option></select></label>
            <label>默认目标语言<select value={draft.targetLanguage} onChange={(event) => change('targetLanguage', event.target.value)}>
              {targetLanguages.map(([code, label]) => <option key={code} value={code}>{label}</option>)}
            </select></label>
          </div>
          <label htmlFor="deepl-key">API 密钥</label>
          <div className="preference-row">
            <input ref={keyInput} id="deepl-key" type="password" onKeyDown={handleKeyShortcut} placeholder={configured ? '已配置' : '输入 DeepL API 密钥'}
              autoComplete="off" maxLength={256} value={key} onChange={(event) => {
                setKey(event.target.value)
                setKeyError('')
              }} />
            <button type="button" className="plugin-button" disabled={working || !key.trim()} onClick={() => void action(async () => {
              const result = await ipc.setCredential(draft.account, key)
              keyInput.current?.blur()
              setConfigured(result.configured)
              setKey('')
              setMessage('密钥已保存。')
            }, (failure) => setKeyError(describeError(failure, 'DeepL API 密钥格式有误，请检查是否复制了完整密钥。')))}>保存密钥</button>
            <button type="button" className="plugin-button" disabled={working || !configured} onClick={() => void action(async () => {
              await ipc.clearCredential(draft.account)
              keyInput.current?.blur()
              setConfigured(false)
              setKey('')
              setMessage('密钥已移除。')
            })}>移除密钥</button>
          </div>
          {keyError && <p className="message error" role="alert">{keyError}</p>}
          <p className="help">点击翻译后，待翻译文本会发送给 DeepL。</p>
        </fieldset>
        <fieldset>
          <legend>剪贴板历史</legend>
          <p className="help">保存最近 200 条，最长 7 天。</p>
          <div className="preference-row">
            <button type="button" className="plugin-button" disabled={working}
              onClick={() => void action(async () => { setCapture(await ipc.clipboardPermissions()) })}>检查系统权限</button>
            <button type="button" className="plugin-button" disabled={working} onClick={() => setConfirmClear(true)}>清空历史</button>
          </div>
          {capture?.phase === 'permission' && <p className="help" role="status">请在系统隐私设置中允许 VTools 访问剪贴板，再检查权限。</p>}
          {confirmClear && <div className="clear-confirmation">
            <p>确认删除已保存的全部剪贴板历史？</p>
            <button type="button" className="plugin-button" onClick={() => setConfirmClear(false)}>取消</button>
            <button type="button" className="plugin-button" disabled={working} onClick={() => void action(async () => {
              await ipc.clearClipboard(); setConfirmClear(false); setMessage('剪贴板历史已清空。')
            })}>确认清空</button>
          </div>}
        </fieldset>
        <button type="submit" className="plugin-button primary" disabled={working}>保存设置</button>
        {error && <p className="message error" role="alert">{error}</p>}
        {message && <p className="message" role="status">{message}</p>}
      </form>
    </section>
  )
}
