import { beforeEach, describe, expect, it, vi } from 'vitest'
import { subscribeLauncher } from './events'
import type { LauncherSnapshot } from './ipc'

const { listen, ready } = vi.hoisted(() => ({
  listen: vi.fn(),
  ready: vi.fn(),
}))

vi.mock('@tauri-apps/api/webviewWindow', () => ({
  getCurrentWebviewWindow: () => ({ listen }),
}))
vi.mock('./ipc', () => ({ ipc: { ready } }))

function snapshot(stateVersion: number): LauncherSnapshot {
  return {
    sessionId: String(stateVersion), state: 'visible', stateVersion,
    view: 'search', theme: 'system', glass: false, configRevision: 0,
  }
}

describe('launcher state subscription', () => {
  beforeEach(() => vi.resetAllMocks())

  it('installs the listener before ready and ignores an older ready snapshot', async () => {
    const unlisten = vi.fn()
    let emit: (event: { payload: LauncherSnapshot }) => void = () => undefined
    listen.mockImplementation(async (_name, handler: typeof emit) => {
      emit = handler
      return unlisten
    })
    ready.mockImplementation(async () => {
      emit({ payload: snapshot(3) })
      return snapshot(2)
    })
    const receive = vi.fn()
    const fail = vi.fn()
    const unsubscribe = subscribeLauncher(receive, fail)

    await vi.waitFor(() => expect(ready).toHaveBeenCalledOnce())
    expect(receive.mock.calls).toEqual([[snapshot(3)]])
    emit({ payload: snapshot(1) })
    emit({ payload: snapshot(4) })
    expect(receive.mock.calls).toEqual([[snapshot(3)], [snapshot(4)]])
    expect(fail).not.toHaveBeenCalled()

    unsubscribe()
    emit({ payload: snapshot(5) })
    expect(receive).toHaveBeenCalledTimes(2)
    expect(unlisten).toHaveBeenCalledOnce()
  })

  it('removes a listener that resolves after disposal without calling ready', async () => {
    const unlisten = vi.fn()
    listen.mockResolvedValue(unlisten)
    const dispose = subscribeLauncher(vi.fn(), vi.fn())
    dispose()
    await vi.waitFor(() => expect(unlisten).toHaveBeenCalledOnce())
    expect(ready).not.toHaveBeenCalled()
  })
})
