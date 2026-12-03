import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import { ipc, type LauncherSnapshot } from './ipc'

export function subscribeLauncher(
  receive: (snapshot: LauncherSnapshot) => void,
  fail: (error: unknown) => void,
): () => void {
  let disposed = false
  let unlisten: (() => void) | undefined
  let latest = -1

  const accept = (snapshot: LauncherSnapshot) => {
    if (disposed || snapshot.stateVersion <= latest) return
    latest = snapshot.stateVersion
    receive(snapshot)
  }

  void (async () => {
    try {
      unlisten = await getCurrentWebviewWindow().listen<LauncherSnapshot>('launcher://state', ({ payload }) => accept(payload))
      if (disposed) {
        unlisten()
        return
      }
      accept(await ipc.ready())
    } catch (error) {
      if (!disposed) fail(error)
    }
  })()

  return () => {
    disposed = true
    unlisten?.()
  }
}

export function subscribe<T>(name: string, receive: (data: T) => void): () => void {
  let disposed = false
  let unlisten: (() => void) | undefined
  void getCurrentWebviewWindow().listen<T>(name, ({ payload }) => {
    if (!disposed) receive(payload)
  }).then((cleanup) => {
    if (disposed) cleanup()
    else unlisten = cleanup
  }).catch(() => undefined)
  return () => { disposed = true; unlisten?.() }
}
