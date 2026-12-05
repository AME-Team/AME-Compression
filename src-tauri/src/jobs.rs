//! Native job execution for Phase 2.
//!
//! The queue, the lease and the deadline live in `ame-jobs`; this module only
//! turns a request into an `FFmpeg` process, forwards progress to the window and
//! starts one worker thread per allowed slot. The React frontend still talks to
//! the Flask backend until Phase 3, so these commands are the Rust path being
//! prepared, not a second live path.

use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use ame_core::bitrate::BitrateKbps;
use ame_ffmpeg::encode::command_from_args;
use ame_ffmpeg::{
    AudioOptions, CancelToken, EncodeExit, ProgressUpdate, VideoCommand, VolumeGain,
    build_audio_filter, parse_volume_gain, run_encode,
};
use ame_jobs::runner::{Encode, Job, ProgressSink, run_next};
use ame_jobs::{JobOutcome, Queue};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};

/// How long an idle worker waits before looking for work again.
const IDLE_POLL: Duration = Duration::from_millis(100);

/// One video encode as the frontend describes it.
#[derive(Debug, Clone, Deserialize)]
pub struct VideoJobRequest {
    /// Source file.
    pub input: PathBuf,
    /// Destination file; its extension decides the muxer.
    pub output: PathBuf,
    /// Probed source width.
    pub source_width: u32,
    /// Probed source height.
    pub source_height: u32,
    /// Probed duration in microseconds; `None` disables progress reporting.
    pub duration_us: Option<u64>,
    /// Constant rate factor.
    pub crf: u8,
    /// SVT-AV1 speed preset.
    pub preset: u8,
    /// Frame-rate ceiling.
    pub max_fps: Option<u32>,
    /// Encode to 10-bit.
    pub ten_bit: bool,
    /// Pass the SVT-AV1 perceptual tuning parameters.
    pub visual_tuning: bool,
    /// Keep an audio track.
    pub audio_enabled: bool,
    /// Audio bitrate in kbps.
    pub audio_bitrate_kbps: u32,
    /// `"crf"` or `"target_size"`; the latter switches to two passes.
    pub compression_mode: Option<String>,
    /// Absolute target size in bytes.
    pub target_size_bytes: Option<u64>,
    /// Target size as a percentage of the input.
    pub target_size_percent: Option<f64>,
    /// Volume setting exactly as the window sends it (`"auto"`, `"1.5"`, `"3dB"`).
    pub volume_gain_db: Option<String>,
    /// Denoise level in `0.0..=1.0`; `0.0` keeps the original audio.
    pub denoise_level: Option<f32>,
}

/// Emitted for every progress block the encoder reports.
#[derive(Debug, Clone, Serialize)]
pub struct JobProgress {
    /// The job the fraction belongs to.
    pub id: u64,
    /// Completion fraction in `0.0..=1.0`.
    pub fraction: f64,
}

/// Emitted once a job reaches a terminal state.
#[derive(Debug, Clone, Serialize)]
pub struct JobFinished {
    /// The job that finished.
    pub id: u64,
    /// `completed`, `cancelled` or `failed`.
    pub state: String,
    /// Failure detail, when the job failed.
    pub message: Option<String>,
}

/// One row of the job list the window renders.
#[derive(Debug, Clone, Serialize)]
pub struct JobView {
    /// Numeric id.
    pub id: u64,
    /// Input file name.
    pub label: String,
    /// `queued`, `running`, `completed`, `failed` or `cancelled`.
    pub state: String,
    /// Completion fraction, when the encoder reported one.
    pub progress: Option<f64>,
    /// Whether the user asked to stop a job that is still winding down.
    pub cancel_requested: bool,
    /// Failure detail, when the job failed.
    pub message: Option<String>,
}

/// Runs `FFmpeg` for one queued job.
#[derive(Debug)]
pub struct FfmpegEncoder {
    /// The encoder executable (bundled sidecar once Phase 4 lands).
    pub ffmpeg: PathBuf,
    /// Window handle used to stream progress events.
    pub app: AppHandle,
}

