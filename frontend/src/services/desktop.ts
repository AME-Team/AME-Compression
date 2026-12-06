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

/** API base URL used when the module runs outside the Tauri shell. */
const FALLBACK_API_URL = 'http://localhost:5000/api'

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

/** The desktop build talks to the native commands, so there is no API base. */
export const getApiUrl = async (): Promise<string> => FALLBACK_API_URL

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
