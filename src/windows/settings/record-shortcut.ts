type ShortcutKey = Pick<KeyboardEvent, 'code' | 'key' | 'ctrlKey' | 'altKey' | 'shiftKey' | 'metaKey' | 'isComposing' | 'repeat' | 'getModifierState'>

const supported = new Set([
  'Space', 'Enter', 'Escape', 'Tab', 'Backspace', 'Delete', 'Insert', 'Home', 'End',
  'PageUp', 'PageDown', 'ArrowUp', 'ArrowDown', 'ArrowLeft', 'ArrowRight',
  'Backquote', 'Backslash', 'BracketLeft', 'BracketRight', 'Comma', 'Equal',
  'Minus', 'Period', 'Quote', 'Semicolon', 'Slash',
  'NumpadAdd', 'NumpadSubtract', 'NumpadMultiply', 'NumpadDivide', 'NumpadDecimal',
  'NumpadEnter', 'NumpadEqual',
])

export function recordShortcut(event: ShortcutKey, metaLabel: 'Command' | 'Super' = 'Super'): string | null {
  if (event.repeat || event.isComposing || event.getModifierState('AltGraph')) return null
  if (!event.ctrlKey && !event.altKey && !event.metaKey) return null
  const { code } = event
  const key = /^Key[A-Z]$/.test(code) ? code.slice(3)
    : /^Digit[0-9]$/.test(code) ? code.slice(5)
    : supported.has(code) || /^(?:F(?:[1-9]|1[0-9]|2[0-4])|Numpad[0-9])$/.test(code) ? code
    : null
  if (!key) return null
  const modifiers = [
    event.metaKey && metaLabel,
    event.ctrlKey && 'Ctrl',
    event.altKey && 'Alt',
    event.shiftKey && 'Shift',
  ].filter(Boolean)
  return [...modifiers, key].join('+')
}

const macKeys: Record<string, string> = {
  Command: '⌘', Cmd: '⌘', Super: '⌘', Ctrl: '⌃', Control: '⌃',
  Alt: '⌥', Option: '⌥', Shift: '⇧',
}

export function formatShortcut(value: string, mac: boolean): string {
  const keys = value.split('+')
  if (!mac || keys.length < 2) return value
  const key = keys.pop()
  return `${keys.map((modifier) => macKeys[modifier] ?? modifier).join('')} ${key}`
}
