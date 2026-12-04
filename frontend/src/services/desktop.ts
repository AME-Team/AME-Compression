// Desktop bridge for the renderer.
//
// The app ships as a Tauri 2 shell, but the same bundle still runs in a plain
// browser during `vite dev`. Every call goes through this module so the views
// never touch `window` APIs directly: the Tauri command first, then a no-op or
// a loopback default outside the shell.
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

/** API base URL used when the module runs outside the Tauri shell. */
const FALLBACK_API_URL = 'http://localhost:5000/api'

/** Status reported when the module runs outside the Tauri shell. */
const FALLBACK_STATUS: BackendStatus = {
  running: false,
  healthy: false,
  port: 5000,
  error: null,
}

/** How often the shell checks whether the sidecar disappeared. */
const CRASH_POLL_MS = 2000

interface DesktopGlobal {
  __TAURI_INTERNALS__?: unknown
}

const desktopGlobal = (): DesktopGlobal => globalThis as typeof globalThis & DesktopGlobal

const isTauri = (): boolean => '__TAURI_INTERNALS__' in desktopGlobal()

/**
 * Normalises a dialog result. Tauri returns `null` when the dialog is
 * cancelled, which becomes "no files".
 */
export const pathsFromSelection = (selection: readonly string[] | null | undefined): string[] =>
  selection === null || selection === undefined ? [] : [...selection]

export const getApiUrl = async (): Promise<string> => {
  if (isTauri()) return invoke<string>('get_api_url')
  return FALLBACK_API_URL
}

export const getBackendStatus = async (): Promise<BackendStatus> => {
  if (isTauri()) return invoke<BackendStatus>('get_backend_status')
  return FALLBACK_STATUS
}

export const restartBackend = async (): Promise<void> => {
  if (!isTauri()) return
  await invoke('restart_backend')
}

/**
 * Restarts the backend so the caller can wait for the API and refresh the
 * values derived from it (the port, the API base URL).
 */
export const recoverBackend = async (): Promise<void> => {
  await restartBackend()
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
  if (!isTauri()) return null
  return await invoke<string | null>('select_file')
}

export const selectFiles = async (): Promise<string[]> => {
  if (!isTauri()) return []
  return pathsFromSelection(await invoke<string[] | null>('select_files'))
}

export const sendNotification = async (title: string, body: string): Promise<void> => {
  if (!isTauri()) return
  try {
    await invoke('send_notification', { title, body })
  } catch (error: unknown) {
    // Notifications are best effort; callers use them as fire-and-forget.
    console.error('Failed to send the notification', error)
  }
}

export const setThemeColor = async (mode: string): Promise<void> => {
  if (!isTauri()) return
  try {
    await invoke('set_theme_color', { mode })
  } catch (error: unknown) {
    // The CSS theme already switched; a native window tint failure is cosmetic.
    console.error('Failed to set the window theme colour', error)
  }
}

export const respondBackendCrash = (action: 'restart' | 'exit'): void => {
  if (!isTauri()) return
  if (action === 'restart') {
    void recoverBackend().catch((error: unknown) => {
      console.error('Failed to restart the backend', error)
    })
    return
  }
  void getCurrentWindow()
    .close()
    .catch((error: unknown) => {
      console.error('Failed to close the window', error)
    })
}

/**
 * Calls `callback` when the backend stops, and returns the unsubscribe
 * function. The shell has no crash event, so the status command is polled and
 * a running → stopped transition is reported once per stop.
 */
export const onBackendCrashed = (callback: () => void): (() => void) => {
  if (!isTauri()) return () => undefined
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
 * Calls `callback` with the dropped file paths and reports the drag state.
 * Outside the shell there is no webview event, so the caller keeps listening
 * for the HTML5 `drop` event instead.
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
