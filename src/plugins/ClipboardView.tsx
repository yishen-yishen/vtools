import { convertFileSrc } from '@tauri-apps/api/core'
import { useEffect, useRef, useState, type RefObject } from 'react'
import { subscribe } from '../services/events'
import { describeError, ipc, type CaptureStatus, type ClipboardDetail, type ClipboardItem, type ClipboardList } from '../services/ipc'
import { launcherAction } from '../windows/launcher/keyboard'

const kindLabels = { text: '文本', image: '图片', files: '文件' }
const date = new Intl.DateTimeFormat('zh-CN', { month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit' })

export function ClipboardView({ sessionId, sequence: request, list }: {
  sessionId: string
  sequence: RefObject<number>
  list: ClipboardList
}) {
  const isFavorites = list === 'favorites'
  const searchLabel = isFavorites ? '搜索剪贴板收藏' : '搜索剪贴板历史'
  const input = useRef<HTMLInputElement>(null)
  const results = useRef<HTMLUListElement>(null)
  const pagination = useRef<{ cursor: string | null } | null>(null)
  const composition = useRef(false)
  const [query, setQuery] = useState('')
  const [items, setItems] = useState<ClipboardItem[]>([])
  const [status, setStatus] = useState<CaptureStatus>()
  const [selected, setSelected] = useState('')
  const [keyboardNavigation, setKeyboardNavigation] = useState(false)
  const [previewId, setPreviewId] = useState<string>()
  const [error, setError] = useState('')
  const [notice, setNotice] = useState('')
  const [revision, setRevision] = useState(0)
  const [busy, setBusy] = useState(false)
  const pending = useRef(false)
  const active = items.find((item) => item.id === selected) ?? items[0]
  const previewed = items.find((item) => item.id === previewId && item.kind === 'files')

  useEffect(() => {
    input.current?.focus()
    return subscribe<CaptureStatus>('clipboard://changed', (incoming) => {
      setStatus(incoming)
      setRevision((previous) => Math.max(isFavorites ? incoming.favoritesRevision : incoming.revision, previous))
    })
  }, [isFavorites])

  useEffect(() => {
    const current: { cursor: string | null } = { cursor: null }
    pagination.current = current
    const timer = window.setTimeout(() => {
      void ipc.clipboardPage(sessionId, query, list).then((page) => {
        if (pagination.current !== current) return
        setItems(page.items)
        setStatus(page.status)
        current.cursor = page.cursor
      }).catch((failure) => {
        if (pagination.current === current) setError(describeError(failure))
      })
    }, 30)
    return () => {
      if (pagination.current === current) pagination.current = null
      window.clearTimeout(timer)
    }
  }, [sessionId, query, list, revision])

  async function loadNextPage(container: HTMLUListElement) {
    const current = pagination.current
    const cursor = current?.cursor
    if (!current || !cursor || container.scrollHeight - container.scrollTop - container.clientHeight > 2) return
    current.cursor = null
    let replace = false
    try {
      const page = await ipc.clipboardPage(sessionId, query, list, cursor).catch((failure: unknown) => {
        if (pagination.current === current && typeof failure === 'object'
          && failure !== null && 'code' in failure && failure.code === 'STALE_REVISION') {
          replace = true
          return ipc.clipboardPage(sessionId, query, list)
        }
        throw failure
      })
      if (pagination.current !== current) return
      setItems((existing) => {
        if (replace) return page.items
        const ids = new Set(existing.map((item) => item.id))
        return [...existing, ...page.items.filter((item) => !ids.has(item.id))]
      })
      setStatus(page.status)
      current.cursor = page.cursor
      setError('')
    } catch (failure) {
      if (pagination.current !== current) return
      current.cursor = cursor
      setError(describeError(failure))
    }
  }

  async function operation(work: () => Promise<void>) {
    if (pending.current) return
    pending.current = true
    setBusy(true)
    setError('')
    setNotice('')
    try { await work() }
    catch (failure) { setError(describeError(failure)) }
    finally { pending.current = false; setBusy(false) }
  }

  function restore(item: ClipboardItem, paste: boolean) {
    void operation(async () => {
      const result = await ipc.restoreClipboard(sessionId, ++request.current, item.id, paste, list)
      if (paste && result === 'permissionRequired') {
        setNotice('已写入剪贴板。macOS 暂未向当前 VTools 进程开放自动粘贴。若系统设置已授权，请退出并重新启动 VTools 后再试。')
      } else if (paste && result === 'copied') {
        setNotice('已写入剪贴板，可以切回原应用手动粘贴。')
      }
    })
  }

  function selectItem(item: ClipboardItem) {
    setSelected(item.id)
    setPreviewId(item.kind === 'files' ? item.id : undefined)
  }

  return (
    <div className="plugin-content clipboard-view" onKeyDown={(event) => {
      const key = launcherAction(event.nativeEvent, composition.current)
      if (!active || event.target !== input.current) return
      if (key === 'execute') {
        event.preventDefault()
        restore(active, true)
      } else if (key === 'next' || key === 'previous') {
        event.preventDefault()
        setKeyboardNavigation(true)
        const dir = key === 'next' ? 1 : -1
        const next = items[items.indexOf(active) + dir] ?? active
        setSelected(next.id)
        if (previewed) setPreviewId(next.kind === 'files' ? next.id : undefined)
        document.getElementById(`clip-${next.id}`)?.scrollIntoView({ block: 'nearest' })
      }
    }}>
      <label className="sr-only" htmlFor="clipboard-filter">{searchLabel}</label>
      <input id="clipboard-filter" ref={input} type="search" placeholder={searchLabel}
        role="combobox" aria-expanded={items.length > 0} aria-controls="clipboard-items"
        aria-activedescendant={active ? `clip-${active.id}` : undefined}
        onBlur={() => { composition.current = false }}
        onCompositionStart={() => { composition.current = true }} onCompositionEnd={() => { composition.current = false }}
        value={query} maxLength={100} onChange={(event) => {
          pagination.current = null
          setQuery(event.target.value)
          setPreviewId(undefined)
          if (results.current) results.current.scrollTop = 0
        }} />
      {!isFavorites && status && status.phase !== 'recording' && status.phase !== 'starting' && <p className="help" role="status">
        {status.phase === 'permission' ? '请在系统隐私设置中允许访问剪贴板。'
          : '剪贴板采集暂不可用。'}
        {' '}<button className="text-button" type="button" onClick={() => void ipc.openSettings(sessionId)}>打开设置</button>
      </p>}
      <ul id="clipboard-items" ref={results} className="action-list clipboard-list" role="listbox"
        data-keyboard={keyboardNavigation}
        onPointerMove={(event) => {
          if (keyboardNavigation && (event.movementX || event.movementY)) setKeyboardNavigation(false)
        }}
        onPointerDown={() => setKeyboardNavigation(false)}
        aria-label={isFavorites ? '收藏条目' : '历史条目'} onScroll={(event) => void loadNextPage(event.currentTarget)}>
        {items.map((item) => (
          <li id={`clip-${item.id}`} className="action-row" key={item.id} role="option"
            aria-selected={item.id === active?.id}
            onClick={() => { selectItem(item); input.current?.focus({ preventScroll: true }) }}
            onDoubleClick={() => restore(item, true)}>
            <span className="result-subtitle">{kindLabels[item.kind]}</span>
            {item.kind === 'image'
              ? <ClipboardThumbnail sessionId={sessionId} id={item.id} list={list} />
              : <span className="result-title">{item.preview}</span>}
            <time className="result-time" dateTime={new Date(item.lastSeenAt).toISOString()}>{date.format(item.lastSeenAt)}</time>
          </li>
        ))}
      </ul>
      {items.length === 0 && <p className="help">{isFavorites ? '没有匹配的收藏条目' : '没有匹配的历史条目'}</p>}
      {previewed && (
        <ClipboardPreview key={previewed.id} sessionId={sessionId} id={previewed.id} list={list} onClose={() => setPreviewId(undefined)} />
      )}
      {active && <div className="plugin-actions">
        {!previewed && active.kind === 'files' && <button type="button" className="plugin-button" disabled={busy}
          onClick={() => selectItem(active)}>预览</button>}
        {!isFavorites && <button type="button" className="plugin-button" disabled={busy || active.favorite}
          onClick={() => void operation(async () => {
            await ipc.addClipboardFavorite(sessionId, ++request.current, active.id)
            setItems((existing) => existing.map((item) => item.id === active.id ? { ...item, favorite: true } : item))
            setNotice('已添加到收藏。')
          })}>{active.favorite ? '已收藏' : '添加到收藏'}</button>}
        <button type="button" className="plugin-button" disabled={busy} onClick={() => void operation(async () => {
          await ipc.deleteClipboard(sessionId, ++request.current, active.id, list)
          setItems((existing) => existing.filter((item) => item.id !== active.id))
          setPreviewId(undefined)
        })}>{isFavorites ? '移除收藏' : '删除'}</button>
        <button type="button" className="plugin-button" disabled={busy} onClick={() => restore(active, false)}>写入剪贴板</button>
        <button type="button" className="plugin-button primary" disabled={busy} onClick={() => restore(active, true)}>粘贴</button>
      </div>}
      {notice && <p className="help" role="status">{notice}</p>}
      {error && <p className="message error" role="alert">{error}</p>}
    </div>
  )
}

function previewUrl(list: ClipboardList, sessionId: string, id: string, source: string | number) {
  const prefix = list === 'favorites' ? 'favorites-' : ''
  return convertFileSrc(`${prefix}${sessionId}-${id}-${source}`, 'clipboard-preview')
}

function ClipboardThumbnail({ sessionId, id, list }: { sessionId: string; id: string; list: ClipboardList }) {
  const [failed, setFailed] = useState(false)
  return failed
    ? <span className="result-title">图片预览不可用</span>
    : <span className="clipboard-thumbnail">
      <img alt="剪贴板历史图片" src={previewUrl(list, sessionId, id, 'image')}
        loading="lazy" decoding="async" onError={() => setFailed(true)} />
    </span>
}

function ClipboardPreview({ sessionId, id, list, onClose }: { sessionId: string; id: string; list: ClipboardList; onClose: () => void }) {
  const [detail, setDetail] = useState<ClipboardDetail>()
  const [error, setError] = useState('')
  useEffect(() => {
    let live = true
    void ipc.clipboardDetail(sessionId, id, list).then((data) => {
      if (live) setDetail(data)
    }).catch((failure) => {
      if (live) setError(describeError(failure))
    })
    return () => { live = false }
  }, [sessionId, id, list])

  return (
    <section className="clipboard-detail" aria-label="剪贴板预览">
      <div className="clipboard-preview-header">
        <strong>预览</strong>
        <button type="button" className="text-button" onClick={onClose}>关闭预览</button>
      </div>
      {error ? <p className="message error" role="alert">{error}</p>
        : !detail ? <p className="help" role="status">正在加载…</p>
        : detail.kind === 'files' ? <FilePreview files={detail.value} sessionId={sessionId} id={id} list={list} /> : null}
    </section>
  )
}

function FilePreview({ files, sessionId, id, list }: { list: ClipboardList; files: Extract<ClipboardDetail, { kind: 'files' }>['value']; sessionId: string; id: string }) {
  const [selected, setSelected] = useState(() => Math.max(0, files.findIndex((file) => file.kind)))
  const [failed, setFailed] = useState(false)
  const file = files[selected]
  if (!file) return null
  const src = previewUrl(list, sessionId, id, selected)
  return (
    <>
      {files.length > 1 ? <select aria-label="选择要预览的文件" value={selected} onChange={(event) => {
        setFailed(false)
        setSelected(Number(event.target.value))
      }}>
        {files.map((entry, index) => <option value={index} key={index}>{entry.name}</option>)}
      </select> : <p className="clipboard-file-name" title={file.name}>{file.name}</p>}
      {failed ? <p className="help" role="status">无法预览此文件。文件可能已移动，或系统不支持此格式。</p>
        : file.kind === 'image' ? <img key={src} src={src} alt={file.name} onError={() => setFailed(true)} />
        : file.kind === 'audio' ? <audio key={src} src={src} aria-label={file.name} controls preload="metadata" onError={() => setFailed(true)} />
        : file.kind === 'video' ? <video key={src} src={src} aria-label={file.name} controls preload="metadata" onError={() => setFailed(true)} />
        : <p className="help" role="status">此文件类型暂不支持预览。</p>}
    </>
  )
}
