import { describe, expect, it } from 'vitest'
import { launcherAction, type LauncherKey } from './keyboard'

const event = (key: string, overrides: Partial<LauncherKey> = {}): LauncherKey => ({
  key, keyCode: 0, isComposing: false, metaKey: false, ctrlKey: false,
  altKey: false, shiftKey: false, ...overrides,
})

describe('launcher keyboard', () => {
  it('leaves candidate navigation and dismissal to the IME', () => {
    for (const key of ['Escape', 'Enter', 'ArrowDown', 'ArrowUp']) {
      expect(launcherAction(event(key), true)).toBeUndefined()
      expect(launcherAction(event(key, { isComposing: true }), false)).toBeUndefined()
      expect(launcherAction(event(key, { keyCode: 229 }), false)).toBeUndefined()
    }
  })

  it('handles unmodified navigation and settings without consuming Tab', () => {
    expect(launcherAction(event('ArrowDown'), false)).toBe('next')
    expect(launcherAction(event('Escape'), false)).toBe('hide')
    expect(launcherAction(event('Unidentified', { code: 'Escape' }), false)).toBe('hide')
    expect(launcherAction(event('Unidentified', { keyCode: 27 }), false)).toBe('hide')
    expect(launcherAction(event('F1'), false)).toBeUndefined()
    expect(launcherAction(event('F3'), false)).toBeUndefined()
    expect(launcherAction(event(',', { metaKey: true }), false)).toBe('settings')
    expect(launcherAction(event(',', { ctrlKey: true }), false)).toBe('settings')
    expect(launcherAction(event('Tab'), false)).toBeUndefined()
    expect(launcherAction(event('ArrowUp', { shiftKey: true }), false)).toBeUndefined()
  })
})
