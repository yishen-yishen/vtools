import { convertFileSrc } from '@tauri-apps/api/core'
import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState, type KeyboardEvent, type RefObject } from 'react'
import { subscribe, subscribeLauncher } from '../../services/events'
import { describeError, ipc, type AppStatus, type LauncherSnapshot, type SearchResult } from '../../services/ipc'
import { TranslationView } from '../../plugins/TranslationView'
import { ClipboardView } from '../../plugins/ClipboardView'
import { launcherAction } from './keyboard'

export function Launcher() {
  const [snapshot, setSnapshot] = useState<LauncherSnapshot>()
  const [error, setError] = useState('')
  useEffect(() => subscribeLauncher(setSnapshot, (failure) => setError(describeError(failure))), [])

  if (snapshot?.state === 'visible' && snapshot.sessionId) {
    return <ActiveLauncher key={snapshot.sessionId} id={snapshot.sessionId} glass={snapshot.glass} view={snapshot.view} />
  }
  return error ? <p className="startup-error" role="alert">{error}</p> : null
}

function ActiveLauncher({ id, glass, view }: { id: string; glass: boolean; view: LauncherSnapshot['view'] }) {
  const translationSequence = useRef(0)
  const clipboardSequence = useRef(0)
  return (
    <>
      <Session id={id} glass={glass} activeView={view === 'search'} />
      {view !== 'search' && <PluginFrame id={id} glass={glass} view={view} sequence={view === 'translation' ? translationSequence : clipboardSequence} />}
    </>
  )
}

function useLauncherEscape(enabled: boolean, dismiss: () => void) {
  const onDismiss = useEffectEvent(dismiss)
  useEffect(() => {
    if (!enabled) return
    let composingTarget: EventTarget | null = null
    const startComposition = (event: CompositionEvent) => { composingTarget = event.target }
    const endComposition = () => { composingTarget = null }
    const keydown = (event: globalThis.KeyboardEvent) => {
      if (event.defaultPrevented || event.repeat || launcherAction(event, composingTarget === event.target) !== 'hide') return
      event.preventDefault()
      onDismiss()
    }
    window.addEventListener('compositionstart', startComposition, true)
    window.addEventListener('compositionend', endComposition, true)
    window.addEventListener('keydown', keydown)
    return () => {
      window.removeEventListener('compositionstart', startComposition, true)
      window.removeEventListener('compositionend', endComposition, true)
      window.removeEventListener('keydown', keydown)
    }
  }, [enabled])
}

function useResize(id: string, panel: { current: HTMLElement | null }, onError: (message: string) => void) {
  useEffect(() => {
    const element = panel.current
    if (!element) return
    let height = 0
    let disposed = false
    const observer = new ResizeObserver(() => {
      const next = Math.ceil(element.getBoundingClientRect().height)
      if (height === next || next <= 0) return
      height = next
      void ipc.resize(id, { kind: 'plugin', height }).catch((failure) => { if (!disposed) onError(describeError(failure)) })
    })
    observer.observe(element)
    return () => { disposed = true; observer.disconnect() }
  }, [id, panel, onError])
}

function PluginFrame({ id, glass, view, sequence }: { id: string; glass: boolean; view: Exclude<LauncherSnapshot['view'], 'search'>; sequence: RefObject<number> }) {
  const panel = useRef<HTMLElement>(null)
  const [error, setError] = useState('')
  useResize(id, panel, setError)
  function back() {
    void ipc.back(id).catch((failure) => setError(describeError(failure)))
  }
  useLauncherEscape(true, back)
  return (
    <main ref={panel} className={glass ? 'launcher glass' : 'launcher'} onKeyDown={(event) => {
      const action = launcherAction(event.nativeEvent, false)
      if (action === 'settings') { event.preventDefault(); void ipc.openSettings(id).catch((failure) => setError(describeError(failure))) }
    }}>
      <header className="plugin-header">
        <button type="button" className="plugin-button" onClick={back} aria-label="返回搜索">←</button>
        <h1>{{ translation: '翻译', clipboardFavorites: '剪贴板收藏', clipboard: '剪贴板历史' }[view]}</h1>
      </header>
      {view === 'translation' ? <TranslationView sessionId={id} sequence={sequence} />
        : <ClipboardView key={view} sessionId={id} sequence={sequence} list={view === 'clipboardFavorites' ? 'favorites' : 'history'} />}
      {error && <p className="message error" role="alert">{error}</p>}
    </main>
  )
}

