import { expect, it } from 'vitest'
import { formatShortcut, recordShortcut } from './record-shortcut'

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

it('ignores modifier-only, unmodified, repeating and IME input', () => {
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
})
