import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { Launcher } from '../windows/launcher/Launcher'
import { SettingsWindow } from '../windows/settings/SettingsWindow'
import './style.css'

const label = getCurrentWebviewWindow().label
document.body.dataset.window = label

// Scrolling the selection can put another row under a stationary pointer.
window.addEventListener('keydown', (event) => {
  if (event.key === 'ArrowUp' || event.key === 'ArrowDown') {
    document.body.dataset.keyboard = 'true'
  }
}, true)
function restoreHover() {
  delete document.body.dataset.keyboard
}
window.addEventListener('pointermove', (event) => {
  if (event.movementX || event.movementY) restoreHover()
}, true)
window.addEventListener('pointerdown', restoreHover, true)

createRoot(document.getElementById('root')!).render(
  <StrictMode>{label === 'settings' ? <SettingsWindow /> : <Launcher />}</StrictMode>,
)
