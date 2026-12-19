import { useEffect, useEffectEvent, useRef, useState, type RefObject } from 'react'
import { describeError, ipc, type OcrLine, type Translation } from '../services/ipc'
import { textForTarget } from './ocr'
import { targetLanguages } from './languages'

export function ScreenshotTranslationView({ sessionId, sequence }: {
  sessionId: string
  sequence: RefObject<number>
}) {
  const [configured, setConfigured] = useState<boolean>()
  const [target, setTarget] = useState('ZH-HANS')
  const [stage, setStage] = useState<'loading' | 'capturing' | 'recognizing' | 'translating' | 'idle'>('loading')
  const [status, setStatus] = useState('')
  const [error, setError] = useState('')
  const [lines, setLines] = useState<OcrLine[]>([])
  const pending = textForTarget(lines, target)
  const [output, setOutput] = useState<Translation>()
  const [copied, setCopied] = useState(false)
  const capturing = useRef(false)

  async function translate(text: string, targetLanguage: string) {
    const request = ++sequence.current
    setStage('translating')
    setError('')
    setCopied(false)
    setOutput(undefined)
    try {
      const result = await ipc.translate(sessionId, request, text, undefined, targetLanguage)
      if (sequence.current === request) setOutput(result)
    } catch (failure) {
      if (sequence.current === request) setError(describeError(failure))
    } finally {
      if (sequence.current === request) setStage('idle')
    }
  }

  async function capture(targetLanguage: string, hasKey: boolean) {
    if (capturing.current) return
    capturing.current = true
    const request = ++sequence.current
    setStage('capturing')
    setStatus('')
    setError('')
    setLines([])
    setOutput(undefined)
    setCopied(false)
    try {
      const selection = await ipc.captureTranslation(sessionId, () => {
        if (sequence.current === request) setStage(current => current === 'capturing' ? 'recognizing' : current)
      })
      if (sequence.current !== request) return
      if (selection.status !== 'recognized') {
        if (selection.status === 'noText') setStatus('框选范围内未识别到文字。')
        return
      }
      setLines(selection.lines)
      const text = textForTarget(selection.lines, targetLanguage)
      if (hasKey && text) await translate(text, targetLanguage)
    } catch (failure) {
      if (sequence.current === request) setError(describeError(failure))
    } finally {
      capturing.current = false
      if (sequence.current === request) setStage('idle')
    }
  }

  const captureOnOpen = useEffectEvent(capture)
  useEffect(() => {
    let active = true
    void ipc.translationConfigured(sessionId).then((config) => {
      if (!active) return
      setConfigured(config.configured)
      setTarget(config.targetLanguage)
      void captureOnOpen(config.targetLanguage, config.configured)
    }).catch((failure) => {
      if (!active) return
      setError(describeError(failure))
      setStage('idle')
    })
    return () => { active = false; sequence.current += 1 }
  }, [sessionId, sequence])

  function copy(result: Translation) {
    void ipc.copyTranslation(sessionId, result.requestId).then(() => {
      if (sequence.current === result.requestId) setCopied(true)
    }).catch((failure) => {
      if (sequence.current === result.requestId) setError(describeError(failure))
    })
  }

  return (
    <div className="plugin-content">
      <div className="plugin-language-controls">
        <label>目标语言<select value={target} disabled={stage !== 'idle'} onChange={(event) => {
          setTarget(event.target.value)
          setOutput(undefined)
          setCopied(false)
          sequence.current += 1
          setStatus('')
          setError('')
        }}>
          {targetLanguages.map(([code, label]) => <option key={code} value={code}>{label}</option>)}
        </select></label>
      </div>
      <div className="plugin-actions">
        <button type="button" className={lines.length ? 'plugin-button' : 'plugin-button primary'} disabled={stage !== 'idle' || configured === undefined}
          onClick={() => void capture(target, configured === true)}>框选屏幕范围</button>
        {lines.length > 0 && <button type="button" className="plugin-button primary"
          disabled={stage !== 'idle' || !configured || !pending}
          onClick={() => void translate(pending, target)}>翻译</button>}
      </div>
      <p className="help">截图在本机识别，筛选后的文字会发送给 DeepL 翻译。</p>
      <p className="help" role="status">
        {stage === 'loading' ? '正在读取翻译设置…' : stage === 'capturing' ? '请拖动框选范围，按 Esc 取消。'
          : stage === 'recognizing' ? '正在识别截图中的文字…'
          : stage === 'translating' ? '正在翻译…' : lines.length && !pending
            ? '识别到的文字已是目标语言。可更换目标语言后点击“翻译”。' : status}
      </p>
      {configured === false && <p className="help">需要 DeepL API 密钥。
        <button type="button" className="text-button" onClick={() => void ipc.openSettings(sessionId)}>打开设置</button>
      </p>}
      {output && (
        <div className="translation-output">
          <div className="plugin-actions">
            <span>译文</span>
            <button type="button" className="plugin-button" onClick={() => copy(output)}>{copied ? '已复制' : '复制译文'}</button>
          </div>
          <p className="clipboard-text">{output.translatedText}</p>
        </div>
      )}
      {lines.length > 0 && <section className="translation-output">
        <span>识别原文</span>
        <p className="clipboard-text">{lines.map(line => line.text).join('\n')}</p>
      </section>}
      {error && <p className="message error" role="alert">{error}</p>}
    </div>
  )
}
