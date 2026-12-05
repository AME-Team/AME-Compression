import { invoke } from '@tauri-apps/api/core'

import type { Job, JobStatus, TaskResult } from '../types'

/** Shape returned by the `list_jobs` command. */
export interface JobView {
  id: number
  label: string
  state: string
  progress: number | null
  cancel_requested: boolean
  message: string | null
  output_bytes: number | null
  target_size_achieved: boolean | null
  kind: string
}

/** Video job as the `enqueue_video` command expects it. */
export interface VideoJobPayload {
  input: string
  output: string
  source_width: number
  source_height: number
  duration_us: number | null
  crf: number
  preset: number
  max_fps: number | null
  ten_bit: boolean
  visual_tuning: boolean
  audio_enabled: boolean
  audio_bitrate_kbps: number
  compression_mode: string | null
  target_size_bytes: number | null
  target_size_percent: number | null
  volume_gain_db: string | null
  denoise_level: number | null
}

interface DesktopGlobal {
  __TAURI_INTERNALS__?: unknown
}

const desktopGlobal = (): DesktopGlobal => globalThis as typeof globalThis & DesktopGlobal

/** True when the window runs inside the Tauri shell. */
export const isTauriRuntime = (): boolean => '__TAURI_INTERNALS__' in desktopGlobal()

/** The reason the window shows when it is opened in a plain browser. */
export const DESKTOP_ONLY_MESSAGE =
  'この機能はデスクトップアプリでのみ利用できます。'

const mapStatus = (state: string): JobStatus => {
  switch (state) {
    case 'queued':
      return 'pending'
    case 'running':
      return 'running'
    case 'completed':
      return 'success'
    case 'cancelled':
      return 'failed'
    default:
      return 'failed'
  }
}

/** Builds the result block, omitting fields the queue never saw. */
const completedResult = (view: JobView): TaskResult | null => {
  if (view.state !== 'completed') return null
  const result: TaskResult = {}
  if (view.output_bytes !== null) result.output_size = view.output_bytes
  if (view.target_size_achieved !== null) {
    result.target_size_achieved = view.target_size_achieved
  }
  return result
}

/** Converts a queue snapshot into the row the job list renders. */
export const mapJobView = (view: JobView): Job => {
  const percent = Math.round((view.progress ?? 0) * 100)
  return {
    id: String(view.id),
    status: mapStatus(view.state),
    progress: view.state === 'running' ? { percent, eta: 0 } : null,
    result: completedResult(view),
    type: view.kind === 'audio' ? 'audio' : 'video',
    filename: view.label,
  }
}

/** Lists the jobs the native queue remembers. */
export const listJobs = async (): Promise<Job[]> => {
  if (!isTauriRuntime()) return []
  const views = await invoke<JobView[]>('list_jobs')
  return views.map(mapJobView)
}

/** Asks the native queue to stop a job. */
export const cancelJob = async (id: string): Promise<void> => {
  if (!isTauriRuntime()) throw new Error(DESKTOP_ONLY_MESSAGE)
  await invoke<boolean>('cancel_job', { id: Number(id) })
}

/** Queues a video encode in the native path. */
export const enqueueVideo = async (payload: VideoJobPayload): Promise<string> => {
  if (!isTauriRuntime()) throw new Error(DESKTOP_ONLY_MESSAGE)
  const id = await invoke<number>('enqueue_video', { request: payload })
  return String(id)
}
