import { invoke } from '@tauri-apps/api/core'

import type { AppSettings } from '../types'
import { isTauriRuntime } from './jobs'

/** Shape `settings.json` is read as; every key is optional. */
export type StoredSettings = Record<string, unknown>

/**
 * Reads `settings.json` through the desktop backend.
 *
 * Returns `null` in the browser, where the Flask route still answers. A
 * missing or broken file comes back as `{}`, so the caller keeps its defaults.
 */
export async function loadNativeSettings(): Promise<Partial<AppSettings> | null> {
  if (!isTauriRuntime()) return null
  try {
    return await invoke<Partial<AppSettings>>('settings_load')
  } catch (error) {
    console.error('Failed to read settings', error)
    // An unreadable file is empty settings, not a reason to fail startup.
    return {}
  }
}

/**
 * Merges settings into `settings.json` through the desktop backend.
 *
 * Does nothing in the browser; the Flask route is used there instead.
 */
export async function saveNativeSettings(settings: object): Promise<void> {
  if (!isTauriRuntime()) return
  await invoke('settings_save', { settings })
}
