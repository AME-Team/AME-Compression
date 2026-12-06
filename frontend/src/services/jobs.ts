import { invoke } from '@tauri-apps/api/core'

import type { Job, JobStatus, MediaInfo, QualityAnalysisResult, TaskResult } from '../types'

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
  resolution: string | null
}

interface DesktopGlobal {
  __TAURI_INTERNALS__?: unknown
}

const desktopGlobal = (): DesktopGlobal => globalThis as typeof globalThis & DesktopGlobal

/** True when the window runs inside the Tauri shell. */
export const isTauriRuntime = (): boolean => '__TAURI_INTERNALS__' in desktopGlobal()

/** The reason the window shows when it is opened in a plain browser. */
export const DESKTOP_ONLY_MESSAGE = 'この機能はデスクトップアプリでのみ利用できます。'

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
    // Native ids are prefixed so a merged list can tell the two queues apart.
    id: `n${view.id}`,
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
  if (!id.startsWith('n')) {
    throw new Error('このジョブはネイティブキューにありません。')
  }
  if (!isTauriRuntime()) throw new Error(DESKTOP_ONLY_MESSAGE)
  await invoke<boolean>('cancel_job', { id: Number(id.slice(1)) })
}

/** Queues a video encode in the native path. */
export const enqueueVideo = async (payload: VideoJobPayload): Promise<string> => {
  if (!isTauriRuntime()) throw new Error(DESKTOP_ONLY_MESSAGE)
  const id = await invoke<number>('enqueue_video', { request: payload })
  return String(id)
}

/** The probe result the window needs before enqueueing. */
export interface ProbeInfo {
  type: 'video' | 'audio'
  duration: number | null
  width: number | null
  height: number | null
  fps: number | null
  bit_rate: number | null
  bit_rate_estimated: boolean
  bit_depth: number | null
  pix_fmt: string | null
  codec_name: string | null
  size_bytes: number | null
}

/** Reads the media facts the encoder needs from the native probe. */
export const probeMedia = async (path: string): Promise<ProbeInfo> => {
  if (!isTauriRuntime()) throw new Error(DESKTOP_ONLY_MESSAGE)
  return invoke<ProbeInfo>('probe_media', { path })
}

/** Asks the shell where the compressed file should be written. */
export const outputPathFor = async (input: string, container: string): Promise<string> => {
  if (!isTauriRuntime()) throw new Error(DESKTOP_ONLY_MESSAGE)
  return invoke<string>('output_path_for', { input, container })
}

/** Audio job as the `enqueue_audio` command expects it. */
export interface AudioJobPayload {
  input: string
  output: string
  bitrate: string | null
  keep_metadata: boolean | null
  volume_gain_db: string | null
  denoise_level: number | null
}

/**
 * The default MP3 path, matching `AudioCommand::default_output`.
 *
 * Python never numbers these names: a second run overwrites the first.
 */
export const audioOutputPath = (input: string): string => {
  const name = input.split(/[\\/]/).pop() ?? input
  const stem = name.replace(/\.[^.]+$/, '')
  const directory = input.slice(0, input.length - name.length)
  return `${directory}${stem}_compressed.mp3`
}

/** Queues an audio encode in the native path. */
export const enqueueAudio = async (payload: AudioJobPayload): Promise<string> => {
  if (!isTauriRuntime()) throw new Error(DESKTOP_ONLY_MESSAGE)
  const id = await invoke<number>('enqueue_audio', { request: payload })
  return `n${id}`
}

/** Adapts the probe result to the shape the info panel renders. */
export const toMediaInfo = (info: ProbeInfo): MediaInfo => {
  const media: MediaInfo = { type: info.type, duration: info.duration ?? 0 }
  if (info.width !== null) media.width = info.width
  if (info.height !== null) media.height = info.height
  if (info.fps !== null) media.fps = info.fps
  if (info.bit_rate !== null) media.bit_rate = info.bit_rate
  media.bit_rate_estimated = info.bit_rate_estimated
  if (info.bit_depth !== null) media.bit_depth = info.bit_depth
  if (info.pix_fmt !== null) media.pix_fmt = info.pix_fmt
  if (info.codec_name !== null) media.codec_name = info.codec_name
  if (info.size_bytes !== null) media.size_bytes = info.size_bytes
  return media
}

/**
 * Asks the desktop backend for recommended settings.
 *
 * Audio and video go to different commands, and both answers are shaped like
 * the Flask route so the view does not branch on the backend.
 */
export async function analyzeSettings(
  path: string,
  kind: 'video' | 'audio',
): Promise<QualityAnalysisResult> {
  if (!isTauriRuntime()) throw new Error(DESKTOP_ONLY_MESSAGE)
  const command = kind === 'audio' ? 'analyze_audio_quality' : 'analyze_quality'
  const result = await invoke<QualityAnalysisResult>(command, { path })
  return { ...result, path, media_type: kind }
}
