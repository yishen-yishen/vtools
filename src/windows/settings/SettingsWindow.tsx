import { useCallback, useEffect, useRef, useState, type FormEvent, type KeyboardEvent } from 'react'
import { subscribe } from '../../services/events'
import { formatShortcut, recordShortcut } from './record-shortcut'
import { targetLanguages } from '../../plugins/languages'
import { describeError, ipc, type AppStatus, type CaptureStatus, type PluginPreferences, type Settings } from '../../services/ipc'

const pages = [
  { id: 'general', title: '通用' },
  { id: 'plugins', title: '插件' },
  { id: 'about', title: '关于' },
] as const

type Page = (typeof pages)[number]['id']

export function SettingsWindow() {
  const [settings, setSettings] = useState<Settings>()
  const [page, setPage] = useState<Page>('general')
  const [error, setError] = useState('')
  const content = useRef<HTMLElement>(null)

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
          <ShortcutSetting settings={settings} onSave={acceptSettings} onRefresh={refreshSettings} />
          <AppIndex settings={settings} onChange={acceptSettings} />
        </div>
        <div className="settings-group" hidden={page !== 'plugins'}>
          {settings && <PreferencesPanel active={page === 'plugins'} settings={settings}
            onSave={acceptSettings} onRefresh={refreshSettings} />}
        </div>
        {page === 'about' && (
          <section className="settings-card settings-about">
            <h2>VTools</h2>
            <dl><dt>作者</dt><dd>yishen@mdashen.com</dd></dl>
          </section>
        )}
      </section>
    </main>
  )
}

type SettingProps = {
  settings?: Settings
  onSave: (settings: Settings) => void
  onRefresh: () => Promise<void>
}