impl Encode for FfmpegEncoder {
    fn encode(&self, job: &Job, cancel: &CancelToken, progress: ProgressSink<'_>) -> JobOutcome {
        let Some(request) = job.payload.downcast_ref::<VideoJobRequest>() else {
            return JobOutcome::Failed("ジョブの内容を読み取れませんでした。".to_owned());
        };

        let gain = match request.volume_gain_db.as_deref().map(parse_volume_gain) {
            None => None,
            Some(None) => {
                return JobOutcome::Failed(
                    "音量の指定を読み取れませんでした。dB（例: 3dB）か乗数（例: 1.5）で指定してください。"
                        .to_owned(),
                );
            }
            Some(Some(VolumeGain::Auto)) => {
                return JobOutcome::Failed(
                    "音量の自動調整はまだ対応していません。dB か乗数を指定してください。"
                        .to_owned(),
                );
            }
            Some(Some(VolumeGain::Decibels(db) | VolumeGain::Multiplier(db))) => Some(db),
        };

        let mut command = VideoCommand::new(
            &self.ffmpeg,
            &request.input,
            &request.output,
            AudioOptions {
                enabled: request.audio_enabled,
                bitrate: BitrateKbps::from_kbps(request.audio_bitrate_kbps),
                filter: build_audio_filter(gain, request.denoise_level),
            },
        );
        command.crf = request.crf;
        command.preset = request.preset;
        command.max_fps = request.max_fps;
        command.ten_bit = request.ten_bit;
        command.visual_tuning = request.visual_tuning;

        let args = command.single_pass((request.source_width, request.source_height));
        let Some(process) = command_from_args(&args) else {
            return JobOutcome::Failed("FFmpeg の起動引数を組み立てられませんでした。".to_owned());
        };

        let id = job.id.value();
        let app = self.app.clone();
        let duration_us = request.duration_us;
        let mut sink = |update: ProgressUpdate| {
            // A container with no duration has no denominator: report nothing
            // rather than a fraction the UI cannot justify.
            if let Some(fraction) = duration_us.and_then(|total| update.fraction_of(total)) {
                // The queue records the value the job list renders; the event
                // carries the same value to the window.
                progress(fraction);
                let _sent = app.emit("job-progress", JobProgress { id, fraction });
            }
        };

        match run_encode(process, cancel, &mut sink) {
            Ok(outcome) => match outcome.exit {
                EncodeExit::Finished(Some(0)) => JobOutcome::Completed,
                EncodeExit::Cancelled => JobOutcome::Cancelled,
                EncodeExit::Finished(_code) => JobOutcome::Failed(format!(
                    "エンコードに失敗しました（{}）。",
                    last_meaningful_line(&outcome.log)
                )),
            },
            Err(error) => JobOutcome::Failed(error.to_string()),
        }
    }
}

/// Shared state for the worker threads.
#[derive(Debug)]
pub struct AppJobs {
    /// The queue every worker pulls from.
    queue: Arc<Queue>,
    /// The encoder the workers call.
    encoder: Arc<FfmpegEncoder>,
    /// Deadline for one encode; `None` runs without a limit.
    deadline: Option<Duration>,
    /// Why the workers could not be started, when that happened.
    startup_error: parking_lot::Mutex<Option<String>>,
    /// Handles of the running workers, so a new job can wake them.
    workers: parking_lot::Mutex<Vec<thread::JoinHandle<()>>>,
}

impl AppJobs {
    /// Creates the queue and the shared encoder.
    ///
    /// A `max_concurrent` of zero is raised to one by the queue itself, so the
    /// worker count below always matches what the queue will hand out.
    #[must_use]
    pub fn new(
        ffmpeg: PathBuf,
        app: AppHandle,
        max_concurrent: usize,
        deadline: Option<Duration>,
    ) -> Self {
        Self {
            queue: Arc::new(Queue::new(max_concurrent, 32)),
            encoder: Arc::new(FfmpegEncoder { ffmpeg, app }),
            deadline,
            startup_error: parking_lot::Mutex::new(None),
            workers: parking_lot::Mutex::new(Vec::new()),
        }
    }

    /// Starts the worker threads, one per allowed slot.
    pub fn start_workers(&self, max_concurrent: usize) {
        for _index in 0..max_concurrent.max(1) {
            let queue = Arc::clone(&self.queue);
            let encoder = Arc::clone(&self.encoder);
            let deadline = self.deadline;
            let app = self.encoder.app.clone();
            let spawned = thread::Builder::new()
                .name("ame-encode".to_owned())
                .spawn(move || worker_loop(&app, &queue, encoder.as_ref(), deadline));
            match spawned {
                Ok(handle) => self.workers.lock().push(handle),
                Err(error) => {
                    // Reported through `worker_error`, not as a job event: no job
                    // exists yet, and an `id: 0` event would refer to nothing.
                    *self.startup_error.lock() =
                        Some(format!("ワーカーを起動できませんでした（{error}）。"));
                }
            }
        }
    }

