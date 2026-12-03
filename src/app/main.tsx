import { getCurrentWebviewWindow } from '@tauri-apps/api/webviewWindow'
import { StrictMode } from 'react'
import { createRoot } from 'react-dom/client'
import { Launcher } from '../windows/launcher/Launcher'
import { SettingsWindow } from '../windows/settings/SettingsWindow'
import './style.css'

const label = getCurrentWebviewWindow().label
document.body.dataset.window = label
createRoot(document.getElementById('root')!).render(
  <StrictMode>{label === 'settings' ? <SettingsWindow /> : <Launcher />}</StrictMode>,
)
