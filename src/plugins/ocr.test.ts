import { expect, it } from 'vitest'
import { textForTarget } from './ocr'

it('retains same-language OCR for a later translation and distinguishes Chinese scripts', () => {
  const lines = [{ text: '你好', language: 'zh-Hans' }]
  expect(textForTarget(lines, 'ZH-HANS')).toBe('')
  expect(textForTarget(lines, 'EN-US')).toBe('你好')
  expect(textForTarget(lines, 'ZH-HANT')).toBe('你好')
})

it('reselects mixed-language lines for each target and keeps unknown languages', () => {
  const lines = [{ text: 'hello', language: 'en' }, { text: 'olá', language: 'pt-BR' }, { text: 'x', language: null }]
  expect(textForTarget(lines, 'EN-GB')).toBe('olá\nx')
  expect(textForTarget(lines, 'PT-PT')).toBe('hello\nx')
})
