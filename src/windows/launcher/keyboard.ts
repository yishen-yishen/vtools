export interface LauncherKey {
  key: string
  keyCode: number
  isComposing: boolean
  metaKey: boolean
  ctrlKey: boolean
  altKey: boolean
  shiftKey: boolean
}

export function launcherAction(event: LauncherKey, compositionActive: boolean) {
  if (compositionActive || event.isComposing || event.keyCode === 229) return
  const { key, metaKey, ctrlKey, altKey, shiftKey } = event
  if (key === ',' && (metaKey || ctrlKey) && !altKey && !shiftKey) return 'settings'
  if (metaKey || ctrlKey || altKey || shiftKey) return
  switch (key) {
    case 'ArrowDown': return 'next'
    case 'ArrowUp': return 'previous'
    case 'Enter': return 'execute'
    case 'Escape': return 'hide'
  }
}
