import axios from 'axios'

import { getApiUrl } from './desktop'

export const api = axios.create({
  baseURL: 'http://localhost:5000/api', // Fallback
})

let isInitialized = false

export const initializeApi = async (): Promise<void> => {
  if (isInitialized) return

  try {
    api.defaults.baseURL = await getApiUrl()
    isInitialized = true
  } catch (error) {
    // Leave the flag unset so the next call retries the resolution.
    console.error('Failed to resolve the API URL', error)
  }
}

/** Re-resolves the API URL, e.g. after the backend was restarted. */
export const refreshApiUrl = async (): Promise<void> => {
  isInitialized = false
  await initializeApi()
}

export const getApiBase = (): string | undefined => api.defaults.baseURL
