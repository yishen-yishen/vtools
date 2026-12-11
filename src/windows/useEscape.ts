import { useLayoutEffect, useEffectEvent } from 'react'
import { launcherAction } from './launcher/keyboard'

export function useEscape(enabled: boolean, dismiss: () => void) {
  const onDismiss = useEffectEvent(dismiss)
  useLayoutEffect(() => {
    if (!enabled) return
    let composingTarget: EventTarget | null = null
    const startComposition = (event: CompositionEvent) => { composingTarget = event.target }
    const endComposition = () => { composingTarget = null }
    const keydown = (event: globalThis.KeyboardEvent) => {
      if (event.defaultPrevented || event.repeat || launcherAction(event, composingTarget === event.target) !== 'hide') return
      event.preventDefault()
      onDismiss()
    }
    window.addEventListener('compositionstart', startComposition, true)
    window.addEventListener('compositionend', endComposition, true)
    window.addEventListener('blur', endComposition, true)
    window.addEventListener('keydown', keydown, true)
    return () => {
      window.removeEventListener('compositionstart', startComposition, true)
      window.removeEventListener('compositionend', endComposition, true)
      window.removeEventListener('blur', endComposition, true)
      window.removeEventListener('keydown', keydown, true)
    }
  }, [enabled])
}
