export type JobStatus = 'starting' | 'running' | 'success' | 'failed' | 'pending'
export type JobType = 'video' | 'audio'

export type CompressionMode = 'crf' | 'target_size'
/** Video output container: AV1 + AAC play everywhere from MP4 or Matroska. */
export type OutputContainer = 'mp4' | 'mkv'
export type TargetSizeMode = 'absolute' | 'percent'

export interface Progress {
  percent: number
  eta: number
  speed?: number
  current_time?: number
  total_duration?: number
  fps?: number
  frame?: number
  pass_index?: number
  pass_total?: number
}

export interface TaskResult {
  compression_ratio?: number
  output_size?: number
  duration?: number
  bitrate?: number
  compression_mode?: CompressionMode
  target_size_bytes?: number
  target_size_achieved?: boolean
  video_bitrate_kbps?: number
  [key: string]: unknown
}

export interface Job {
  id: string
  status: JobStatus
  progress: Progress | null
  result: TaskResult | null
  type: JobType
  filename: string
}

export interface MediaInfo {
  type: 'video' | 'audio'
  duration: number
  width?: number
  height?: number
  fps?: number | null
  bitrate?: number
  /** Video bit rate in bits per second; absent when probing failed. */
  bit_rate?: number | null
  /** True when bit_rate did not come from the video stream itself. */
  bit_rate_estimated?: boolean
  /** Colour depth derived from the pixel format (8, 10, 12, ...). */
  bit_depth?: number | null
  pix_fmt?: string | null
  codec_name?: string
  size_bytes?: number | null
}

export interface AppSettings {
  language: string
  appearance_mode: 'light' | 'dark' | 'system'
  accent_color:
    'trust-blue' | 'stable-green' | 'grounded-orange' | 'sophisticated-indigo' | 'clarity-teal'
  ffmpeg_path: string
  default_output_dir: string
}

export type AnalysisMode = 'none' | 'all' | 'video' | 'audio'

export interface QualityAnalysisResult {
  status: 'success' | 'error' | 'skipped'
  recommended_crf: number | null
  recommend_denoise: boolean | null
  denoise_level: number | null
  recommended_volume_gain?: number | null
  bpp: number | null
  reason: string
  path?: string
  media_type?: 'video' | 'audio' | 'unknown'
  recommended_bitrate?: number
  metadata: {
    width?: number | null
    height?: number | null
    fps?: number | null
    duration?: number | null
    bit_rate?: number | null
    codec_name?: string
    sample_rate?: number | null
    channels?: number | null
  }
}

export interface BatchAnalysisItem {
  path: string
  result: QualityAnalysisResult
}