function GeneralToggle({ field, title, description, settings, onSave, onRefresh }: SettingProps & {
  field: 'startAtLogin' | 'menuBarHidden'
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
      const patch = field === 'startAtLogin' ? { startAtLogin: enabled } : { menuBarHidden: enabled }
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
  const [saving, setSaving] = useState(false)
  const [recording, setRecording] = useState(false)
  const [error, setError] = useState('')
  const mac = navigator.platform.startsWith('Mac')
  const shortcut = settings ? formatShortcut(settings.shortcut, mac) : '读取中…'

  async function save(value: string) {
    if (!settings || saving) return
    setSaving(true)
    setError('')
    try {
      onSave(await ipc.updateShortcut(settings.revision, value))
    } catch (failure) {
      await onRefresh().catch(() => undefined)
      setError(describeError(failure))
    } finally {
      setSaving(false)
    }
  }

  function capture(event: KeyboardEvent<HTMLButtonElement>) {
    if (!recording || event.nativeEvent.isComposing) return
    const plain = !event.metaKey && !event.ctrlKey && !event.altKey
    if (plain && event.key === 'Tab') {
      setRecording(false)
      return
    }
    event.preventDefault()
    if (plain && event.key === 'Escape') {
      setRecording(false)
      return
    }
    const value = recordShortcut(event.nativeEvent, mac ? 'Command' : 'Super')
    if (value) {
      setRecording(false)
      void save(value)
    }
  }

  return (
    <section className="settings-card" aria-labelledby="shortcut-title">
      <div className="settings-row">
        <div><h2 id="shortcut-title">快捷键</h2>
          <p className="settings-description">在任意应用中呼出或隐藏 VTools。</p></div>
        <button type="button" className="shortcut-recorder" aria-pressed={recording}
          aria-label={recording ? '正在录制全局快捷键' : `录制全局快捷键，当前为 ${settings?.shortcut ?? '未设置'}`}
          disabled={!settings || saving} onKeyDown={capture} onBlur={() => setRecording(false)}
          onClick={(event) => {
            event.currentTarget.focus()
            setError('')
            setRecording((current) => !current)
          }}>
          {recording ? '按下组合键…' : shortcut}
        </button>
      </div>
      {recording && <p className="help" role="status">按 Esc 取消录制。</p>}
      {settings && !recording && (
        <p className={settings.registered ? 'registration registered' : 'registration'} role="status">
          <span aria-hidden="true" />
          {saving ? '正在保存…' : settings.registered ? '快捷键已注册' : '当前快捷键未注册'}
        </p>
      )}
      {error && <p className="message error" role="alert">{error}</p>}
      {settings?.issue && !error && <p className="message error" role="alert">{describeError({ code: settings.issue })}</p>}
    </section>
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
  const [exclusions, setExclusions] = useState(settings.plugins.excludedApps.join('\n'))
  const [key, setKey] = useState('')
  const [configured, setConfigured] = useState<boolean>()
  const [working, setWorking] = useState(false)
  const [message, setMessage] = useState('')
  const [error, setError] = useState('')
  const [confirmClear, setConfirmClear] = useState(false)
  const [capture, setCapture] = useState<CaptureStatus>()

  useEffect(() => {
    setDraft((previous) => ({ ...previous, clipboardCapture: settings.plugins.clipboardCapture }))
  }, [settings.plugins.clipboardCapture])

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

  async function action(work: () => Promise<void>) {
    if (working) return
    setWorking(true)
    setMessage('')
    setError('')
    try { await work() }
    catch (failure) { setError(describeError(failure)) }
    finally { setWorking(false) }
  }

  function save(event: FormEvent<HTMLFormElement>) {
    event.preventDefault()
    void action(async () => {
      const excludedApps = [...new Set(exclusions.split('\n').map((item) => item.trim()).filter(Boolean))]
      const next = await ipc.updatePreferences(settings.revision, { ...draft, excludedApps }).catch(async (failure) => {
        await onRefresh().catch(() => undefined)
        throw failure
      })
      onSave(next)
      setDraft(next.plugins)
      setExclusions(next.plugins.excludedApps.join('\n'))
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
              setConfigured(undefined); setKey(''); change('account', event.target.value as 'free' | 'pro')
            }}><option value="free">Free</option><option value="pro">Pro</option></select></label>
            <label>默认目标语言<select value={draft.targetLanguage} onChange={(event) => change('targetLanguage', event.target.value)}>
              {targetLanguages.map(([code, label]) => <option key={code} value={code}>{label}</option>)}
            </select></label>
          </div>
          <label htmlFor="deepl-key">API 密钥</label>
          <div className="preference-row">
            <input id="deepl-key" type="password" placeholder={configured ? '已配置' : '输入 DeepL API 密钥'}
              autoComplete="off" maxLength={256} value={key} onChange={(event) => setKey(event.target.value)} />
            <button type="button" className="plugin-button" disabled={working || !key.trim()} onClick={() => void action(async () => {
              const result = await ipc.setCredential(draft.account, key)
              setConfigured(result.configured)
              setKey('')
              setMessage('密钥已保存。')
            })}>保存密钥</button>
            <button type="button" className="plugin-button" disabled={working || !configured} onClick={() => void action(async () => {
              await ipc.clearCredential(draft.account); setConfigured(false); setKey(''); setMessage('密钥已移除。')
            })}>移除密钥</button>
          </div>
          <p className="help">点击翻译后，待翻译文本会发送给 DeepL。</p>
        </fieldset>
        <fieldset>
          <legend>剪贴板历史</legend>
          <label className="check-row"><input type="checkbox" checked={draft.clipboardEnabled}
            onChange={(event) => change('clipboardEnabled', event.target.checked)} />启用历史命令</label>
          <label className="check-row"><input type="checkbox" checked={draft.clipboardCapture}
            disabled={!draft.clipboardEnabled}
            onChange={(event) => change('clipboardCapture', event.target.checked)} />在此设备记录剪贴板</label>
          <label>排除应用
            <textarea rows={2} value={exclusions} onChange={(event) => setExclusions(event.target.value)}
              placeholder="每行一个应用标识符" maxLength={6000} />
          </label>
          <p className="help">保存最近 200 条，最长 7 天。</p>
          <div className="preference-row">
            <button type="button" className="plugin-button" disabled={working || !settings.plugins.clipboardEnabled || !settings.plugins.clipboardCapture}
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