const resultCategories = { application: '程序', command: '命令', plugin: '插件' }

function ResultIcon({ result, sessionId }: { result: SearchResult; sessionId: string }) {
  const [protocolFailed, setProtocolFailed] = useState(false)
  const [localUrl, setLocalUrl] = useState<string>()
  const key = result.iconKey

  useEffect(() => {
    if (!key || !protocolFailed) return
    let active = true
    let url: string | undefined
    void ipc.appIcon(sessionId, key).then((bytes) => {
      if (active) {
        url = URL.createObjectURL(new Blob([Array.isArray(bytes) ? Uint8Array.from(bytes) : bytes], { type: 'image/png' }))
        setLocalUrl(url)
      }
    }).catch(() => undefined)
    return () => {
      active = false
      if (url) URL.revokeObjectURL(url)
    }
  }, [key, protocolFailed, sessionId])

  const src = localUrl ?? (key && !protocolFailed ? convertFileSrc(key, 'app-icon') : undefined)
  if (src) {
    return <img className="app-icon" alt="" draggable={false} src={src} loading="lazy"
      onError={() => localUrl ? setLocalUrl(undefined) : setProtocolFailed(true)} />
  }
  return <span className="action-icon" aria-hidden="true">
    {result.kind === 'application' ? '▦' : result.kind === 'plugin' ? '◆' : '⚙'}
  </span>
}

