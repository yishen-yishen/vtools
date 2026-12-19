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
  return event.repeat ? null : shortcutChord(event, metaLabel)
}

function shortcutChord(event: ShortcutKey, metaLabel: 'Command' | 'Super') {
  if (event.isComposing || (metaLabel !== 'Command' && event.getModifierState('AltGraph'))) return null
  const { code } = event
  const functionKey = /^F(?:[1-9]|1[0-9]|2[0-4])$/.test(code)
  if (!event.ctrlKey && !event.altKey && !event.metaKey && (!functionKey || event.shiftKey)) return null
  const key = /^Key[A-Z]$/.test(code) ? code.slice(3)
    : /^Digit[0-9]$/.test(code) ? code.slice(5)
    : functionKey || supported.has(code) || /^Numpad[0-9]$/.test(code) ? code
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

// A secure input can receive the keystroke instead of the system hotkey.
export function clipboardShortcut(event: ShortcutKey, bindings: readonly {
  id: string; enabled: boolean; shortcut: string | null
}[], mac: boolean) {
  const chord = shortcutChord(event, mac ? 'Command' : 'Super')
  if (!chord) return
  const id = bindings.find(binding => binding.enabled && binding.shortcut === chord)?.id
  if (id === 'clipboard.history') return 'history'
  if (id === 'clipboard.favorites') return 'favorites'
}

const tapInterval = 450
type ModifierTapKey = Pick<KeyboardEvent, 'code' | 'ctrlKey' | 'altKey' | 'shiftKey' | 'metaKey' | 'timeStamp' | 'repeat' | 'isComposing'>

const tapModifiers = [
  ['Meta', 'metaKey', 'Command'],
  ['Control', 'ctrlKey', 'Ctrl'],
  ['Alt', 'altKey', 'Alt'],
  ['Shift', 'shiftKey', 'Shift'],
] as const

export function isModifierDoubleTap(value: string) {
  return value.startsWith('DoubleTap:')
}

export class ModifierDoubleTapRecorder {
  private down?: { code: string; time: number }
  private released?: { name: string; time: number }

  reset() {
    this.down = undefined
    this.released = undefined
  }

  keyDown(event: ModifierTapKey) {
    if (event.repeat && this.down?.code === event.code) return
    const held = tapModifiers.filter(([, flag]) => event[flag])
    if (this.down || event.isComposing || event.repeat || held.length !== 1
      || ![held[0][0] + 'Left', held[0][0] + 'Right'].includes(event.code)) {
      this.reset()
      return
    }
    if (this.released?.name !== held[0][2]) this.released = undefined
    this.down = { code: event.code, time: event.timeStamp }
  }

  keyUp(event: ModifierTapKey): string | null {
    const { down, released } = this
    const name = tapModifiers.find(([code]) => event.code === code + 'Left' || event.code === code + 'Right')?.[2]
    this.reset()
    if (!name || down?.code !== event.code || event.isComposing || tapModifiers.some(([, flag]) => event[flag])
      || event.timeStamp - down.time > tapInterval) return null
    if (released?.name === name && event.timeStamp - released.time <= tapInterval) return `DoubleTap:${name}`
    this.released = { name, time: event.timeStamp }
    return null
  }
}

const macKeys: Record<string, string> = {
  Command: '⌘', Cmd: '⌘', Super: '⌘', Ctrl: '⌃', Control: '⌃',
  Alt: '⌥', Option: '⌥', Shift: '⇧',
}

export function formatShortcut(value: string, mac: boolean): string {
  if (isModifierDoubleTap(value)) {
    const modifier = value.slice('DoubleTap:'.length)
    return `${mac ? macKeys[modifier] ?? modifier : modifier} × 2`
  }
  const keys = value.split('+')
  if (!mac || keys.length < 2) return value
  const key = keys.pop()
  return `${keys.map((modifier) => macKeys[modifier] ?? modifier).join('')} ${key}`
}
