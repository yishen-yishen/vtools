import { useEffect, useRef, useState, type RefObject } from 'react'
import { subscribe } from '../services/events'
import { describeError, ipc, type CaptureStatus, type ClipboardDetail, type ClipboardItem } from '../services/ipc'
import { launcherAction } from '../windows/launcher/keyboard'

const kindLabels = { text: '文本', image: '图片', files: '文件' }
const date = new Intl.DateTimeFormat('zh-CN', { month: 'numeric', day: 'numeric', hour: '2-digit', minute: '2-digit' })

export function ClipboardView({ sessionId, sequence: request }: { sessionId: string; sequence: RefObject<number> }) {
  const input = useRef<HTMLInputElement>(null)
  const composition = useRef(false)
  const [query, setQuery] = useState('')
  const [items, setItems] = useState<ClipboardItem[]>([])
  const [status, setStatus] = useState<CaptureStatus>()
  const [cursor, setCursor] = useState<string | null>(null)
  const [selected, setSelected] = useState('')
  const [detail, setDetail] = useState<ClipboardDetail>()
  const [error, setError] = useState('')
  const [revision, setRevision] = useState(0)
  const [busy, setBusy] = useState(false)
  const active = items.find((item) => item.id === selected) ?? items[0]

  useEffect(() => {
    input.current?.focus()
    return subscribe<CaptureStatus>('clipboard://changed', (incoming) => {
      setStatus(incoming)
      setRevision((previous) => Math.max(incoming.revision, previous))
    })
  }, [])

  useEffect(() => {
    let live = true
    const timer = window.setTimeout(() => {
      void ipc.clipboardPage(sessionId, query).then((page) => {
        if (!live) return
        setItems(page.items)
        setStatus(page.status)
        setCursor(page.cursor)
        setDetail(undefined)
        setError('')
      }).catch((failure) => { if (live) setError(describeError(failure)) })
    }, 30)
    return () => { live = false; window.clearTimeout(timer) }
  }, [sessionId, query, revision])

  async function operation(work: () => Promise<void>) {
    if (busy) return
    setBusy(true)
    setError('')
    try { await work() }
    catch (failure) { setError(describeError(failure)) }
    finally { setBusy(false) }
  }

  return (
    <div className="plugin-content clipboard-view" onKeyDown={(event) => {
      const key = launcherAction(event.nativeEvent, composition.current)
      if (!active || event.target !== input.current) return
      if (key === 'execute') {
        event.preventDefault()
        void operation(() => ipc.restoreClipboard(sessionId, ++request.current, active.id))
      } else if (key === 'next' || key === 'previous') {
        event.preventDefault()
        const dir = key === 'next' ? 1 : -1
        const next = items[(items.indexOf(active) + items.length + dir) % items.length]
        setSelected(next.id)
        setDetail(undefined)
        document.getElementById(`clip-${next.id}`)?.scrollIntoView({ block: 'nearest' })
      }
    }}>
      <label className="sr-only" htmlFor="clipboard-filter">搜索剪贴板历史</label>
      <input id="clipboard-filter" ref={input} type="search" placeholder="搜索剪贴板历史"
        role="combobox" aria-expanded={items.length > 0} aria-controls="clipboard-items"
        aria-activedescendant={active ? `clip-${active.id}` : undefined}
        onCompositionStart={() => { composition.current = true }} onCompositionEnd={() => { composition.current = false }}
        value={query} maxLength={100} onChange={(event) => setQuery(event.target.value)} />
      {status && status.phase !== 'recording' && <p className="help" role="status">
        {status.phase === 'off' ? '剪贴板采集已关闭。'
          : status.phase === 'permission' ? '请在系统隐私设置中允许访问剪贴板。'
          : '剪贴板采集暂不可用。'}
        {' '}<button className="text-button" type="button" onClick={() => void ipc.openSettings(sessionId)}>打开设置</button>
      </p>}
      <ul id="clipboard-items" className="action-list clipboard-list" role="listbox" aria-label="历史条目">
        {items.map((item) => (
          <li id={`clip-${item.id}`} className="action-row" key={item.id} role="option"
            aria-selected={item.id === active?.id}
            onClick={() => { setSelected(item.id); setDetail(undefined) }}
            onDoubleClick={() => void operation(() => ipc.restoreClipboard(sessionId, ++request.current, item.id))}>
            <span className="result-subtitle">{kindLabels[item.kind]}</span>
            <span className="result-title">{item.preview}</span>
            <time className="result-time" dateTime={new Date(item.lastSeenAt).toISOString()}>{date.format(item.lastSeenAt)}</time>
          </li>
        ))}
      </ul>
      {items.length === 0 && <p className="help">没有匹配的历史条目</p>}
      {cursor && <button type="button" className="plugin-button" onClick={() => void operation(async () => {
        try {
          const page = await ipc.clipboardPage(sessionId, query, cursor)
          setItems((existing) => [...existing, ...page.items])
          setCursor(page.cursor)
        } catch (failure) {
          if (typeof failure === 'object' && failure !== null && 'code' in failure && failure.code === 'STALE_REVISION') {
            const page = await ipc.clipboardPage(sessionId, query)
            setItems(page.items)
            setCursor(page.cursor)
          } else throw failure
        }
      })}>加载更多</button>}
      {active && <div className="plugin-actions">
        <button type="button" className="plugin-button" disabled={busy} onClick={() => void operation(async () =>
          setDetail(await ipc.clipboardDetail(sessionId, active.id)))}>查看</button>
        <button type="button" className="plugin-button" disabled={busy} onClick={() => void operation(async () => {
          await ipc.deleteClipboard(sessionId, ++request.current, active.id)
          setDetail(undefined)
        })}>删除</button>
        <button type="button" className="plugin-button primary" disabled={busy} onClick={() =>
          void operation(() => ipc.restoreClipboard(sessionId, ++request.current, active.id))}>写入剪贴板</button>
      </div>}
      {detail && <div className="clipboard-detail">
        {detail.kind === 'image' ? <img alt="剪贴板历史图片" src={`data:image/png;base64,${detail.value}`} />
          : <p className="clipboard-text">{Array.isArray(detail.value) ? detail.value.join('\n') : detail.value}</p>}
      </div>}
      {error && <p className="message error" role="alert">{error}</p>}
    </div>
  )
}
