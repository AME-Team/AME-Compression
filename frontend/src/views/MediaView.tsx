import React, {
  useState,
  useEffect,
  useRef,
  useCallback,
  useImperativeHandle,
  useMemo,
} from 'react'
import { useTranslation } from 'react-i18next'
import type { TFunction } from 'i18next'
import { Upload, Settings, FileSearch, X, Sparkles } from 'lucide-react'
import { api } from '../services/api'
import { onFilesDropped, selectFiles } from '../services/desktop'
import {
  analyzeSettings,
  audioOutputPath,
  enqueueAudio,
  enqueueVideo,
  isTauriRuntime,
  outputPathFor,
  probeMedia,
  toMediaInfo,
} from '../services/jobs'
import { useToast } from '../components/ToastContext'
import type { MediaProfile } from '../profiles'
import {
  DEFAULT_OUTPUT_CONTAINER,
  DEFAULT_SETTINGS,
  DEFAULT_TEN_BIT,
  DEFAULT_VISUAL_TUNING,
  OUTPUT_CONTAINERS,
  isOutputContainer,
} from '../profiles'
import {
  formatBitDepth,
  formatBitRate,
  formatFrameRate,
  formatResolution,
} from '../utils/mediaInfo'
import type {
  QualityAnalysisResult,
  BatchAnalysisItem,
  AnalysisMode,
  CompressionMode,
  OutputContainer,
  TargetSizeMode,
  MediaInfo,
} from '../types'
import Dropdown from '../components/Dropdown'
import {
  TARGET_SIZE_PERCENT_DEFAULT,
  TARGET_SIZE_PERCENT_MAX,
  TARGET_SIZE_PERCENT_MIN,
  clampTargetPercent,
  isValidTargetPercent,
  parseTargetPercent,
  roundTargetPercent,
} from '../utils/targetSize'

const AUDIO_EXTENSIONS = new Set(['mp3', 'wav', 'flac', 'm4a'])

function detectMediaType(filePath: string): 'video' | 'audio' {
  const ext = filePath.split('.').pop()?.toLowerCase() ?? ''
  if (AUDIO_EXTENSIONS.has(ext)) return 'audio'
  return 'video'
}

function formatMegabytes(bytes: number): string {
  const mb = bytes / (1024 * 1024)
  if (mb >= 1024) return `${(mb / 1024).toFixed(2)} GB`
  return `${mb.toFixed(2)} MB`
}

const AUDIO_BITRATE_OPTIONS = [
  '16',
  '24',
  '32',
  '40',
  '48',
  '64',
  '96',
  '128',
  '160',
  '192',
  '256',
  '320',
]
const FPS_OPTIONS = ['240', '144', '120', '90', '60', '50', '48', '30', '25', '24', '20', '12']
const BITRATE_REGEX = /^\d+$/

interface AudioSettingsSectionProps {
  t: TFunction
  volumeMode: string
  setVolumeMode: (val: string) => void
  volumeValue: number
  setVolumeValue: (val: number) => void
  denoiseEnabled: boolean
  setDenoiseEnabled: (val: boolean) => void
  denoiseLevel: number
  setDenoiseLevel: (val: number) => void
  disabled?: boolean
}

const AudioSettingsSection: React.FC<AudioSettingsSectionProps> = ({
  t,
  volumeMode,
  setVolumeMode,
  volumeValue,
  setVolumeValue,
  denoiseEnabled,
  setDenoiseEnabled,
  denoiseLevel,
  setDenoiseLevel,
  disabled = false,
}) => {
  const isLight = denoiseLevel >= 0.0 && denoiseLevel < 0.3
  const isMedium = denoiseLevel >= 0.3 && denoiseLevel < 0.6
  const isStrong = denoiseLevel >= 0.6 && denoiseLevel <= 1.0
  const activePresetLabel = isLight
    ? t('denoise.presets.light')
    : isMedium
      ? t('denoise.presets.medium')
      : isStrong
        ? t('denoise.presets.strong')
        : ''

  return (
    <>
      <div className={`sub-section-title ${disabled ? 'disabled-label' : ''}`}>
        {t('volume.title')}
      </div>
      <div className="settings-grid">
        <div className="setting-item">
          <label htmlFor="volume-mode" className={disabled ? 'disabled-label' : ''}>
            {t('volume.mode')}
          </label>
          <Dropdown
            id="volume-mode"
            value={volumeMode}
            onChange={(val) => {
              setVolumeMode(val)
              if (val === 'multiplier') {
                setVolumeValue(1.0)
              } else {
                setVolumeValue(0)
              }
            }}
            disabled={disabled}
            ariaLabel={t('volume.mode')}
            options={[
              { value: 'disabled', label: t('volume.modes.disabled') },
              { value: 'auto', label: t('volume.modes.auto') },
              { value: 'multiplier', label: t('volume.modes.multiplier') },
              { value: 'db', label: t('volume.modes.db') },
            ]}
          />
        </div>
        {(volumeMode === 'multiplier' || volumeMode === 'db') && (
          <div className="setting-item">
            <label htmlFor="volume-slider" className={disabled ? 'disabled-label' : ''}>
              {volumeMode === 'multiplier' ? t('volume.multiplier_label') : t('volume.db_label')}:{' '}
              {volumeValue}
              {volumeMode === 'db' ? ' dB' : 'x'}
            </label>
            <input
              id="volume-slider"
              type="range"
              min={volumeMode === 'multiplier' ? '0.1' : '-20'}
              max={volumeMode === 'multiplier' ? '5.0' : '20'}
              step={volumeMode === 'multiplier' ? '0.1' : '1'}
              value={volumeValue}
              disabled={disabled}
              onChange={(e) => {
                setVolumeValue(parseFloat(e.target.value))
              }}
              aria-label={`${volumeMode === 'multiplier' ? t('volume.multiplier_label') : t('volume.db_label')}: ${volumeValue}`}
            />
          </div>
        )}
      </div>

      <div className={`sub-section-title ${disabled ? 'disabled-label' : ''}`}>
        {t('denoise.title')}
      </div>
      <div className="settings-grid">
        <div className="setting-item">
          <label htmlFor="denoise-toggle" className={disabled ? 'disabled-label' : ''}>
            <input
              id="denoise-toggle"
              type="checkbox"
              checked={denoiseEnabled}
              disabled={disabled}
              onChange={(e) => {
                setDenoiseEnabled(e.target.checked)
              }}
            />{' '}
            {t('denoise.enable')}
          </label>
        </div>
        {denoiseEnabled && (
          <div className="setting-item span-2">
            <label htmlFor="denoise-slider" className={disabled ? 'disabled-label' : ''}>
              {t('denoise.level')}: {denoiseLevel} ({activePresetLabel})
            </label>
            <div className="preset-row">
              <button
                className={`secondary-button preset-button ${isLight ? 'active' : ''}`}
                onClick={() => {
                  setDenoiseLevel(0.15)
                }}
                aria-pressed={isLight}
                disabled={disabled}
              >
                {t('denoise.presets.light')}
              </button>
              <button
                className={`secondary-button preset-button ${isMedium ? 'active' : ''}`}
                onClick={() => {
                  setDenoiseLevel(0.4)
                }}
                aria-pressed={isMedium}
                disabled={disabled}
              >
                {t('denoise.presets.medium')}
              </button>
              <button
                className={`secondary-button preset-button ${isStrong ? 'active' : ''}`}
                onClick={() => {
                  setDenoiseLevel(0.7)
                }}
                aria-pressed={isStrong}
                disabled={disabled}
              >
                {t('denoise.presets.strong')}
              </button>
            </div>
            <input
              id="denoise-slider"
              type="range"
              min="0"
              max="1"
              step="0.01"
              value={denoiseLevel}
              disabled={disabled}
              onChange={(e) => {
                setDenoiseLevel(parseFloat(e.target.value))
              }}
              aria-label={`${t('denoise.level')}: ${denoiseLevel}`}
            />
          </div>
        )}
      </div>
    </>
  )
}

