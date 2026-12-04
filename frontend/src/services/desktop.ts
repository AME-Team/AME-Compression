// Desktop bridge for the renderer.
//
// The app ships as a Tauri 2 shell, but the same bundle still runs in a plain
// browser during `vite dev` and in the Electron shell while it exists. Every
// call goes through this module so the views never touch `window` APIs
// directly: Tauri first, Electron as the fallback, and a no-op outside a
// desktop shell.
//
// `globalThis` is used instead of `window` because the unit tests import this
// module from the Node project, which has no DOM library.

import { invoke } from '@tauri-apps/api/core'
import { getCurrentWebview } from '@tauri-apps/api/webview'
import { getCurrentWindow } from '@tauri-apps/api/window'

export interface BackendStatus {
  running: boolean
  healthy: boolean
  port: number
  error: string | null
}

/** The subset of the Electron preload bridge this module still calls. */
interface ElectronBridge {
  getApiUrl?: () => Promise<string>
  getBackendStatus?: () => Promise<{ running: boolean; healthy: boolean; port: number }>
  restartBackend?: () => Promise<boolean>
  selectFile?: () => Promise<string | null>
  selectFiles?: () => Promise<string[] | null>
  sendNotification?: (title: string, body: string) => Promise<void>
  setThemeColor?: (mode: string) => Promise<void>
  onBackendCrashed?: (callback: () => void) => () => void
  respondBackendCrash?: (action: string) => void
}

interface DesktopGlobal {
  __TAURI_INTERNALS__?: unknown
  electronAPI?: ElectronBridge
}

/** How often the Tauri shell checks whether the sidecar disappeared. */
const CRASH_POLL_MS = 2000

const desktopGlobal = (): DesktopGlobal => globalThis as typeof globalThis & DesktopGlobal

const isTauri = (): boolean => '__TAURI_INTERNALS__' in desktopGlobal()

/**
 * Normalises a dialog result. Tauri returns `null` when the dialog is
 * cancelled and Electron returns `null` too, so both become "no files".
 */
export const pathsFromSelection = (selection: readonly string[] | null | undefined): string[] =>
  selection === null || selection === undefined ? [] : [...selection]

const electronApi = (): ElectronBridge | undefined => desktopGlobal().electronAPI

export const getApiUrl = async (): Promise<string> => {
  if (isTauri()) return invoke<string>('get_api_url')
  const api = electronApi()
  if (api?.getApiUrl) return api.getApiUrl()
  return 'http://localhost:5000/api'
}

export const getBackendStatus = async (): Promise<BackendStatus> => {
  if (isTauri()) return invoke<BackendStatus>('get_backend_status')
  const api = electronApi()
  if (api?.getBackendStatus) {
    const status = await api.getBackendStatus()
    return { ...status, error: null }
  }
  return { running: false, healthy: false, port: 5000, error: null }
}

export const restartBackend = async (): Promise<void> => {
  if (isTauri()) {
    await invoke('restart_backend')
    return
  }
  await electronApi()?.restartBackend?.()
}

/**
 * Restarts the backend through whichever shell is running, so the caller does
 * not need to know about the Electron crash-recovery channel.
 */
export const recoverBackend = async (): Promise<void> => {
  if (isTauri()) {
    await invoke('restart_backend')
    return
  }
  const api = electronApi()
  if (api?.restartBackend) {
    await api.restartBackend()
    return
  }
  api?.respondBackendCrash?.('restart')
}

/** Waits until the loopback API answers, so callers can refresh derived state. */
export const waitForBackend = async (attempts = 10, delayMs = 300): Promise<boolean> => {
  for (let attempt = 0; attempt < attempts; attempt += 1) {
    try {
      const status = await getBackendStatus()
      if (status.healthy) return true
    } catch {
      // Keep polling; the backend may still be binding the port.
    }
    await new Promise((resolve) => {
      setTimeout(resolve, delayMs)
    })
  }
  return false
}

export const selectFile = async (): Promise<string | null> => {
  if (isTauri()) return await invoke<string | null>('select_file')
  const selected = await electronApi()?.selectFile?.()
  return selected ?? null
}

