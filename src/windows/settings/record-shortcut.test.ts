import { expect, it } from 'vitest'
import { clipboardShortcut, formatShortcut, ModifierDoubleTapRecorder, recordShortcut } from './record-shortcut'

const press = (code: string, overrides: Partial<Parameters<typeof recordShortcut>[0]> = {},
  metaLabel?: Parameters<typeof recordShortcut>[1]) =>
  recordShortcut({
    code, key: 'Unidentified', ctrlKey: false, altKey: false, shiftKey: false,
    metaKey: false, repeat: false, isComposing: false, getModifierState: () => false, ...overrides,
  }, metaLabel)

it('records modifiers and the physical key using the native parser syntax', () => {
  expect(press('Space', { metaKey: true, shiftKey: true })).toBe('Super+Shift+Space')
  expect(press('Space', { metaKey: true, shiftKey: true }, 'Command')).toBe('Command+Shift+Space')
  expect(press('KeyK', { ctrlKey: true })).toBe('Ctrl+K')
  expect(press('Digit1', { key: '!', altKey: true, shiftKey: true })).toBe('Alt+Shift+1')
})

it('records standalone function keys without allowing other bare keys', () => {
  expect(press('F2', {}, 'Command')).toBe('F2')
  expect(press('F1')).toBe('F1')
  expect(press('F24')).toBe('F24')
  expect(press('F25')).toBeNull()
  expect(press('F2', { repeat: true })).toBeNull()
  expect(press('F2', { shiftKey: true })).toBeNull()
  expect(press('F2', { ctrlKey: true })).toBe('Ctrl+F2')
  expect(press('KeyK')).toBeNull()
  expect(press('Space')).toBeNull()
})

it('ignores modifier-only, repeating and IME input', () => {
  expect(press('ControlLeft', { ctrlKey: true })).toBeNull()
  expect(press('KeyK', { shiftKey: true })).toBeNull()
  expect(press('KeyK', { ctrlKey: true, repeat: true })).toBeNull()
  expect(press('KeyK', { ctrlKey: true, isComposing: true })).toBeNull()
  expect(press('KeyK', { ctrlKey: true, altKey: true, getModifierState: () => true })).toBeNull()
})


it('displays recorded macOS modifiers as one compact shortcut', () => {
  expect(formatShortcut('Alt+Space', true)).toBe('⌥ Space')
  expect(formatShortcut('Command+Shift+K', true)).toBe('⌘⇧ K')
  expect(formatShortcut('Ctrl+Shift+K', false)).toBe('Ctrl+Shift+K')
  expect(formatShortcut('DoubleTap:Command', true)).toBe('⌘ × 2')
})

const modifierEvent = (code: string, timeStamp: number, flags: Partial<KeyboardEvent> = {}) => ({
  code, timeStamp, ctrlKey: false, altKey: false, shiftKey: false, metaKey: false,
  repeat: false, isComposing: false, ...flags,
})

it('records two Command taps only after the second release', () => {
  const recorder = new ModifierDoubleTapRecorder()
  recorder.keyDown(modifierEvent('MetaLeft', 0, { metaKey: true }))
  expect(recorder.keyUp(modifierEvent('MetaLeft', 40))).toBeNull()
  recorder.keyDown(modifierEvent('MetaRight', 165, { metaKey: true }))
  expect(recorder.keyUp(modifierEvent('MetaRight', 200))).toBe('DoubleTap:Command')
  expect(recorder.keyUp(modifierEvent('MetaRight', 201))).toBeNull()
})

it('ignores a held key and cancels a pending tap when a chord is used', () => {
  const recorder = new ModifierDoubleTapRecorder()
  recorder.keyDown(modifierEvent('AltLeft', 0, { altKey: true }))
  expect(recorder.keyUp(modifierEvent('AltLeft', 500))).toBeNull()
  recorder.keyDown(modifierEvent('AltLeft', 540, { altKey: true }))
  expect(recorder.keyUp(modifierEvent('AltLeft', 580))).toBeNull()
  recorder.keyDown(modifierEvent('AltLeft', 640, { altKey: true }))
  recorder.keyDown(modifierEvent('KeyA', 670, { altKey: true }))
  expect(recorder.keyUp(modifierEvent('AltLeft', 690))).toBeNull()
  recorder.keyDown(modifierEvent('AltLeft', 710, { altKey: true }))
  expect(recorder.keyUp(modifierEvent('AltLeft', 740))).toBeNull()
})

it('matches configured clipboard commands in secure inputs by physical key', () => {
  const bindings = [
    { id: 'clipboard.history', enabled: true, shortcut: 'Alt+V' },
    { id: 'clipboard.favorites', enabled: true, shortcut: 'Ctrl+Alt+V' },
  ]
  const event = { ...modifierEvent('KeyV', 0, { altKey: true }), key: '√', getModifierState: () => true }
  expect(clipboardShortcut(event, bindings, true)).toBe('history')
  expect(clipboardShortcut({ ...event, repeat: true }, bindings, true)).toBe('history')
  expect(clipboardShortcut({ ...event, ctrlKey: true }, bindings, true)).toBe('favorites')
  expect(clipboardShortcut({ ...event, altKey: false }, bindings, true)).toBeUndefined()
  expect(clipboardShortcut({ ...event, isComposing: true }, bindings, true)).toBeUndefined()
  expect(clipboardShortcut(event, bindings, false)).toBeUndefined()
  bindings[0].shortcut = 'Alt+B'
  expect(clipboardShortcut(event, bindings, true)).toBeUndefined()
})
