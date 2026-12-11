export interface LauncherKey {
  key: string
  code?: string
  keyCode: number
  isComposing: boolean
  metaKey: boolean
  ctrlKey: boolean
  altKey: boolean
  shiftKey: boolean
}

export function isEscape(event: Pick<LauncherKey, 'key' | 'code' | 'keyCode'>) {
  return event.key === 'Escape' || event.key === 'Esc' || event.code === 'Escape' || event.keyCode === 27
}

export function launcherAction(event: LauncherKey, compositionActive: boolean) {
  if (compositionActive || event.isComposing || event.keyCode === 229) return
  const { key, metaKey, ctrlKey, altKey, shiftKey } = event
  if (key === ',' && (metaKey || ctrlKey) && !altKey && !shiftKey) return 'settings'
  if (metaKey || ctrlKey || altKey || shiftKey) return
  if (isEscape(event)) return 'hide'
  switch (key) {
    case 'ArrowDown': return 'next'
    case 'ArrowUp': return 'previous'
    case 'Enter': return 'execute'
  }
}