export interface MediaViewHandle {
  /**
   * Validate the current settings and start the compression jobs.
   *
   * Resolves to true only when at least one job was accepted by the API, so
   * callers do not open the progress dialog for a rejected request.
   */
  startCompression: () => Promise<boolean>
  getCurrentSettings: () => Omit<MediaProfile, 'name'>
  applyProfile: (settings: Omit<MediaProfile, 'name'>) => void
  applyDefaults: () => void
  getInputPaths: () => string[]
  getLoading: () => boolean
}

export interface MediaViewProps {
  onStateChange?: (state: {
    inputPaths: string[]
    loading: boolean
    settings: Omit<MediaProfile, 'name'>
  }) => void
}

const MediaView = React.forwardRef<MediaViewHandle, MediaViewProps>(({ onStateChange }, ref) => {
  const { t } = useTranslation()
  const { showToast } = useToast()
  const [inputPaths, setInputPaths] = useState<string[]>([])
  const [manualInput, setManualInput] = useState('')

  const [compressionMode, setCompressionMode] = useState<CompressionMode>('crf')
  const [targetSizeMode, setTargetSizeMode] = useState<TargetSizeMode>('percent')
  const [targetSizeMb, setTargetSizeMb] = useState('100')
  const [targetSizePercent, setTargetSizePercent] = useState('50')
  const [sourceInfo, setSourceInfo] = useState<MediaInfo | null>(null)
  const [targetSizeError, setTargetSizeError] = useState<string | null>(null)

  // The range input cannot represent an empty value, so the typed string is the
  // single source of truth: the slider, the profile and the API payload are all
  // derived from it.
  const parsedTargetPercent = parseTargetPercent(targetSizePercent)
  const roundedTargetPercent = roundTargetPercent(parsedTargetPercent)
  const sliderTargetPercent = clampTargetPercent(roundedTargetPercent)
  const [lastValidPercent, setLastValidPercent] = useState(TARGET_SIZE_PERCENT_DEFAULT)
  useEffect(() => {
    if (isValidTargetPercent(roundedTargetPercent)) setLastValidPercent(roundedTargetPercent)
  }, [roundedTargetPercent])
  // An invalid draft must not overwrite the saved profile with the fallback.
  const profileTargetPercent = isValidTargetPercent(roundedTargetPercent)
    ? roundedTargetPercent
    : lastValidPercent

  const [crf, setCrf] = useState(25)
  const [preset, setPreset] = useState(6)
  const [maxResolution, setMaxResolution] = useState('original')
  const [customWidth, setCustomWidth] = useState('')
  const [customHeight, setCustomHeight] = useState('')
  const [maxFps, setMaxFps] = useState('unlimited')
  const [videoAudioBitrate, setVideoAudioBitrate] = useState('192')
  const [audioEnabled, setAudioEnabled] = useState(true)

  const [audioBitrate, setAudioBitrate] = useState('192')
  const [keepMetadata, setKeepMetadata] = useState(true)

  const [volumeMode, setVolumeMode] = useState('disabled')
  const [volumeValue, setVolumeValue] = useState(0)
  const [denoiseEnabled, setDenoiseEnabled] = useState(false)
  const [denoiseLevel, setDenoiseLevel] = useState(0.15)
  const [visualTuning, setVisualTuning] = useState<boolean>(DEFAULT_VISUAL_TUNING)
  const [tenBit, setTenBit] = useState<boolean>(DEFAULT_TEN_BIT)
  const [outputContainer, setOutputContainer] = useState<OutputContainer>(DEFAULT_OUTPUT_CONTAINER)

  const [loading, setLoading] = useState(false)
  const [failedFiles, setFailedFiles] = useState<string[]>([])
  const [mediaType, setMediaType] = useState<'video' | 'audio'>('video')
  const [isDragging, setIsDragging] = useState(false)
  const [dropSuccess, setDropSuccess] = useState(false)
  const dropSuccessTimeoutRef = useRef<ReturnType<typeof setTimeout> | null>(null)

  const [analyzingQuality, setAnalyzingQuality] = useState(false)
  const [qualityResult, setQualityResult] = useState<QualityAnalysisResult | null>(null)
  const [analysisMode, setAnalysisMode] = useState<AnalysisMode>('none')
  const [batchAnalysisResults, setBatchAnalysisResults] = useState<BatchAnalysisItem[]>([])
  const [batchAnalyzing, setBatchAnalyzing] = useState(false)
  const [batchProgress, setBatchProgress] = useState({ current: 0, total: 0 })

  const videoFileCount = inputPaths.filter((path) => detectMediaType(path) === 'video').length
  // Source readout: what the file actually is today (resolution, colour depth,
  // bit rate). Missing fields are simply omitted, never rendered as "undefined".
  const sourceSummary = useMemo(() => {
    const parts: { kind: string; label: string }[] = []
    const resolution = formatResolution(sourceInfo?.width, sourceInfo?.height)
    if (resolution) parts.push({ kind: 'resolution', label: resolution })
    const frameRate = formatFrameRate(sourceInfo?.fps)
    if (frameRate) parts.push({ kind: 'frameRate', label: frameRate })
    const depth = formatBitDepth(sourceInfo?.bit_depth)
    if (depth) parts.push({ kind: 'bitDepth', label: depth })
    const rate = formatBitRate(sourceInfo?.bit_rate)
    if (rate) {
      parts.push({
        kind: 'bitRate',
        label: sourceInfo?.bit_rate_estimated
          ? t('video_settings.bit_rate_estimated', { value: rate })
          : rate,
      })
    }
    return parts
  }, [sourceInfo, t])
  const isAnalysisActive = analysisMode !== 'none'
  const disableCrf = isAnalysisActive && (analysisMode === 'all' || analysisMode === 'video')
  const disableAudioSettings =
    isAnalysisActive && (analysisMode === 'all' || analysisMode === 'audio')

  const currentSettings: Omit<MediaProfile, 'name'> = useMemo(
    () => ({
      mediaType,
      compressionMode,
      targetSizeMode,
      targetSizeMb,
      targetSizePercent: profileTargetPercent,
      crf,
      preset,
      maxResolution,
      customWidth,
      customHeight,
      maxFps,
      videoAudioBitrate,
      audioEnabled,
      audioBitrate,
      keepMetadata,
      volumeMode,
      volumeValue,
      denoiseEnabled,
      denoiseLevel,
      visualTuning,
      tenBit,
      outputContainer,
    }),
    [
      mediaType,
      compressionMode,
      targetSizeMode,
      targetSizeMb,
      profileTargetPercent,
      crf,
      preset,
      maxResolution,
      customWidth,
      customHeight,
      maxFps,
      videoAudioBitrate,
      audioEnabled,
      audioBitrate,
      keepMetadata,
      volumeMode,
      volumeValue,
      denoiseEnabled,
      denoiseLevel,
      visualTuning,
      tenBit,
      outputContainer,
    ],
  )

  const applyProfile = useCallback((settings: Omit<MediaProfile, 'name'>): void => {
    setMediaType(settings.mediaType)
    setCompressionMode(settings.compressionMode ?? 'crf')
    setTargetSizeMode(settings.targetSizeMode ?? 'percent')
    setTargetSizeMb(settings.targetSizeMb ?? '100')
    setTargetSizePercent(String(settings.targetSizePercent ?? TARGET_SIZE_PERCENT_DEFAULT))
    setCrf(settings.crf)
    setPreset(settings.preset)
    setMaxResolution(settings.maxResolution)
    setCustomWidth(settings.customWidth)
    setCustomHeight(settings.customHeight)
    setMaxFps(settings.maxFps)
    setVideoAudioBitrate(settings.videoAudioBitrate)
    setAudioEnabled(settings.audioEnabled)
    setAudioBitrate(settings.audioBitrate)
    setKeepMetadata(settings.keepMetadata)
    setVolumeMode(settings.volumeMode)
    setVolumeValue(settings.volumeValue)
    setDenoiseEnabled(settings.denoiseEnabled)
    setDenoiseLevel(settings.denoiseLevel)
    // Profiles saved before the encoder options existed have neither field.
    setVisualTuning(settings.visualTuning ?? DEFAULT_VISUAL_TUNING)
    setTenBit(settings.tenBit ?? DEFAULT_TEN_BIT)
    // localStorage is only JSON.parse'd, so a corrupted or hand-edited profile
    // can hold an unsupported container; validate before it reaches the API.
    const savedContainer = settings.outputContainer
    setOutputContainer(
      savedContainer !== undefined && isOutputContainer(savedContainer)
        ? savedContainer
        : DEFAULT_OUTPUT_CONTAINER,
    )
  }, [])

  const applyDefaults = useCallback((): void => {
    // DEFAULT_SETTINGS carries every field, including outputContainer, so the
    // reset path reuses applyProfile's normalisation instead of duplicating it.
    applyProfile(DEFAULT_SETTINGS)
  }, [applyProfile])

  const handleSelectFiles = async (): Promise<void> => {
    let paths: string[] = []
    try {
      paths = await selectFiles()
    } catch (error) {
      console.error('Failed to open the file picker', error)
      showToast(t('errors.file_picker_failed'), 'error')
      return
    }
    if (paths.length > 0) {
      setInputPaths((prev) => {
        const newPaths = paths.filter((p) => !prev.includes(p))
        return [...prev, ...newPaths]
      })
    }
  }

  const handleDragOver = (e: React.DragEvent): void => {
    e.preventDefault()
    e.stopPropagation()
    e.dataTransfer.dropEffect = 'copy'
    setIsDragging(true)
  }

  const handleDragLeave = (e: React.DragEvent): void => {
    e.preventDefault()
    e.stopPropagation()
    setIsDragging(false)
  }

  // The webview delivers the absolute paths through `onFilesDropped`; the
  // HTML5 drop event carries none, so this handler only stops the browser from
  // opening the file in the window.
  const handleDrop = (e: React.DragEvent): void => {
    e.preventDefault()
    e.stopPropagation()
    setIsDragging(false)
  }

  const handleKeyboardFileSelect = (): void => {
    void handleSelectFiles()
  }

  const addManualPath = (): void => {
    const trimmed = manualInput.trim()
    if (trimmed && !inputPaths.includes(trimmed)) {
      setInputPaths((prev) => [...prev, trimmed])
      setManualInput('')
    }
  }

  const removeFile = (index: number): void => {
    setInputPaths((prev) => prev.filter((_, i) => i !== index))
  }

  const clearFiles = (): void => {
    setInputPaths([])
  }

  // Single drop path: the webview event carries the paths, so filtering out
  // duplicates and showing the success highlight both happen here (the HTML5
  // drop handler only suppresses the browser default).
  useEffect(() => {
    const cleanup = onFilesDropped((dropped) => {
      setIsDragging(false)
      setInputPaths((prev) => {
        const added = dropped.filter((path) => !prev.includes(path))
        return added.length > 0 ? [...prev, ...added] : prev
      })
      setDropSuccess(true)
      if (dropSuccessTimeoutRef.current) {
        clearTimeout(dropSuccessTimeoutRef.current)
      }
      dropSuccessTimeoutRef.current = setTimeout(() => {
        setDropSuccess(false)
      }, 600)
    }, setIsDragging)
    return cleanup
  }, [])

  useEffect(() => {
    const preventDefault = (e: DragEvent): void => {
      e.preventDefault()
    }
    window.addEventListener('dragover', preventDefault)
    window.addEventListener('drop', preventDefault)
    return () => {
      window.removeEventListener('dragover', preventDefault)
      window.removeEventListener('drop', preventDefault)
    }
  }, [])

  useEffect(() => {
    return () => {
      if (dropSuccessTimeoutRef.current) {
        clearTimeout(dropSuccessTimeoutRef.current)
      }
    }
  }, [])

  useEffect(() => {
    const firstVideo = inputPaths.find((path) => detectMediaType(path) === 'video')
    if (!firstVideo) {
      setSourceInfo(null)
      return
    }
    let cancelled = false
    // The desktop shell reads the file itself; the browser still asks Flask.
    const request: Promise<MediaInfo> = isTauriRuntime()
      ? probeMedia(firstVideo).then(toMediaInfo)
      : api
          .get<MediaInfo>('/media/info', { params: { path: firstVideo } })
          .then((response) => response.data)
    request
      .then((info) => {
        if (!cancelled) setSourceInfo(info)
      })
      .catch(() => {
        if (!cancelled) setSourceInfo(null)
      })
    return () => {
      cancelled = true
    }
  }, [inputPaths])

  const commitTargetPercentInput = (): void => {
    if (!isValidTargetPercent(roundedTargetPercent)) {
      setTargetSizeError(t('video_settings.target_size_percent_invalid'))
      return
    }
    setTargetSizePercent(String(roundedTargetPercent))
    setTargetSizeError(null)
  }

  const startCompression = async (): Promise<boolean> => {
    if (compressionMode === 'target_size') {
      const parsedMb = Number.parseFloat(targetSizeMb)
      const valid =
        targetSizeMode === 'percent'
          ? isValidTargetPercent(roundedTargetPercent)
          : Number.isFinite(parsedMb) && parsedMb >= 1
      if (!valid) {
        setTargetSizeError(
          t(
            targetSizeMode === 'percent'
              ? 'video_settings.target_size_percent_invalid'
              : 'video_settings.target_size_invalid',
          ),
        )
        return false
      }
    }
    setTargetSizeError(null)
    setLoading(true)
    setFailedFiles([])

    let volumeGain = null
    if (volumeMode === 'auto') volumeGain = 'auto'
    else if (volumeMode === 'multiplier') volumeGain = `${volumeValue}`
    else if (volumeMode === 'db') volumeGain = `${volumeValue}dB`

    let resolution = maxResolution
    if (maxResolution === 'custom' && customWidth && customHeight) {
      resolution = `${customWidth}x${customHeight}`
    }

    const resolvedVideoAudioBitrate = BITRATE_REGEX.test(videoAudioBitrate)
      ? videoAudioBitrate + 'k'
      : '192k'
    const resolvedAudioBitrate = BITRATE_REGEX.test(audioBitrate) ? audioBitrate + 'k' : '192k'

    const getPerFileCrf = (inputPath: string): number => {
      if (!isAnalysisActive) return crf
      const analysis = batchAnalysisResults.find((r) => r.path === inputPath)
      if (analysis?.result.status === 'success' && analysis.result.media_type === 'video') {
        return analysis.result.recommended_crf ?? crf
      }
      return crf
    }

    const getPerFileDenoise = (inputPath: string): { enabled: boolean; level: number } => {
      if (!isAnalysisActive) return { enabled: denoiseEnabled, level: denoiseLevel }
      const analysis = batchAnalysisResults.find((r) => r.path === inputPath)
      if (analysis?.result.status === 'success' && analysis.result.media_type === 'video') {
        return {
          enabled: analysis.result.recommend_denoise ?? denoiseEnabled,
          level: analysis.result.denoise_level ?? denoiseLevel,
        }
      }
      return { enabled: denoiseEnabled, level: denoiseLevel }
    }

    const getPerFileAudioBitrate = (inputPath: string): string => {
      if (!isAnalysisActive) return resolvedAudioBitrate
      const analysis = batchAnalysisResults.find((r) => r.path === inputPath)
      if (analysis?.result.status === 'success' && analysis.result.media_type === 'audio') {
        const recommended = analysis.result.recommended_bitrate
        if (recommended) return `${recommended}k`
      }
      return resolvedAudioBitrate
    }

    const parsedTargetMb = Number.parseFloat(targetSizeMb)
    const resolvedTargetBytes =
      compressionMode === 'target_size' &&
      targetSizeMode === 'absolute' &&
      Number.isFinite(parsedTargetMb)
        ? Math.round(parsedTargetMb * 1024 * 1024)
        : null
    const resolvedTargetPercent =
      compressionMode === 'target_size' &&
      targetSizeMode === 'percent' &&
      isValidTargetPercent(roundedTargetPercent)
        ? roundedTargetPercent
        : null

    const failed: string[] = []
    let startedCount = 0
    try {
      for (const inputPath of inputPaths) {
        const detectedType = detectMediaType(inputPath)
        const fileCrf = getPerFileCrf(inputPath)
        const fileDenoise = getPerFileDenoise(inputPath)

        if (detectedType === 'video') {
          try {
            const info = await probeMedia(inputPath)
            const output = await outputPathFor(inputPath, outputContainer)
            const audioKbps = parseInt(resolvedVideoAudioBitrate, 10)
            await enqueueVideo({
              input: inputPath,
              output,
              source_width: info.width ?? 0,
              source_height: info.height ?? 0,
              duration_us:
                info.duration !== null && info.duration > 0
                  ? Math.round(info.duration * 1_000_000)
                  : null,
              crf: fileCrf,
              preset,
              max_fps:
                maxFps === 'unlimited'
                  ? null
                  : Number.isFinite(parseInt(maxFps, 10))
                    ? parseInt(maxFps, 10)
                    : null,
              ten_bit: tenBit,
              visual_tuning: visualTuning,
              audio_enabled: audioEnabled,
              audio_bitrate_kbps: Number.isFinite(audioKbps) ? audioKbps : 192,
              compression_mode: compressionMode,
              target_size_bytes: resolvedTargetBytes,
              target_size_percent: resolvedTargetPercent,
              volume_gain_db: volumeGain,
              denoise_level: fileDenoise.enabled ? fileDenoise.level : null,
              resolution: resolution === 'original' ? null : resolution,
            })
            startedCount += 1
          } catch (error) {
            console.error(`Failed to start compression for ${inputPath}`, error)
            failed.push(inputPath)
          }
        } else {
          const fileAudioBitrate = getPerFileAudioBitrate(inputPath)
          try {
            await enqueueAudio({
              input: inputPath,
              output: audioOutputPath(inputPath),
              bitrate: fileAudioBitrate,
              keep_metadata: keepMetadata,
              volume_gain_db: volumeGain,
              denoise_level: fileDenoise.enabled ? fileDenoise.level : null,
            })
            startedCount += 1
          } catch (error) {
            console.error(`Failed to start compression for ${inputPath}`, error)
            failed.push(inputPath)
          }
        }
      }
    } finally {
      if (failed.length > 0) setFailedFiles(failed)
      setLoading(false)
    }
    return startedCount > 0
  }

  const handleAnalyzeQuality = async (): Promise<void> => {
    if (inputPaths.length === 0) return
    const firstFile = inputPaths[0]
    if (!firstFile) return

    setAnalyzingQuality(true)
    setQualityResult(null)
    try {
      const kind = detectMediaType(firstFile)
      if (isTauriRuntime()) {
        setQualityResult(await analyzeSettings(firstFile, kind))
      } else {
        const response = await api.post<QualityAnalysisResult>('/media/analyze-settings', {
          path: firstFile,
        })
        setQualityResult(response.data)
      }
    } catch (error) {
      console.error('Quality analysis failed', error)
    } finally {
      setAnalyzingQuality(false)
    }
  }

  const applyQualitySettings = (): void => {
    if (qualityResult?.status !== 'success') return
    const firstFile = inputPaths[0]
    if (!firstFile) return
    const mediaType = detectMediaType(firstFile)

    if (mediaType === 'audio') {
      if (qualityResult.recommended_bitrate) {
        setAudioBitrate(qualityResult.recommended_bitrate.toString())
      }
    } else {
      if (qualityResult.recommended_crf !== null) {
        setCrf(qualityResult.recommended_crf)
      }
    }

    if (qualityResult.recommend_denoise && qualityResult.denoise_level !== null) {
      setDenoiseEnabled(true)
      setDenoiseLevel(qualityResult.denoise_level)
    } else {
      setDenoiseEnabled(false)
    }

    if (
      qualityResult.recommended_volume_gain !== undefined &&
      qualityResult.recommended_volume_gain !== null
    ) {
      setVolumeMode('db')
      setVolumeValue(Math.round(qualityResult.recommended_volume_gain * 10) / 10)
    }

    setQualityResult(null)
  }

  const handleBatchAnalyze = async (): Promise<void> => {
    if (inputPaths.length === 0) return
    let targetPaths: string[]
    if (analysisMode === 'video') {
      targetPaths = inputPaths.filter((p) => detectMediaType(p) === 'video')
    } else if (analysisMode === 'audio') {
      targetPaths = inputPaths.filter((p) => detectMediaType(p) === 'audio')
    } else {
      targetPaths = [...inputPaths]
    }
    if (targetPaths.length === 0) return

    setBatchAnalyzing(true)
    setBatchAnalysisResults([])
    setBatchProgress({ current: 0, total: targetPaths.length })
    try {
      if (isTauriRuntime()) {
        const items: BatchAnalysisItem[] = []
        for (const [index, path] of targetPaths.entries()) {
          const kind = detectMediaType(path)
          try {
            items.push({ path, result: await analyzeSettings(path, kind) })
          } catch (error) {
            // One unreadable file must not empty the whole batch.
            items.push({
              path,
              result: {
                status: 'error',
                recommended_crf: kind === 'video' ? 25 : null,
                recommend_denoise: null,
                denoise_level: null,
                recommended_volume_gain: null,
                bpp: null,
                reason: `Analysis failed: ${error instanceof Error ? error.message : String(error)}`,
                path,
                media_type: kind,
                metadata: {},
              },
            })
          }
          setBatchProgress({ current: index + 1, total: targetPaths.length })
        }
        setBatchAnalysisResults(items)
      } else {
        const response = await api.post<QualityAnalysisResult[]>('/media/batch-analyze-settings', {
          paths: targetPaths,
          mode: analysisMode,
        })
        setBatchAnalysisResults(
          response.data.map((item) => ({
            path: item.path ?? '',
            result: item,
          })),
        )
      }
      setBatchProgress({ current: targetPaths.length, total: targetPaths.length })
    } catch (error) {
      console.error('Batch analysis failed', error)
    } finally {
      setBatchAnalyzing(false)
    }
  }

  const clearBatchAnalysis = (): void => {
    setBatchAnalysisResults([])
  }

  useImperativeHandle(ref, () => ({
    startCompression,
    getCurrentSettings: () => currentSettings,
    applyProfile,
    applyDefaults,
    getInputPaths: () => inputPaths,
    getLoading: () => loading,
  }))

  useEffect(() => {
    onStateChange?.({ inputPaths, loading, settings: currentSettings })
  }, [inputPaths, loading, currentSettings, onStateChange])

  useEffect(() => {
    if (analysisMode === 'none') {
      setBatchAnalysisResults([])
    }
  }, [analysisMode])

  useEffect(() => {
    setBatchAnalysisResults((prev) => prev.filter((r) => inputPaths.includes(r.path)))
  }, [inputPaths])

  return (
    <div className="view-container">
      <header className="view-header">
        <h1>{t('nav.video_audio')}</h1>
        <p>
          {t('video_settings.title')} / {t('audio_settings.title')}
        </p>
      </header>

      <section
        className={`card drop-zone ${isDragging ? 'dragging' : ''} ${dropSuccess ? 'drop-success' : ''}`}
        onDragOver={handleDragOver}
        onDragLeave={handleDragLeave}
        onDrop={handleDrop}
        role="button"
        tabIndex={0}
        aria-label={t('a11y.drop_zone_label')}
        onKeyDown={(e) => {
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault()
            handleKeyboardFileSelect()
          }
        }}
      >
        <h2>
          <Upload size={18} /> {t('file.select_multiple')}
        </h2>
        <div className="input-with-button">
          <input
            type="text"
            placeholder={t('file.browse_hint')}
            value={manualInput}
            onChange={(e) => {
              setManualInput(e.target.value)
            }}
            onKeyDown={(e) => {
              if (e.key === 'Enter') addManualPath()
            }}
            aria-label={t('file.browse_hint')}
          />
          <button
            className="secondary-button"
            onClick={() => void handleSelectFiles()}
            aria-label={t('file.select')}
          >
            <FileSearch size={18} />
          </button>
        </div>
        {inputPaths.length > 0 && (
          <div
            className="file-list"
            role="list"
            aria-label={t('file.selected_count', { count: inputPaths.length })}
          >
            {inputPaths.map((filePath, index) => {
              const analysis = batchAnalysisResults.find((r) => r.path === filePath)
              return (
                <div key={filePath} className="file-list-item" role="listitem">
                  <span className="file-list-path" title={filePath}>
                    {filePath.split(/[\\/]/).pop()}
                  </span>
                  {analysis?.result.status === 'success' && (
                    <span className="file-analysis-badge" title={analysis.result.reason}>
                      {analysis.result.media_type === 'audio'
                        ? t('quality_analysis.bitrate_label', {
                            value: analysis.result.recommended_bitrate,
                          })
                        : t('quality_analysis.crf_label', {
                            value: analysis.result.recommended_crf,
                          })}
                    </span>
                  )}
                  <button
                    className="file-remove-button"
                    onClick={() => {
                      removeFile(index)
                    }}
                    aria-label={`${t('file.remove')}: ${filePath.split(/[\\/]/).pop()}`}
                  >
                    <X size={14} />
                  </button>
                </div>
              )
            })}
          </div>
        )}
        <div className="file-list-actions">
          {inputPaths.length > 0 ? (
            <>
              <span className="file-count">
                {t('file.selected_count', { count: inputPaths.length })}
              </span>
              <button className="secondary-button btn-mini" onClick={clearFiles}>
                {t('file.clear_all')}
              </button>
            </>
          ) : (
            <span className="file-count text-muted">{t('file.no_files')}</span>
          )}
        </div>
        {failedFiles.length > 0 && (
          <div className="error-panel" role="alert">
            <p className="error-panel-title">
              {t('file.failed_count', { count: failedFiles.length })}
            </p>
            <ul className="error-panel-list">
              {failedFiles.map((f) => (
                <li key={f}>{f.split(/[\\/]/).pop()}</li>
              ))}
            </ul>
          </div>
        )}
        <div className="media-type-group" role="radiogroup" aria-label={t('nav.video_audio')}>
          <label className="media-type-radio">
            <input
              type="radio"
              name="media-type"
              checked={mediaType === 'video'}
              onChange={() => {
                setMediaType('video')
              }}
            />{' '}
            {t('nav.video')}
          </label>
          <label className="media-type-radio">
            <input
              type="radio"
              name="media-type"
              checked={mediaType === 'audio'}
              onChange={() => {
                setMediaType('audio')
              }}
            />{' '}
            {t('nav.audio')}
          </label>
        </div>
      </section>

      <section className="card">
        <h2>
          <Settings size={18} />{' '}
          {mediaType === 'video' ? t('video_settings.title') : t('audio_settings.title')}
        </h2>

        {mediaType === 'video' ? (
          <>
            <div className="section-title">{t('video_settings.video_section')}</div>
            {sourceSummary.length > 0 && (
              <div className="source-summary" role="status">
                <span className="source-summary-label">{t('video_settings.source_label')}</span>
                {sourceSummary.map((part) => (
                  <span key={part.kind} className="source-summary-figure">
                    {part.label}
                  </span>
                ))}
              </div>
            )}
            <div className="batch-optimize-header">
              <label htmlFor="analysis-mode" className="batch-optimize-toggle-label">
                {t('quality_analysis.mode_label')}
              </label>
              <Dropdown
                id="analysis-mode"
                value={analysisMode}
                onChange={(val) => {
                  const mode = val
                  if (mode === 'none' || mode === 'all' || mode === 'video' || mode === 'audio') {
                    setAnalysisMode(mode)
                  }
                }}
                ariaLabel={t('quality_analysis.mode_label')}
                options={[
                  { value: 'none', label: t('quality_analysis.mode_none') },
                  { value: 'all', label: t('quality_analysis.mode_all') },
                  { value: 'video', label: t('quality_analysis.mode_video') },
                  { value: 'audio', label: t('quality_analysis.mode_audio') },
                ]}
              />
              {isAnalysisActive && (
                <small className="batch-optimize-hint">
                  {analysisMode === 'all'
                    ? t('quality_analysis.mode_all_description')
                    : analysisMode === 'video'
                      ? t('quality_analysis.mode_video_description')
                      : t('quality_analysis.mode_audio_description')}
                </small>
              )}
            </div>
            <div className="action-row">
              {isAnalysisActive ? (
                <>
                  <button
                    className="secondary-button button-with-icon"
                    disabled={batchAnalyzing || inputPaths.length === 0}
                    onClick={() => void handleBatchAnalyze()}
                    aria-label={t('quality_analysis.batch_analyze')}
                  >
                    <Sparkles size={14} />
                    {batchAnalyzing
                      ? t('quality_analysis.batch_analyzing', {
                          current: batchProgress.current,
                          total: batchProgress.total,
                        })
                      : t('quality_analysis.batch_analyze')}
                  </button>
                  {batchAnalysisResults.length > 0 && (
                    <button
                      className="secondary-button button-with-icon"
                      onClick={clearBatchAnalysis}
                    >
                      {t('file.clear_all')}
                    </button>
                  )}
                </>
              ) : (
                <button
                  className="secondary-button button-with-icon"
                  disabled={analyzingQuality || inputPaths.length === 0}
                  onClick={() => void handleAnalyzeQuality()}
                  aria-label={t('quality_analysis.analyze')}
                >
                  <Sparkles size={14} />
                  {analyzingQuality
                    ? t('quality_analysis.analyzing')
                    : t('quality_analysis.analyze')}
                </button>
              )}
            </div>
            {isAnalysisActive && batchAnalysisResults.length > 0 && (
              <div className="batch-analysis-summary" role="status">
                <span>
                  {batchAnalysisResults.every((r) => r.result.status === 'success')
                    ? t('quality_analysis.batch_complete', {
                        count: batchAnalysisResults.length,
                      })
                    : t('quality_analysis.batch_partial', {
                        success: batchAnalysisResults.filter((r) => r.result.status === 'success')
                          .length,
                        failed: batchAnalysisResults.filter((r) => r.result.status === 'error')
                          .length,
                      })}
                </span>
              </div>
            )}
            {!isAnalysisActive && qualityResult && (
              <div
                className={`analysis-result ${qualityResult.status === 'error' ? 'error' : 'success'}`}
                role="alert"
              >
                <div className="analysis-result-title">{t('quality_analysis.result_title')}</div>
                <div className="analysis-result-grid">
                  <div>
                    <strong>{t('quality_analysis.recommended_crf')}:</strong>{' '}
                    {qualityResult.recommended_crf}
                  </div>
                  <div>
                    <strong>{t('quality_analysis.bpp')}:</strong> {qualityResult.bpp}
                  </div>
                  <div>
                    <strong>{t('quality_analysis.denoise_recommended')}:</strong>{' '}
                    {qualityResult.recommend_denoise
                      ? t('quality_analysis.yes')
                      : t('quality_analysis.no')}
                  </div>
                </div>
                <p className="analysis-result-reason">{qualityResult.reason}</p>
                {qualityResult.status === 'success' && (
                  <button className="primary-button btn-compact" onClick={applyQualitySettings}>
                    {t('quality_analysis.apply_settings')}
                  </button>
                )}
              </div>
            )}
            <div className="settings-grid">
              <div className="setting-item">
                <label htmlFor="compression-mode">{t('video_settings.compression_mode')}</label>
                <Dropdown
                  id="compression-mode"
                  value={compressionMode}
                  onChange={(val) => {
                    setCompressionMode(val === 'target_size' ? 'target_size' : 'crf')
                  }}
                  ariaLabel={t('video_settings.compression_mode')}
                  options={[
                    { value: 'crf', label: t('video_settings.mode_quality') },
                    { value: 'target_size', label: t('video_settings.mode_target_size') },
                  ]}
                />
              </div>
              {compressionMode === 'target_size' && (
                <div className="setting-item target-size-panel">
                  <label htmlFor="target-size-mode">{t('video_settings.target_size_mode')}</label>
                  <Dropdown
                    id="target-size-mode"
                    value={targetSizeMode}
                    onChange={(val) => {
                      setTargetSizeMode(val === 'absolute' ? 'absolute' : 'percent')
                    }}
                    ariaLabel={t('video_settings.target_size_mode')}
                    options={[
                      { value: 'percent', label: t('video_settings.target_size_percent') },
                      { value: 'absolute', label: t('video_settings.target_size_absolute') },
                    ]}
                  />
                  {targetSizeMode === 'absolute' ? (
                    <input
                      id="target-size-mb"
                      type="number"
                      min="1"
                      step="0.1"
                      value={targetSizeMb}
                      onChange={(e) => {
                        setTargetSizeMb(e.target.value)
                        setTargetSizeError(null)
                      }}
                      aria-label={t('video_settings.target_size_mb')}
                    />
                  ) : (
                    <>
                      <div className="target-size-percent-row">
                        <input
                          id="target-size-percent-slider"
                          type="range"
                          min={TARGET_SIZE_PERCENT_MIN}
                          max={TARGET_SIZE_PERCENT_MAX}
                          step="1"
                          value={sliderTargetPercent}
                          onChange={(e) => {
                            setTargetSizePercent(e.target.value)
                            setTargetSizeError(null)
                          }}
                          aria-label={`${t('video_settings.target_size_percent_label')}: ${sliderTargetPercent}`}
                        />
                        <div className="target-size-percent-input">
                          <input
                            id="target-size-percent-input"
                            type="number"
                            inputMode="numeric"
                            min={TARGET_SIZE_PERCENT_MIN}
                            max={TARGET_SIZE_PERCENT_MAX}
                            step="1"
                            value={targetSizePercent}
                            onChange={(e) => {
                              setTargetSizePercent(e.target.value)
                              setTargetSizeError(null)
                            }}
                            onBlur={commitTargetPercentInput}
                            aria-label={t('video_settings.target_size_percent_label')}
                            aria-describedby="target-size-percent-hint"
                          />
                          <span aria-hidden="true">%</span>
                        </div>
                      </div>
                      <small id="target-size-percent-hint">
                        {t('video_settings.target_size_percent_range')}
                      </small>
                    </>
                  )}
                  {sourceInfo?.size_bytes ? (
                    <>
                      <small>
                        {t('video_settings.source_size', {
                          size: formatMegabytes(sourceInfo.size_bytes),
                        })}
                      </small>
                      {videoFileCount > 1 && (
                        <small>{t('video_settings.target_size_estimate_first_file')}</small>
                      )}
                      <small>
                        {t('video_settings.target_size_estimate', {
                          size: formatMegabytes(
                            targetSizeMode === 'percent'
                              ? (sourceInfo.size_bytes * sliderTargetPercent) / 100
                              : (Number.parseFloat(targetSizeMb) || 0) * 1024 * 1024,
                          ),
                        })}
                      </small>
                    </>
                  ) : null}
                  {targetSizeError && (
                    <small className="setting-error" role="alert">
                      {targetSizeError}
                    </small>
                  )}
                  <small>{t('video_settings.two_pass_hint')}</small>
                </div>
              )}
              <div className="setting-item">
                <label htmlFor="crf-slider">
                  {t('video_settings.crf')}: {crf}
                </label>
                <input
                  id="crf-slider"
                  type="range"
                  min="0"
                  max="63"
                  value={crf}
                  disabled={disableCrf || compressionMode === 'target_size'}
                  onChange={(e) => {
                    setCrf(parseInt(e.target.value))
                  }}
                  aria-label={`${t('video_settings.crf')}: ${crf}`}
                />
                <small>
                  {compressionMode === 'target_size'
                    ? t('video_settings.crf_disabled_in_target_mode')
                    : t('video_settings.crf_range')}
                </small>
              </div>
              <div className="setting-item">
                <label htmlFor="preset-slider">
                  {t('video_settings.preset')}: {preset}
                </label>
                <input
                  id="preset-slider"
                  type="range"
                  min="0"
                  max="13"
                  value={preset}
                  onChange={(e) => {
                    setPreset(parseInt(e.target.value))
                  }}
                  aria-label={`${t('video_settings.preset')}: ${preset}`}
                />
                <small>{t('video_settings.preset_range')}</small>
              </div>
              <div className="setting-item">
                <label htmlFor="max-resolution">{t('video_settings.max_resolution')}</label>
                <Dropdown
                  id="max-resolution"
                  value={maxResolution}
                  onChange={(val) => {
                    setMaxResolution(val)
                  }}
                  ariaLabel={t('video_settings.max_resolution')}
                  options={[
                    { value: 'original', label: t('video_settings.resolution.original') },
                    { value: '3840x2160', label: t('video_settings.resolution.4k') },
                    { value: '1920x1080', label: t('video_settings.resolution.1080p') },
                    { value: '1280x720', label: t('video_settings.resolution.720p') },
                    { value: '854x480', label: t('video_settings.resolution.480p') },
                    { value: 'custom', label: t('video_settings.resolution.custom') },
                  ]}
                />
                {maxResolution === 'custom' && (
                  <div className="resolution-row">
                    <input
                      type="number"
                      placeholder={t('video_settings.custom_width_placeholder')}
                      value={customWidth}
                      onChange={(e) => {
                        setCustomWidth(e.target.value)
                      }}
                      aria-label={t('video_settings.custom_width')}
                    />
                    <input
                      type="number"
                      placeholder={t('video_settings.custom_height_placeholder')}
                      value={customHeight}
                      onChange={(e) => {
                        setCustomHeight(e.target.value)
                      }}
                      aria-label={t('video_settings.custom_height')}
                    />
                  </div>
                )}
              </div>
              <div className="setting-item">
                <label htmlFor="max-fps">{t('video_settings.max_fps')}</label>
                <Dropdown
                  editable
                  value={maxFps === 'unlimited' ? '' : maxFps}
                  onChange={(val) => {
                    setMaxFps(val || 'unlimited')
                  }}
                  sanitize={(val) => val.replace(/[^\d]/g, '')}
                  validate={(val) => val === '' || /^\d+$/.test(val)}
                  fallbackValue=""
                  placeholder={t('video_settings.fps_options.unlimited')}
                  ariaLabel={t('video_settings.max_fps')}
                  options={FPS_OPTIONS.map((fps) => ({
                    value: fps,
                    label: t('video_settings.fps_options.' + fps, fps + ' FPS'),
                  }))}
                />
              </div>
            </div>

            <div className="sub-section-title">{t('video_settings.quality_options')}</div>
            <div className="settings-grid">
              <div className="setting-item">
                <label htmlFor="visual-tuning">
                  <input
                    id="visual-tuning"
                    type="checkbox"
                    checked={visualTuning}
                    onChange={(e) => {
                      setVisualTuning(e.target.checked)
                    }}
                  />{' '}
                  {t('video_settings.visual_tuning')}
                </label>
                <small>{t('video_settings.visual_tuning_hint')}</small>
              </div>
              <div className="setting-item">
                <label htmlFor="ten-bit">
                  <input
                    id="ten-bit"
                    type="checkbox"
                    checked={tenBit}
                    onChange={(e) => {
                      setTenBit(e.target.checked)
                    }}
                  />{' '}
                  {t('video_settings.ten_bit')}
                </label>
                <small>{t('video_settings.ten_bit_hint')}</small>
              </div>
            </div>

            <div className="sub-section-title">{t('video_settings.output_section')}</div>
            <div className="settings-grid">
              <div className="setting-item">
                <label htmlFor="output-container">{t('video_settings.output_container')}</label>
                <Dropdown
                  id="output-container"
                  value={outputContainer}
                  onChange={(val) => {
                    if (isOutputContainer(val)) setOutputContainer(val)
                  }}
                  ariaLabel={t('video_settings.output_container')}
                  options={OUTPUT_CONTAINERS.map((container) => ({
                    value: container,
                    label: t(`video_settings.output_container_options.${container}`),
                  }))}
                />
                <small>{t('video_settings.output_container_hint')}</small>
              </div>
            </div>

            <div className="section-title">{t('video_settings.audio_section')}</div>
            <div className="settings-grid">
              <div className="setting-item">
                <label htmlFor="video-audio-bitrate">{t('video_settings.audio_bitrate')}</label>
                <Dropdown
                  editable
                  value={videoAudioBitrate}
                  onChange={setVideoAudioBitrate}
                  placeholder={t('video_settings.bitrate_placeholder')}
                  disabled={!audioEnabled}
                  ariaLabel={t('video_settings.audio_bitrate')}
                  validate={BITRATE_REGEX.test.bind(BITRATE_REGEX)}
                  fallbackValue="192"
                  options={AUDIO_BITRATE_OPTIONS.map((br) => ({ value: br, label: br }))}
                />
              </div>
              <div className="setting-item">
                <label htmlFor="disable-audio">
                  <input
                    id="disable-audio"
                    type="checkbox"
                    checked={!audioEnabled}
                    onChange={(e) => {
                      setAudioEnabled(!e.target.checked)
                    }}
                  />{' '}
                  {t('video_settings.disable_audio')}
                </label>
              </div>
            </div>
            <AudioSettingsSection
              t={t}
              volumeMode={volumeMode}
              setVolumeMode={setVolumeMode}
              volumeValue={volumeValue}
              setVolumeValue={setVolumeValue}
              denoiseEnabled={denoiseEnabled}
              setDenoiseEnabled={setDenoiseEnabled}
              denoiseLevel={denoiseLevel}
              setDenoiseLevel={setDenoiseLevel}
              disabled={!audioEnabled}
            />
          </>
        ) : (
          <>
            <div className="section-title">{t('audio_settings.audio_section')}</div>
            <div className="settings-grid">
              <div className="setting-item">
                <label htmlFor="audio-bitrate">{t('audio_settings.bitrate')}</label>
                <Dropdown
                  editable
                  value={audioBitrate}
                  onChange={setAudioBitrate}
                  placeholder={t('audio_settings.bitrate_placeholder')}
                  disabled={disableAudioSettings}
                  ariaLabel={t('audio_settings.bitrate')}
                  validate={BITRATE_REGEX.test.bind(BITRATE_REGEX)}
                  fallbackValue="192"
                  options={AUDIO_BITRATE_OPTIONS.map((br) => ({ value: br, label: br }))}
                />
              </div>
              <div className="setting-item">
                <label htmlFor="keep-metadata">
                  <input
                    id="keep-metadata"
                    type="checkbox"
                    checked={keepMetadata}
                    onChange={(e) => {
                      setKeepMetadata(e.target.checked)
                    }}
                  />{' '}
                  {t('audio_settings.keep_metadata')}
                </label>
              </div>
            </div>
            <AudioSettingsSection
              t={t}
              volumeMode={volumeMode}
              setVolumeMode={setVolumeMode}
              volumeValue={volumeValue}
              setVolumeValue={setVolumeValue}
              denoiseEnabled={denoiseEnabled}
              setDenoiseEnabled={setDenoiseEnabled}
              denoiseLevel={denoiseLevel}
              setDenoiseLevel={setDenoiseLevel}
            />
          </>
        )}
      </section>
    </div>
  )
})

MediaView.displayName = 'MediaView'

export default MediaView