function Session({ id, glass, activeView }: { id: string; glass: boolean; activeView: boolean }) {
  const input = useRef<HTMLInputElement>(null)
  const panel = useRef<HTMLElement>(null)
  const composing = useRef(false)
  const acting = useRef(false)
  const searchId = useRef(0)
  const actionId = useRef(0)
  const resizeQueue = useRef(Promise.resolve())
  const [query, setQuery] = useState('')
  const [selected, setSelected] = useState('')
  const [results, setResults] = useState<SearchResult[]>([])
  const [resolvedQuery, setResolvedQuery] = useState<string>()
  const [revision, setRevision] = useState(0)
  const [error, setError] = useState('')
  const hasQuery = query.trim().length > 0
  const ready = hasQuery && resolvedQuery === query
  const active = results.find((result) => result.id === selected) ?? results[0]

  useEffect(() => {
    if (!activeView) return
    let disposed = false
    resizeQueue.current = resizeQueue.current.then(async () => {
      if (!disposed) await ipc.resize(id, { kind: 'search', expanded: hasQuery })
    }).catch((failure) => {
      if (!disposed) setError(describeError(failure))
    })
    return () => { disposed = true }
  }, [activeView, hasQuery, id])

  useLayoutEffect(() => {
    if (activeView && active) {
      document.getElementById(`action-${active.id}`)?.scrollIntoView({ block: 'nearest' })
    }
  }, [activeView, active])

  useEffect(() => {
    if (!activeView) return
    input.current?.focus({ preventScroll: true })
    const frame = requestAnimationFrame(() => input.current?.focus({ preventScroll: true }))
    return () => cancelAnimationFrame(frame)
  }, [activeView])

  useEffect(() => subscribe<AppStatus>('apps://status', (status) =>
    setRevision((old) => Math.max(old, status.revision))), [])

  useEffect(() => {
    if (!activeView || !hasQuery) return
    let disposed = false
    const request = ++searchId.current
    const timer = window.setTimeout(() => {
      void ipc.search(id, request, query).then((response) => {
        if (disposed || searchId.current !== request || response.sessionId !== id || response.requestId !== request) return
        setResults(response.results)
        setSelected((previous) => response.results.some((result) => result.id === previous)
          ? previous : response.results[0]?.id ?? '')
        setResolvedQuery(query)
        setError('')
      }).catch((failure) => {
        if (!disposed && searchId.current === request) setError(describeError(failure))
      })
    }, 20)
    return () => { disposed = true; window.clearTimeout(timer) }
  }, [id, query, revision, activeView, hasQuery])

  useEffect(() => subscribe<number>('settings://changed', () =>
    setRevision((old) => old + 1)), [])

  useLauncherEscape(activeView, () => { void execute(() => ipc.hide(id)) })

  async function execute(operation: () => Promise<unknown>) {
    if (acting.current) return
    acting.current = true
    setError('')
    try {
      await operation()
    } catch (failure) {
      if (panel.current) setError(describeError(failure))
    } finally {
      acting.current = false
    }
  }

  function choose(result: SearchResult) {
    const action = result.actions.find((action) => action.primary)
    if (ready && action) {
      void execute(() => ipc.execute(id, ++actionId.current, result.id, action.id))
    }
  }

  function onKeyDown(event: KeyboardEvent<HTMLElement>) {
    const action = launcherAction(event.nativeEvent, composing.current)
    if (!action || action === 'hide') return
    if (action === 'execute' && event.target !== input.current) return
    event.preventDefault()
    if (action === 'settings') {
      void execute(() => ipc.openSettings(id))
    } else if (action === 'execute') {
      if (active) choose(active)
    } else if (ready && active) {
      const step = action === 'next' ? 1 : -1
      const next = results[(results.indexOf(active) + step + results.length) % results.length]
      setSelected(next.id)
    }
  }

  return (
    <main ref={panel} hidden={!activeView} className={glass ? 'launcher search-panel glass' : 'launcher search-panel'} onKeyDown={onKeyDown}>
      <div className="search-bar">
        <span className="search-glyph" aria-hidden="true" />
        <input
          ref={input}
          className="search-field"
          aria-label="搜索应用和命令"
          aria-controls={hasQuery ? 'launcher-actions' : undefined}
          role="combobox"
          aria-expanded={hasQuery}
          aria-activedescendant={active ? `action-${active.id}` : undefined}
          placeholder="搜索应用和命令"
          value={query}
          onChange={(event) => {
            const next = event.target.value
            searchId.current += 1
            setQuery(next)
            setSelected('')
            setResolvedQuery(undefined)
            setError('')
            if (!next.trim()) {
              setResults([])
            }
          }}
          onCompositionStart={() => { composing.current = true }}
          onCompositionEnd={() => { composing.current = false }}
          maxLength={140}
          spellCheck={false}
          autoComplete="off"
        />
        <button className="settings-button" type="button" aria-label="设置" onClick={() => void execute(() => ipc.openSettings(id))}>⚙</button>
      </div>
      {hasQuery && (
        <>
          <div className="result-scroll">
            <ul id="launcher-actions" className="action-list" role="listbox" aria-label="搜索结果" aria-busy={!ready && !error}>
              {results.map((result) => (
                <li
                  key={result.id}
                  id={`action-${result.id}`}
                  role="option"
                  aria-selected={active?.id === result.id}
                  aria-disabled={!ready}
                  className="action-row"
                  onMouseDown={(event) => event.preventDefault()}
                  onClick={() => choose(result)}
                >
                  <ResultIcon key={result.iconKey ?? result.id} result={result} sessionId={id} />
                  <span className="result-title">{result.title}</span>
                  {result.subtitle && <span className="result-subtitle">{result.subtitle}</span>}
                  <span className="result-side">
                    <span className="result-category">{resultCategories[result.kind]}</span>
                    <span className="result-enter" aria-hidden="true">{active?.id === result.id ? '↵' : ''}</span>
                  </span>
                </li>
              ))}
            </ul>
            {results.length === 0 && ready && <p className="empty" role="status">没有匹配的应用或命令</p>}
            {error && <p className="message error" role="alert">{error}</p>}
          </div>
          {results.length > 0 && (
            <footer className="launcher-footer">
              <span>↑ ↓ 选择</span>
              <span>Enter 打开</span>
              <span>Esc 关闭</span>
            </footer>
          )}
        </>
      )}
    </main>
  )
}
