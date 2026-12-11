import { useEffect, useRef, useState, type FormEvent, type RefObject } from 'react'
import { describeError, ipc, type Translation } from '../services/ipc'
import { languageLabel, sourceLanguages, targetForSource, targetLanguages } from './languages'

export function TranslationView({ sessionId, sequence: epoch }: { sessionId: string; sequence: RefObject<number> }) {
  const [configured, setConfigured] = useState<boolean>()
  const [source, setSource] = useState('')
  const [target, setTarget] = useState('ZH-HANS')
  const [text, setText] = useState('')
  const [output, setOutput] = useState<Translation>()
  const [error, setError] = useState('')
  const [working, setWorking] = useState(false)
  const [copied, setCopied] = useState(false)
  const input = useRef<HTMLTextAreaElement>(null)

  useEffect(() => {
    let live = true
    const initial = epoch.current
    input.current?.focus()
    void ipc.translationSelection(sessionId).then((selection) => {
      if (live && epoch.current === initial && selection) setText(selection)
    }).catch(() => undefined)
    void ipc.translationConfigured(sessionId).then((config) => {
      if (live) { setConfigured(config.configured); setTarget(config.targetLanguage) }
    }).catch((failure) => { if (live) setError(describeError(failure)) })
    return () => { live = false; epoch.current += 1 }
  }, [sessionId, epoch])

  function invalidate() {
    const request = epoch.current
    epoch.current += 1
    setWorking(false)
    setOutput(undefined)
    setCopied(false)
    setError('')
    if (request > 0) void ipc.cancelTranslation(sessionId, request).catch(() => undefined)
  }

  async function submit(event?: FormEvent<HTMLFormElement>) {
    event?.preventDefault()
    if (working || !configured || !text.trim()) return
    if (new TextEncoder().encode(text).length > 8192) {
      setError('文本超过 8 KiB，请缩短后再提交。')
      return
    }
    const request = ++epoch.current
    setWorking(true)
    setError('')
    setOutput(undefined)
    setCopied(false)
    try {
      const response = await ipc.translate(sessionId, request, text, source || undefined, target)
      if (epoch.current === request) setOutput(response)
    } catch (failure) {
      if (epoch.current === request) setError(describeError(failure))
    } finally {
      if (epoch.current === request) setWorking(false)
    }
  }

  async function readClipboard() {
    const request = ++epoch.current
    setWorking(false)
    setOutput(undefined)
    setCopied(false)
    setError('')
    void ipc.cancelTranslation(sessionId, request - 1).catch(() => undefined)
    try {
      const content = await ipc.translationClipboard(sessionId)
      if (epoch.current === request) { setText(content); input.current?.focus() }
    } catch (failure) {
      if (epoch.current === request) setError(describeError(failure))
    }
  }

  function swap() {
    if (!source) return
    const newSource = target.split('-')[0]
    invalidate()
    setTarget(targetForSource(source))
    setSource(newSource)
    if (output) setText(output.translatedText)
  }

  return (
    <form className="plugin-content" onSubmit={(event) => void submit(event)}>
      <div className="plugin-language-controls">
        <label>源语言<select value={source} onChange={(event) => { invalidate(); setSource(event.target.value) }}>
          <option value="">自动检测</option>
          {sourceLanguages.map(([code, label]) => <option key={code} value={code}>{label}</option>)}
        </select></label>
        <button type="button" className="plugin-button" onClick={swap} disabled={!source} aria-label="交换语言">⇄</button>
        <label>目标语言<select value={target} onChange={(event) => { invalidate(); setTarget(event.target.value) }}>
          {targetLanguages.map(([code, label]) => <option key={code} value={code}>{label}</option>)}
        </select></label>
      </div>
      <label className="sr-only" htmlFor="translation-text">待翻译文本</label>
      <textarea id="translation-text" ref={input} placeholder="输入待翻译文本" rows={4}
        value={text} onChange={(event) => { invalidate(); setText(event.target.value) }}
        onKeyDown={(event) => {
          if (event.key === 'Enter' && (event.metaKey || event.ctrlKey)
            && !event.nativeEvent.isComposing && event.nativeEvent.keyCode !== 229) {
            event.preventDefault(); void submit()
          }
        }} />
      <div className="plugin-actions">
        <button className="plugin-button" type="button" onClick={() => void readClipboard()}>读取剪贴板</button>
        {working
          ? <button className="plugin-button" type="button" onClick={invalidate}>取消</button>
          : <button className="plugin-button primary" type="submit" disabled={!configured || !text.trim()}>翻译</button>}
      </div>
      {configured === false && <p className="help">
        需要 DeepL API 密钥。<button type="button" className="text-button" onClick={() => void ipc.openSettings(sessionId)}>打开设置</button>
      </p>}
      {output && (
        <div className="translation-output" aria-live="polite">
          <div className="plugin-actions">
            <span className="help">源语言 {languageLabel(output.detectedSourceLang)}</span>
            <button className="plugin-button" type="button" onClick={() => {
              const request = output.requestId
              void ipc.copyTranslation(sessionId, request).then(() => {
                if (epoch.current === request) setCopied(true)
              }).catch((failure) => { if (epoch.current === request) setError(describeError(failure)) })
            }}>{copied ? '已复制' : '复制译文'}</button>
          </div>
          <p className="clipboard-text">{output.translatedText}</p>
        </div>
      )}
      {error && <p role="alert" className="message error">{error}</p>}
    </form>
  )
}