    /// Accepts a job and returns its numeric id.
    pub fn enqueue(&self, request: VideoJobRequest) -> u64 {
        let label = request.input.file_name().map_or_else(
            || "video".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        let id = self.queue.enqueue_with(label, Arc::new(request)).value();
        // A parked worker waits `IDLE_POLL` before looking again; waking it
        // here keeps a short job from idling for that long.
        for worker in self.workers.lock().iter() {
            worker.thread().unpark();
        }
        id
    }

    /// Asks the queue to cancel a job.
    pub fn cancel(&self, id: u64) -> bool {
        self.queue.cancel(ame_jobs::JobId::from_value(id))
    }

    /// Returns every job the history still holds, ready for the window.
    #[must_use]
    pub fn snapshots(&self) -> Vec<JobView> {
        self.queue
            .snapshots()
            .into_iter()
            .map(|job| JobView {
                id: job.id.value(),
                label: job.label,
                state: describe_state(&job.state),
                progress: job.progress,
                cancel_requested: job.cancel_requested,
                message: match &job.state {
                    ame_jobs::JobState::Queued
                    | ame_jobs::JobState::Running
                    | ame_jobs::JobState::Completed
                    | ame_jobs::JobState::Cancelled => None,
                    ame_jobs::JobState::Failed(reason) => Some(reason.clone()),
                },
            })
            .collect()
    }
}

/// Picks the most useful line of a failure log for the dialog.
///
/// `FFmpeg` ends with the reason and fills the rest with banner noise, so the
/// last non-empty line is the one worth showing; the full log stays available
/// to the caller for logs.
fn last_meaningful_line(log: &ame_ffmpeg::LogTail) -> String {
    log.joined()
        .lines()
        .rev()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("理由は不明です")
        .to_owned()
}

/// Renders a queue state as the string the window expects.
fn describe_state(state: &ame_jobs::JobState) -> String {
    match state {
        ame_jobs::JobState::Queued => "queued".to_owned(),
        ame_jobs::JobState::Running => "running".to_owned(),
        ame_jobs::JobState::Completed => "completed".to_owned(),
        ame_jobs::JobState::Failed(_reason) => "failed".to_owned(),
        ame_jobs::JobState::Cancelled => "cancelled".to_owned(),
    }
}

/// Pulls jobs until the queue is empty, then waits for more.
fn worker_loop(app: &AppHandle, queue: &Queue, encoder: &dyn Encode, deadline: Option<Duration>) {
    loop {
        match run_next(queue, encoder, deadline) {
            Some((id, outcome)) => {
                let _sent = app.emit("job-finished", describe(id, &outcome));
            }
            None => thread::park_timeout(IDLE_POLL),
        }
    }
}

/// Renders an outcome as the event the window expects.
fn describe(id: ame_jobs::JobId, outcome: &JobOutcome) -> JobFinished {
    let (state, message) = match outcome {
        JobOutcome::Completed => ("completed".to_owned(), None),
        JobOutcome::Cancelled => ("cancelled".to_owned(), None),
        JobOutcome::Failed(reason) => ("failed".to_owned(), Some(reason.clone())),
    };
    JobFinished {
        id: id.value(),
        state,
        message,
    }
}

/// Queues one video encode.
///
/// # Errors
///
/// Returns a user-facing message when the request cannot be queued.
#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri injects commands by value"
)]
pub fn enqueue_video(state: State<'_, AppJobs>, request: VideoJobRequest) -> Result<u64, String> {
    Ok(state.enqueue(request))
}

/// Cancels a queued or running job.
///
/// # Errors
///
/// Returns a user-facing message when the state cannot be read.
#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri injects commands by value"
)]
pub fn cancel_job(state: State<'_, AppJobs>, id: u64) -> Result<bool, String> {
    Ok(state.cancel(id))
}

/// Returns why the workers could not be started, if they could not.
///
/// # Errors
///
/// Returns a user-facing message when the state cannot be read.
#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri injects commands by value"
)]
pub fn worker_error(state: State<'_, AppJobs>) -> Result<Option<String>, String> {
    Ok(state.startup_error.lock().clone())
}

/// Lists the jobs the queue still remembers.
///
/// # Errors
///
/// Returns a user-facing message when the state cannot be read.
#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri injects commands by value"
)]
pub fn list_jobs(state: State<'_, AppJobs>) -> Result<Vec<JobView>, String> {
    Ok(state.snapshots())
}