export const selectFiles = async (): Promise<string[]> => {
  if (isTauri()) return pathsFromSelection(await invoke<string[] | null>('select_files'))
  return pathsFromSelection(await electronApi()?.selectFiles?.())
}

export const sendNotification = async (title: string, body: string): Promise<void> => {
  try {
    if (isTauri()) {
      await invoke('send_notification', { title, body })
      return
    }
    await electronApi()?.sendNotification?.(title, body)
  } catch (error: unknown) {
    // Notifications are best effort; callers use them as fire-and-forget.
    console.error('Failed to send the notification', error)
  }
}

export const setThemeColor = async (mode: string): Promise<void> => {
  try {
    if (isTauri()) {
      await invoke('set_theme_color', { mode })
      return
    }
    await electronApi()?.setThemeColor?.(mode)
  } catch (error: unknown) {
    // The CSS theme already switched; a native window tint failure is cosmetic.
    console.error('Failed to set the window theme colour', error)
  }
}

export const respondBackendCrash = (action: 'restart' | 'exit'): void => {
  if (isTauri()) {
    if (action === 'restart') {
      void restartBackend().catch((error: unknown) => {
        console.error('Failed to restart the backend', error)
      })
    } else {
      void getCurrentWindow()
        .close()
        .catch((error: unknown) => {
          console.error('Failed to close the window', error)
        })
    }
    return
  }
  electronApi()?.respondBackendCrash?.(action)
}

/**
 * Calls `callback` when the backend stops, and returns the unsubscribe
 * function. The Tauri shell has no crash event, so the status command is
 * polled and a running → stopped transition is reported once per stop.
 */
export const onBackendCrashed = (callback: () => void): (() => void) => {
  if (!isTauri()) {
    return electronApi()?.onBackendCrashed?.(callback) ?? (() => undefined)
  }
  const state: {
    wasRunning: boolean
    stopped: boolean
    ticks: number
    timer?: ReturnType<typeof setInterval>
  } = { wasRunning: false, stopped: false, ticks: 0 }
  state.timer = setInterval(() => {
    void (async () => {
      try {
        const status = await getBackendStatus()
        if (state.wasRunning && !status.running && !state.stopped) callback()
        state.wasRunning = status.running
        state.ticks += 1
      } catch {
        // The probe failed; the next tick retries instead of reporting a crash.
      }
    })()
  }, CRASH_POLL_MS)
  void (async () => {
    try {
      const status = await getBackendStatus()
      // Only seed before the first tick, so a slow probe cannot overwrite it.
      if (state.ticks === 0) state.wasRunning = status.running
    } catch {
      // The seed probe failed; the interval keeps polling regardless.
    }
  })()
  return () => {
    state.stopped = true
    if (state.timer !== undefined) clearInterval(state.timer)
  }
}

/**
 * Calls `callback` with the dropped file paths. Tauri delivers drag and drop
 * through the webview event, while Electron and the browser keep the HTML5
 * `drop` event, so the caller keeps its own handler for those shells.
 */
export const onFilesDropped = (
  callback: (paths: string[]) => void,
  onDragState?: (active: boolean) => void,
): (() => void) => {
  if (!isTauri()) return () => undefined
  let unlisten: (() => void) | undefined
  let disposed = false
  void getCurrentWebview()
    .onDragDropEvent((event) => {
      if (event.payload.type === 'enter' || event.payload.type === 'over') {
        onDragState?.(true)
        return
      }
      if (event.payload.type === 'leave') {
        onDragState?.(false)
        return
      }
      onDragState?.(false)
      const paths = event.payload.paths.filter((path) => path.length > 0)
      if (paths.length > 0) callback(paths)
    })
    .then((stop) => {
      if (disposed) {
        stop()
        return
      }
      unlisten = stop
    })
    .catch((error: unknown) => {
      console.error('Failed to subscribe to drag and drop', error)
    })
  return () => {
    disposed = true
    unlisten?.()
  }
}
