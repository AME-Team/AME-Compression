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
    AudioCommand, AudioOptions, CancelToken, EncodeExit, PartialOutput, ProgressUpdate,
    VideoCommand, VolumeGain, build_audio_filter, parse_volume_gain, run_encode,
};
use ame_jobs::runner::{Encode, Job, ProgressSink, run_next};
use ame_jobs::{JobOutcome, Queue};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};

/// The window's compression-mode string for a target-size encode.
const COMPRESSION_MODE_TARGET_SIZE: &str = "target_size";

/// How long an idle worker waits before looking for work again.
const IDLE_POLL: Duration = Duration::from_millis(100);

/// How often the shutdown wait re-checks whether a worker still encodes.
const SHUTDOWN_STEP: Duration = Duration::from_millis(20);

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
    /// Resolution ceiling as the window sends it (`"720p"` or `"1600x900"`).
    pub resolution: Option<String>,
}

/// One audio encode as the frontend describes it.
#[derive(Debug, Clone, Deserialize)]
pub struct AudioJobRequest {
    /// Source file.
    pub input: PathBuf,
    /// Destination `.mp3`.
    pub output: PathBuf,
    /// Bitrate as the window sends it; `None` means the Python default.
    pub bitrate: Option<String>,
    /// Keep the source metadata; the Python model defaults to true.
    pub keep_metadata: Option<bool>,
    /// Volume setting exactly as the window sends it.
    pub volume_gain_db: Option<String>,
    /// Denoise level in `0.0..=1.0`.
    pub denoise_level: Option<f32>,
}

/// Runs `FFmpeg` for one queued audio job.
#[derive(Debug)]
pub struct Mp3Encoder {
    /// The encoder executable.
    pub ffmpeg: PathBuf,
    /// Where progress and completion events go.
    pub events: Arc<dyn JobEvents>,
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

/// Where an encoder sends what it learns about a job.
///
/// The window is only one possible listener: tests substitute a recorder, so
/// the encoders never need a `Runtime`.
pub trait JobEvents: Send + Sync + std::fmt::Debug {
    /// Reports how far an encode has come, as a fraction in `0.0..=1.0`.
    fn progress(&self, payload: JobProgress);
    /// Reports that a job reached a terminal state.
    fn finished(&self, payload: JobFinished);
}

impl<R: tauri::Runtime> JobEvents for AppHandle<R> {
    fn progress(&self, payload: JobProgress) {
        let _sent = self.emit("job-progress", payload);
    }

    fn finished(&self, payload: JobFinished) {
        let _sent = self.emit("job-finished", payload);
    }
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
    /// Size of the produced file, once it exists.
    pub output_bytes: Option<u64>,
    /// Whether a requested target size was met.
    pub target_size_achieved: Option<bool>,
    /// `video` or `audio`, matching the window's `JobType`.
    pub kind: String,
}

/// The filter maps the level onto `afftdn`'s noise floor as `0.0..=1.0 * 97`,
/// so anything outside that range is a caller mistake worth naming rather than
/// letting `FFmpeg` fail with `Result too large`.
fn validate_denoise_level(level: Option<f32>) -> Result<(), String> {
    match level {
        Some(value) if !(0.0..=1.0).contains(&value) => {
            Err("ノイズ除去の強さは 0〜1 で指定してください。".to_owned())
        }
        _ => Ok(()),
    }
}

/// Turns the window's volume setting into decibels, or explains why not.
///
/// `"auto"` measures the file the way `volumedetect` does and applies the
/// recommended gain; when the measurement fails the encode continues without
/// one, which is what the Python tree does.
fn resolve_gain(raw: Option<&str>, input: &std::path::Path) -> Result<Option<f32>, String> {
    match raw.map(parse_volume_gain) {
        None => Ok(None),
        Some(None) => Err(
            "音量の指定を読み取れませんでした。dB（例: 3dB）か乗数（例: 1.5）で指定してください。"
                .to_owned(),
        ),
        Some(Some(VolumeGain::Auto)) => Ok(measure_gain(input)),
        Some(Some(VolumeGain::Decibels(db) | VolumeGain::Multiplier(db))) => Ok(Some(db)),
    }
}

/// Runs `volumedetect` and returns the recommended gain, if it can be read.
fn measure_gain(input: &std::path::Path) -> Option<f32> {
    let levels = crate::probe::measure_levels(input)?;
    Some(gain_from_levels(levels))
}

/// Turns a `volumedetect` result into the gain the encode applies.
#[expect(
    clippy::as_conversions,
    clippy::cast_possible_truncation,
    reason = "a volume gain is a small number of decibels, far inside f32"
)]
fn gain_from_levels(levels: ame_ffmpeg::VolumeLevels) -> f32 {
    ame_core::volume::recommended_gain(levels.mean_db, levels.max_db) as f32
}

/// Frees the output name this job reserved, on every exit path.
struct OutputReservation(PathBuf);

impl Drop for OutputReservation {
    fn drop(&mut self) {
        crate::probe::release_output_path(&self.0);
    }
}

/// Runs `FFmpeg` for one queued job.
#[derive(Debug)]
pub struct FfmpegEncoder {
    /// The encoder executable (bundled sidecar once Phase 4 lands).
    pub ffmpeg: PathBuf,
    /// Where progress and completion events go.
    pub events: Arc<dyn JobEvents>,
    /// Output size and target outcome, keyed by job id.
    pub results: Arc<parking_lot::Mutex<std::collections::HashMap<u64, JobResult>>>,
    /// `video` or `audio` per job; pruned together with `results`.
    pub kinds: Arc<parking_lot::Mutex<std::collections::HashMap<u64, String>>>,
}

/// What the encoder learned about a finished job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobResult {
    /// Size of the produced file, in bytes.
    pub output_bytes: u64,
    /// Whether the file stayed within a requested target.
    pub target_size_achieved: Option<bool>,
}

impl FfmpegEncoder {
    /// Turns a size target into a bitrate budget, when one was requested.
    ///
    /// # Errors
    ///
    /// Returns a user-facing message when the target cannot be honoured.
    fn bitrate_plan(
        request: &VideoJobRequest,
    ) -> Result<Option<ame_core::target::TargetBitratePlan>, String> {
        // Python switches on the mode alone; a stray target size with
        // `"crf"` must not silently change the path.
        if request.compression_mode.as_deref() != Some(COMPRESSION_MODE_TARGET_SIZE) {
            return Ok(None);
        }
        let input_size = std::fs::metadata(&request.input)
            .map_err(|error| format!("入力ファイルの大きさを取得できませんでした（{error}）。"))?
            .len();
        let duration = request
            .duration_us
            .map(|micros| Duration::from_micros(micros).as_secs_f64());
        let audio = format!("{}k", request.audio_bitrate_kbps);
        ame_core::target::resolve_target_bitrate(
            input_size,
            duration,
            Some(&audio),
            ame_core::target::SizeTarget::from_parts(
                request.target_size_bytes,
                request.target_size_percent,
            ),
            request.audio_enabled,
        )
        .map(Some)
        .map_err(|error| error.to_string())
    }

    /// Runs an audio job; the queue and the workers are shared with video.
    fn encode_audio(
        &self,
        job: &Job,
        cancel: &CancelToken,
        _progress: ProgressSink<'_>,
    ) -> JobOutcome {
        let Some(request) = job.payload.downcast_ref::<AudioJobRequest>() else {
            return JobOutcome::Failed("ジョブの内容を読み取れませんでした。".to_owned());
        };
        let gain = match resolve_gain(request.volume_gain_db.as_deref(), &request.input) {
            Ok(gain) => gain,
            Err(message) => return JobOutcome::Failed(message),
        };
        if let Err(message) = validate_denoise_level(request.denoise_level) {
            return JobOutcome::Failed(message);
        }
        // Python rewrites the extension to `.mp3` whatever the caller passed.
        let output = request.output.with_extension("mp3");
        let mut command = AudioCommand::new(
            &self.ffmpeg,
            &request.input,
            &output,
            request.bitrate.clone().unwrap_or_else(|| "192k".to_owned()),
        );
        command.keep_metadata = request.keep_metadata.unwrap_or(true);
        command.filter = build_audio_filter(gain, request.denoise_level);

        let args = command.args();
        let Some(process) = command_from_args(&args) else {
            return JobOutcome::Failed("FFmpeg の起動引数を組み立てられませんでした。".to_owned());
        };
        log::info!("job {}: ffmpeg {}", job.id.value(), command_line(&args));
        // Armed right before the write: a cancelled or failed MP3 encode must
        // not leave a truncated file under the name the window expected.
        let mut partial = PartialOutput::new(&output);
        partial.arm();
        let result = run_encode(process, cancel, &mut |_update: ProgressUpdate| {});
        if let Ok(ref outcome) = result {
            log::info!(
                "job {}: ffmpeg {}",
                job.id.value(),
                exit_label(outcome.exit)
            );
        }
        match result {
            Ok(outcome) => match outcome.exit {
                EncodeExit::Finished(Some(0)) => {
                    partial.keep();
                    self.record_result(job.id.value(), &output, None);
                    JobOutcome::Completed
                }
                EncodeExit::Cancelled => JobOutcome::Cancelled,
                EncodeExit::Finished(_code) => JobOutcome::Failed(format!(
                    "エンコードに失敗しました（{}）。",
                    last_meaningful_line(&outcome.log)
                )),
            },
            Err(error) => JobOutcome::Failed(error.to_string()),
        }
    }

    /// Records the produced size, and whether it stayed within the target.
    fn record_result(&self, id: u64, output: &PathBuf, target: Option<u64>) {
        let Ok(metadata) = std::fs::metadata(output) else {
            return;
        };
        let _previous = self
            .results
            .lock()
            .insert(id, result_for(metadata.len(), target));
        self.prune_results();
    }

    /// Keeps the result map bounded, mirroring the queue's history limit.
    fn prune_results(&self) {
        const KEEP: usize = 32;
        // One guard at a time: the ids to drop come from `results`, and `kinds`
        // drops exactly those, so the two maps cannot drift apart.
        let dropped = prune_oldest(&mut self.results.lock(), KEEP);
        if dropped.is_empty() {
            return;
        }
        let mut kinds = self.kinds.lock();
        for id in dropped {
            let _removed = kinds.remove(&id);
        }
    }
}

impl Encode for FfmpegEncoder {
    #[expect(
        clippy::too_many_lines,
        reason = "the single-pass and two-pass paths share the progress contract"
    )]
    fn encode(&self, job: &Job, cancel: &CancelToken, progress: ProgressSink<'_>) -> JobOutcome {
        let Some(request) = job.payload.downcast_ref::<VideoJobRequest>() else {
            return self.encode_audio(job, cancel, progress);
        };

        // Every early return below frees the name the window reserved.
        let _reservation = OutputReservation(request.output.clone());

        let gain = match resolve_gain(request.volume_gain_db.as_deref(), &request.input) {
            Ok(gain) => gain,
            Err(message) => return JobOutcome::Failed(message),
        };
        if let Err(message) = validate_denoise_level(request.denoise_level) {
            return JobOutcome::Failed(message);
        }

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
        command.resolution_limit = request
            .resolution
            .as_deref()
            .and_then(ame_core::resolution::parse_resolution);

        let id = job.id.value();
        let duration_us = request.duration_us;
        let source = (request.source_width, request.source_height);

        let plan = match Self::bitrate_plan(request) {
            Ok(plan) => plan,
            Err(message) => return JobOutcome::Failed(message),
        };

        // One closure drives every pass; `base`/`span` put pass 1 in the first
        // half of the bar and pass 2 in the second. It arms the partial-output
        // cleanup for whichever pass actually writes the file.
        let mut partial = PartialOutput::new(&request.output);
        let mut run = |args: &[std::ffi::OsString],
                       base: f64,
                       span: f64|
         -> Result<ame_ffmpeg::EncodeOutcome, String> {
            let Some(process) = command_from_args(args) else {
                return Err("FFmpeg の起動引数を組み立てられませんでした。".to_owned());
            };
            log::info!("job {id}: ffmpeg {}", command_line(args));
            partial.arm();
            let mut sink = |update: ProgressUpdate| {
                // A container with no duration has no denominator: report
                // nothing rather than a fraction the UI cannot justify.
                if let Some(fraction) = duration_us.and_then(|total| update.fraction_of(total)) {
                    let value = fraction.mul_add(span, base);
                    // The queue records what the list renders; the event
                    // carries the same value to the window.
                    progress(value);
                    self.events.progress(JobProgress {
                        id,
                        fraction: value,
                    });
                }
            };
            let result = run_encode(process, cancel, &mut sink);
            if let Ok(ref outcome) = result {
                log::info!("job {id}: ffmpeg {}", exit_label(outcome.exit));
            }
            result.map_err(|error| error.to_string())
        };

        let outcome = if let Some(budget) = plan {
            let pass_log = PassLog::new(&request.output);
            let (pass1, pass2) = command.two_pass(
                source,
                BitrateKbps::from_kbps(budget.video_kbps),
                pass_log.path(),
            );
            let first = match run(&pass1, 0.0, 0.5) {
                Ok(outcome) => outcome,
                Err(message) => return JobOutcome::Failed(message),
            };
            match first.exit {
                EncodeExit::Cancelled => return JobOutcome::Cancelled,
                EncodeExit::Finished(Some(0)) => {}
                EncodeExit::Finished(_) => {
                    return JobOutcome::Failed(format!(
                        "1 パス目の解析に失敗しました（{}）。",
                        last_meaningful_line(&first.log)
                    ));
                }
            }
            match run(&pass2, 0.5, 0.5) {
                Ok(outcome) => outcome,
                Err(message) => return JobOutcome::Failed(message),
            }
        } else {
            let args = command.single_pass(source);
            match run(&args, 0.0, 1.0) {
                Ok(outcome) => outcome,
                Err(message) => return JobOutcome::Failed(message),
            }
        };

        match outcome.exit {
            EncodeExit::Finished(Some(0)) => {
                partial.keep();
                self.record_result(id, &request.output, plan.map(|budget| budget.target_bytes));
                JobOutcome::Completed
            }
            EncodeExit::Cancelled => JobOutcome::Cancelled,
            EncodeExit::Finished(_code) => JobOutcome::Failed(format!(
                "エンコードに失敗しました（{}）。",
                last_meaningful_line(&outcome.log)
            )),
        }
    }
}

/// Statistics file prefix for one two-pass encode.
///
/// Lives in the temporary directory and deletes itself, so a failed or
/// cancelled pass leaves nothing behind in the user's output folder.
struct PassLog {
    /// Path used as the `-passlogfile` argument.
    path: PathBuf,
}

impl PassLog {
    /// Reserves a unique prefix under the system temporary directory.
    fn new(output: &std::path::Path) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let stem = output.file_stem().map_or_else(
            || "encode".to_owned(),
            |stem| stem.to_string_lossy().into_owned(),
        );
        let unique = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut path = std::env::temp_dir();
        path.push(format!("{stem}-{}-{unique}", std::process::id()));
        Self { path }
    }

    /// The prefix to hand to `FFmpeg`.
    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

impl Drop for PassLog {
    fn drop(&mut self) {
        for suffix in ["-0.log", "-0.log.mbtree"] {
            let mut path = self.path.as_os_str().to_owned();
            path.push(suffix);
            drop(std::fs::remove_file(PathBuf::from(path)));
        }
    }
}

/// Operator settings that shape the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JobSettings {
    /// How many encodes may run at once.
    pub max_concurrent: usize,
    /// Deadline for one encode; `None` runs without a limit.
    pub deadline: Option<Duration>,
}

impl Default for JobSettings {
    /// Matches what the Flask tree does today: one encode at a time and no
    /// timeout. The keys below are how an operator opts into more.
    fn default() -> Self {
        Self {
            max_concurrent: 1,
            deadline: None,
        }
    }
}

impl JobSettings {
    /// Reads the keys this layer understands from the existing settings file.
    ///
    /// A missing file, unreadable file, malformed JSON or missing key all fall
    /// back to the default: settings must never stop the window from opening.
    #[must_use]
    pub fn load(path: &std::path::Path) -> Self {
        let defaults = Self::default();
        let Ok(text) = std::fs::read_to_string(path) else {
            return defaults;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            return defaults;
        };
        let max_concurrent = value
            .get("max_concurrent")
            .and_then(serde_json::Value::as_u64)
            .and_then(|slots| usize::try_from(slots).ok())
            .filter(|slots| *slots > 0)
            .unwrap_or(defaults.max_concurrent);
        // `0` means "no deadline", the same as leaving the key out.
        let deadline = match value
            .get("encode_timeout_hours")
            .and_then(serde_json::Value::as_u64)
        {
            None => defaults.deadline,
            Some(0) => None,
            Some(hours) => hours.checked_mul(3_600).map(Duration::from_secs),
        };
        Self {
            max_concurrent,
            deadline,
        }
    }

    /// Where the Flask tree keeps `settings.json` on this platform.
    #[must_use]
    pub fn default_path() -> Option<PathBuf> {
        let appdata = std::env::var_os("APPDATA").map(PathBuf::from);
        let home = std::env::var_os("HOME").map(PathBuf::from);
        settings_path(appdata, home)
    }
}

/// Shared state for the worker threads.
#[expect(
    missing_debug_implementations,
    reason = "the state is owned by Tauri and never printed"
)]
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
    /// Output sizes, shared with the encoder.
    results: Arc<parking_lot::Mutex<std::collections::HashMap<u64, JobResult>>>,
    /// `video` or `audio` per job, for the merged window list.
    kinds: Arc<parking_lot::Mutex<std::collections::HashMap<u64, String>>>,
}

impl AppJobs {
    /// Creates the queue and the shared encoder.
    ///
    /// A `max_concurrent` of zero is raised to one by the queue itself, so the
    /// worker count below always matches what the queue will hand out.
    #[must_use]
    pub fn new(
        ffmpeg: PathBuf,
        events: Arc<dyn JobEvents>,
        max_concurrent: usize,
        deadline: Option<Duration>,
    ) -> Self {
        let results = Arc::new(parking_lot::Mutex::new(std::collections::HashMap::new()));
        let kinds = Arc::new(parking_lot::Mutex::new(std::collections::HashMap::new()));
        Self {
            queue: Arc::new(Queue::new(max_concurrent, 32)),
            encoder: Arc::new(FfmpegEncoder {
                ffmpeg,
                events,
                results: Arc::clone(&results),
                kinds: Arc::clone(&kinds),
            }),
            results,
            kinds,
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
            let events = Arc::clone(&self.encoder.events);
            let spawned = thread::Builder::new()
                .name("ame-encode".to_owned())
                .spawn(move || worker_loop(events.as_ref(), &queue, encoder.as_ref(), deadline));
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
        log::info!("job {id} queued: video");
        let _previous = self.kinds.lock().insert(id, "video".to_owned());
        // A parked worker waits `IDLE_POLL` before looking again; waking it
        // here keeps a short job from idling for that long.
        for worker in self.workers.lock().iter() {
            worker.thread().unpark();
        }
        id
    }

    /// Accepts an audio job and returns its numeric id.
    pub fn enqueue_audio(&self, request: AudioJobRequest) -> u64 {
        let label = request.input.file_name().map_or_else(
            || "audio".to_owned(),
            |name| name.to_string_lossy().into_owned(),
        );
        let id = self.queue.enqueue_with(label, Arc::new(request)).value();
        log::info!("job {id} queued: audio");
        let _previous = self.kinds.lock().insert(id, "audio".to_owned());
        for worker in self.workers.lock().iter() {
            worker.thread().unpark();
        }
        id
    }

    /// Asks the queue to cancel a job.
    pub fn cancel(&self, id: u64) -> bool {
        self.queue.cancel(ame_jobs::JobId::from_value(id))
    }

    /// Cancels every job that has not finished, for an app shutdown.
    ///
    /// Returns how many jobs were active: a non-zero count means a worker may
    /// still be holding an `FFmpeg` child, so the caller waits with
    /// [`AppJobs::wait_idle`] before letting the process exit. Exiting without
    /// this leaves the encoder running with no parent to reap it (#400).
    pub fn shutdown(&self) -> usize {
        self.queue.cancel_active()
    }

    /// Waits until no worker is encoding, or `limit` elapses.
    ///
    /// Returns `true` when the queue drained in time. The wait is a park rather
    /// than a sleep because the workspace lints forbid `std::thread::sleep`.
    #[must_use]
    pub fn wait_idle(&self, limit: Duration) -> bool {
        let started = std::time::Instant::now();
        while self.queue.running() > 0 {
            if started.elapsed() >= limit {
                return false;
            }
            thread::park_timeout(SHUTDOWN_STEP);
        }
        true
    }

    /// Returns every job the history still holds, ready for the window.
    #[must_use]
    pub fn snapshots(&self) -> Vec<JobView> {
        self.queue
            .snapshots()
            .into_iter()
            .map(|job| {
                // Each map is locked once per job: two `lock()` calls inside one
                // struct literal would keep the first guard alive while the
                // second waits on the same mutex, hanging the command thread.
                let id = job.id.value();
                let kind = self
                    .kinds
                    .lock()
                    .get(&id)
                    .cloned()
                    .unwrap_or_else(|| "video".to_owned());
                let stored = self.results.lock().get(&id).map(|entry| JobResult {
                    output_bytes: entry.output_bytes,
                    target_size_achieved: entry.target_size_achieved,
                });
                JobView {
                    id,
                    label: job.label,
                    state: describe_state(&job.state),
                    progress: job.progress,
                    cancel_requested: job.cancel_requested,
                    kind,
                    output_bytes: stored.as_ref().map(|entry| entry.output_bytes),
                    target_size_achieved: stored
                        .as_ref()
                        .and_then(|entry| entry.target_size_achieved),
                    message: match &job.state {
                        ame_jobs::JobState::Queued
                        | ame_jobs::JobState::Running
                        | ame_jobs::JobState::Completed
                        | ame_jobs::JobState::Cancelled => None,
                        ame_jobs::JobState::Failed(reason) => Some(reason.clone()),
                    },
                }
            })
            .collect()
    }
}

/// Picks the most useful line of a failure log for the dialog.
///
/// `FFmpeg` ends with the reason and fills the rest with banner noise, so the
/// last non-empty line is the one worth showing; the full log stays available
/// to the caller for logs.
/// Packs the finished file's size and whether it met the requested target.
fn result_for(output_bytes: u64, target: Option<u64>) -> JobResult {
    JobResult {
        output_bytes,
        // A file exactly at the limit counts as within it.
        target_size_achieved: target.map(|limit| output_bytes <= limit),
    }
}

/// Drops the lowest-numbered entries until at most `keep` remain and returns
/// the ids it removed, so a second map can drop the same ones.
fn prune_oldest<T>(entries: &mut std::collections::HashMap<u64, T>, keep: usize) -> Vec<u64> {
    let mut dropped = Vec::new();
    while entries.len() > keep {
        let Some(oldest) = entries.keys().min().copied() else {
            break;
        };
        let _removed = entries.remove(&oldest);
        dropped.push(oldest);
    }
    dropped
}

/// `%APPDATA%\AmeCompression\settings.json`, or `~/.config/...` without it.
fn settings_path(appdata: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    let base = appdata.or_else(|| home.map(|base| base.join(".config")))?;
    Some(base.join("AmeCompression").join("settings.json"))
}

/// The last line of the encoder log that says something, for the failure card.
/// Renders an argument vector the way it would be typed, for the log.
///
/// The log is meant to be attachable to a bug report, so the encoder command is
/// written verbatim rather than summarised (#402).
fn command_line(args: &[std::ffi::OsString]) -> String {
    args.iter()
        .map(|arg| arg.to_string_lossy())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Renders how the encoder ended, for the log.
fn exit_label(exit: ame_ffmpeg::EncodeExit) -> String {
    match exit {
        ame_ffmpeg::EncodeExit::Finished(Some(code)) => format!("exit {code}"),
        ame_ffmpeg::EncodeExit::Finished(None) => "exit without a status".to_owned(),
        ame_ffmpeg::EncodeExit::Cancelled => "cancelled".to_owned(),
    }
}

/// Picks the line of an FFmpeg log that explains a failure.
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
fn worker_loop(
    events: &dyn JobEvents,
    queue: &Queue,
    encoder: &dyn Encode,
    deadline: Option<Duration>,
) {
    loop {
        match tick(queue, encoder, deadline) {
            Some(payload) => {
                events.finished(payload);
            }
            None => thread::park_timeout(IDLE_POLL),
        }
    }
}

/// Runs one job if the queue has one, rendered as the event to emit.
///
/// `None` means every slot is busy or the line is empty, which is the worker
/// loop's cue to sleep.
fn tick(queue: &Queue, encoder: &dyn Encode, deadline: Option<Duration>) -> Option<JobFinished> {
    run_next(queue, encoder, deadline).map(|(id, outcome)| describe(id, &outcome))
}

/// Renders an outcome as the event the window expects.
fn describe(id: ame_jobs::JobId, outcome: &JobOutcome) -> JobFinished {
    let (state, message) = match outcome {
        JobOutcome::Completed => ("completed".to_owned(), None),
        JobOutcome::Cancelled => ("cancelled".to_owned(), None),
        JobOutcome::Failed(reason) => ("failed".to_owned(), Some(reason.clone())),
    };
    log::info!(
        "job {}: {state}{}",
        id.value(),
        message
            .as_deref()
            .map_or_else(String::new, |why| format!(" — {why}"))
    );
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

/// Queues an audio encode in the native path.
///
/// # Errors
///
/// Returns a user-facing message when the state cannot be read.
#[tauri::command]
#[expect(
    clippy::needless_pass_by_value,
    reason = "Tauri injects commands by value"
)]
pub fn enqueue_audio(state: State<'_, AppJobs>, request: AudioJobRequest) -> Result<u64, String> {
    Ok(state.enqueue_audio(request))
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

#[cfg(test)]
mod command_tests {
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    use tauri::test::{MockRuntime, mock_builder, mock_context, noop_assets};
    use tauri::{App, Listener, Manager, State};

    use super::{
        AppJobs, AudioJobRequest, JobEvents, JobFinished, JobProgress, VideoJobRequest, cancel_job,
        enqueue_audio, enqueue_video, list_jobs, worker_error,
    };

    /// Accepts events so the state can be built without a real window.
    #[derive(Debug)]
    struct SilentEvents;

    impl JobEvents for SilentEvents {
        fn progress(&self, _payload: JobProgress) {}

        fn finished(&self, _payload: JobFinished) {}
    }

    /// A mock app with the queue managed and no worker threads started.
    fn app_with_jobs() -> App<MockRuntime> {
        let app = mock_builder()
            .build(mock_context(noop_assets()))
            .expect("the mock app builds");
        let managed = app.manage(AppJobs::new(
            PathBuf::from("ffmpeg"),
            Arc::new(SilentEvents),
            1,
            None,
        ));
        assert!(managed, "the state is managed once");
        app
    }

    fn video_request() -> VideoJobRequest {
        VideoJobRequest {
            input: PathBuf::from("clip.mp4"),
            output: PathBuf::from("out.mkv"),
            source_width: 640,
            source_height: 480,
            duration_us: None,
            crf: 30,
            preset: 6,
            max_fps: None,
            ten_bit: false,
            visual_tuning: false,
            audio_enabled: true,
            audio_bitrate_kbps: 192,
            compression_mode: None,
            target_size_bytes: None,
            target_size_percent: None,
            volume_gain_db: None,
            denoise_level: None,
            resolution: None,
        }
    }

    fn audio_request() -> AudioJobRequest {
        AudioJobRequest {
            input: PathBuf::from("tone.m4a"),
            output: PathBuf::from("tone.mp3"),
            bitrate: None,
            keep_metadata: None,
            volume_gain_db: None,
            denoise_level: None,
        }
    }

    #[test]
    fn the_video_commands_reach_the_queue() {
        let app = app_with_jobs();

        let id = enqueue_video(app.state::<AppJobs>(), video_request()).expect("queued");
        let jobs = list_jobs(app.state::<AppJobs>()).expect("listed");

        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].id, id);
        assert_eq!(jobs[0].label, "clip.mp4");
        assert_eq!(jobs[0].kind, "video");
        assert_eq!(
            worker_error(app.state::<AppJobs>()).expect("readable"),
            None
        );

        let state: State<'_, AppJobs> = app.state::<AppJobs>();
        assert!(cancel_job(state, id).expect("cancelled"));
    }

    #[test]
    fn the_window_handle_forwards_both_events() {
        let app = mock_builder()
            .build(mock_context(noop_assets()))
            .expect("the mock app builds");
        let finished = Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
        let progress = Arc::new(parking_lot::Mutex::new(Vec::<String>::new()));
        let finished_sink = Arc::clone(&finished);
        let progress_sink = Arc::clone(&progress);
        let _finished_id = app.listen("job-finished", move |event| {
            finished_sink.lock().push(event.payload().to_owned());
        });
        let _progress_id = app.listen("job-progress", move |event| {
            progress_sink.lock().push(event.payload().to_owned());
        });
        let handle = app.handle().clone();

        JobEvents::finished(
            &handle,
            JobFinished {
                id: 7,
                state: "completed".to_owned(),
                message: None,
            },
        );
        JobEvents::progress(
            &handle,
            JobProgress {
                id: 7,
                fraction: 0.25,
            },
        );

        let finished_payloads = finished.lock().clone();
        assert_eq!(finished_payloads.len(), 1);
        assert!(finished_payloads[0].contains("\"id\":7"));
        assert!(finished_payloads[0].contains("completed"));
        let progress_payloads = progress.lock().clone();
        assert_eq!(progress_payloads.len(), 1);
        assert!(progress_payloads[0].contains("0.25"));
    }

    #[test]
    fn a_started_worker_reports_the_job_it_ran() {
        // The production wiring: the handle itself is the listener, and the
        // binary below does not exist, so the encode fails fast and still has to
        // come back through `start_workers` -> `worker_loop` -> `finished`.
        let app = mock_builder()
            .build(mock_context(noop_assets()))
            .expect("the mock app builds");
        let handle = app.handle().clone();
        let managed = app.manage(AppJobs::new(
            PathBuf::from("ffmpeg-that-does-not-exist"),
            Arc::new(handle),
            1,
            None,
        ));
        assert!(managed, "the state is managed once");
        // A channel replaces polling: `thread::sleep` is on the gate's
        // disallowed list, and `recv_timeout` waits on the event instead.
        let (sender, receiver) = std::sync::mpsc::channel::<String>();
        let _listener = app.listen("job-finished", move |event| {
            let _sent = sender.send(event.payload().to_owned());
        });

        let id = enqueue_video(app.state::<AppJobs>(), video_request()).expect("queued");
        app.state::<AppJobs>().start_workers(1);

        let payload = receiver
            .recv_timeout(Duration::from_secs(5))
            .expect("the worker reports the job it ran");
        assert!(payload.contains(&format!("\"id\":{id}")));
        assert!(payload.contains("failed"), "{payload}");
        assert!(receiver.try_recv().is_err(), "one event per job");
    }

    #[test]
    fn an_unknown_id_cannot_be_cancelled() {
        let app = app_with_jobs();

        assert!(!app.state::<AppJobs>().cancel(4_242));
        assert_eq!(cancel_job(app.state::<AppJobs>(), 4_242), Ok(false));
    }

    #[test]
    fn shutdown_cancels_every_unfinished_job() {
        let app = app_with_jobs();
        let jobs = app.state::<AppJobs>();
        let _first = jobs.enqueue(video_request());
        let _second = jobs.enqueue_audio(audio_request());

        assert_eq!(jobs.shutdown(), 2, "both jobs were still active");
        assert_eq!(jobs.shutdown(), 0, "a second call finds nothing to stop");
    }

    #[test]
    fn waiting_for_idle_returns_once_the_last_slot_is_free() {
        let app = app_with_jobs();
        let jobs = app.state::<AppJobs>();
        let _id = jobs.enqueue(video_request());
        // Hold the only slot the way a worker does while `FFmpeg` runs.
        let lease = jobs.queue.claim().expect("the slot is free");

        assert!(
            !jobs.wait_idle(Duration::from_millis(50)),
            "a held slot must time the wait out"
        );

        assert!(lease.complete(ame_jobs::JobOutcome::Completed));
        assert!(
            jobs.wait_idle(Duration::from_millis(50)),
            "the wait ends when the worker hands the slot back"
        );
    }

    #[test]
    fn a_startup_failure_is_reported_to_the_window() {
        let app = app_with_jobs();
        *app.state::<AppJobs>().startup_error.lock() = Some("workers could not start".to_owned());

        assert_eq!(
            worker_error(app.state::<AppJobs>()),
            Ok(Some("workers could not start".to_owned()))
        );
    }

    #[test]
    fn the_audio_command_records_its_kind() {
        let app = app_with_jobs();

        let id = enqueue_audio(app.state::<AppJobs>(), audio_request()).expect("queued");
        let jobs = list_jobs(app.state::<AppJobs>()).expect("listed");

        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].id, id);
        assert_eq!(jobs[0].label, "tone.m4a");
        assert_eq!(jobs[0].kind, "audio");
    }
}

#[cfg(test)]
mod encoder_tests {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::Arc;

    use super::{FfmpegEncoder, JobEvents, JobFinished, JobProgress, JobResult};

    /// Accepts events so an encoder can be built without a window.
    #[derive(Debug)]
    struct SilentEvents;

    impl JobEvents for SilentEvents {
        fn progress(&self, _payload: JobProgress) {}

        fn finished(&self, _payload: JobFinished) {}
    }

    /// A path that no other test in this process will use.
    fn temp_path(name: &str) -> PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!("ame-{name}-{}", std::process::id()));
        path
    }

    fn encoder() -> FfmpegEncoder {
        FfmpegEncoder {
            ffmpeg: PathBuf::from("ffmpeg"),
            events: Arc::new(SilentEvents),
            results: Arc::new(parking_lot::Mutex::new(HashMap::new())),
            kinds: Arc::new(parking_lot::Mutex::new(HashMap::new())),
        }
    }

    #[test]
    fn a_finished_file_is_recorded_with_its_size() {
        let path = temp_path("recorded.mkv");
        std::fs::write(&path, vec![0_u8; 1_234]).expect("the fixture is written");
        let encoder = encoder();

        encoder.record_result(3, &path, Some(1_300));

        let stored = encoder.results.lock().get(&3).copied();
        assert_eq!(
            stored,
            Some(JobResult {
                output_bytes: 1_234,
                target_size_achieved: Some(true),
            })
        );
        let _removed = std::fs::remove_file(&path);
    }

    #[test]
    fn the_history_keeps_only_the_newest_entries() {
        let path = temp_path("pruned.mkv");
        std::fs::write(&path, vec![0_u8; 16]).expect("the fixture is written");
        let encoder = encoder();
        for id in 0..40 {
            let _previous = encoder.kinds.lock().insert(id, "video".to_owned());
        }

        for id in 0..40 {
            encoder.record_result(id, &path, None);
        }

        let results = encoder.results.lock();
        let kinds = encoder.kinds.lock();
        assert_eq!(results.len(), 32);
        assert_eq!(kinds.len(), 32);
        assert_eq!(results.keys().min().copied(), Some(8));
        assert_eq!(kinds.keys().min().copied(), Some(8));
        let _removed = std::fs::remove_file(&path);
    }

    #[test]
    fn a_missing_output_records_nothing() {
        let encoder = encoder();
        let missing = Path::new("no-such-output.mkv");

        encoder.record_result(4, &missing.to_path_buf(), None);

        assert_eq!(encoder.results.lock().len(), 0);
    }
}

#[cfg(test)]
mod job_helpers_tests {
    use std::collections::HashMap;
    use std::path::PathBuf;

    use super::{
        COMPRESSION_MODE_TARGET_SIZE, FfmpegEncoder, JobSettings, OutputReservation, PassLog,
        VideoJobRequest, describe, describe_state, gain_from_levels, last_meaningful_line,
        measure_gain, prune_oldest, resolve_gain, result_for, settings_path, tick,
    };

    /// A request with every field set to something harmless.
    fn video_request(input: &std::path::Path) -> VideoJobRequest {
        VideoJobRequest {
            input: input.to_path_buf(),
            output: PathBuf::from("out.mkv"),
            source_width: 640,
            source_height: 480,
            duration_us: None,
            crf: 30,
            preset: 6,
            max_fps: None,
            ten_bit: false,
            visual_tuning: false,
            audio_enabled: true,
            audio_bitrate_kbps: 192,
            compression_mode: None,
            target_size_bytes: None,
            target_size_percent: None,
            volume_gain_db: None,
            denoise_level: None,
            resolution: None,
        }
    }

    /// Answers every job with the outcome it was built with.
    struct FakeEncode(ame_jobs::JobOutcome);

    impl ame_jobs::runner::Encode for FakeEncode {
        fn encode(
            &self,
            _job: &ame_jobs::runner::Job,
            _cancel: &ame_ffmpeg::CancelToken,
            _progress: ame_jobs::runner::ProgressSink<'_>,
        ) -> ame_jobs::JobOutcome {
            self.0.clone()
        }
    }

    #[test]
    fn a_volume_setting_becomes_the_gain_to_apply() {
        let missing = std::path::Path::new("no-such-input.mp4");

        assert_eq!(resolve_gain(None, missing), Ok(None));
        assert_eq!(resolve_gain(Some("3dB"), missing), Ok(Some(3.0)));
        assert_eq!(resolve_gain(Some("1.5"), missing), Ok(Some(3.5)));
        // Unreadable settings are named, not ignored.
        let error = resolve_gain(Some("abc"), missing).expect_err("rejected");
        assert!(error.contains("音量の指定を読み取れませんでした。"));
        // `auto` on a file that cannot be measured leaves the audio alone.
        assert_eq!(resolve_gain(Some("auto"), missing), Ok(None));
        assert!(measure_gain(missing).is_none());
    }

    #[test]
    fn the_levels_become_the_gain_the_encode_applies() {
        let levels = ame_ffmpeg::VolumeLevels {
            mean_db: -30.0,
            max_db: -12.0,
        };

        assert!((gain_from_levels(levels) - 11.0).abs() < f32::EPSILON);
    }

    #[test]
    fn the_default_settings_path_ends_with_the_settings_file() {
        let path = JobSettings::default_path().expect("a home is known");

        assert!(path.ends_with(std::path::Path::new("AmeCompression/settings.json")));
    }

    #[test]
    fn a_pass_log_removes_both_statistics_files() {
        let log = PassLog::new(std::path::Path::new("out.mkv"));
        let base = log.path().to_owned();
        let stats = ["-0.log", "-0.log.mbtree"].map(|suffix| {
            let mut path = base.as_os_str().to_owned();
            path.push(suffix);
            PathBuf::from(path)
        });
        for path in &stats {
            std::fs::write(path, b"x").expect("the fixture is written");
        }

        drop(log);

        for path in &stats {
            assert!(!path.exists(), "{} should be gone", path.display());
        }
    }

    #[test]
    fn a_reservation_hands_its_name_back() {
        let dir = std::env::temp_dir().join(format!("ame-names-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("the fixture directory exists");
        let fixture = dir.join("clip.mkv");
        std::fs::write(&fixture, b"x").expect("the fixture is written");
        let input = fixture.to_string_lossy().into_owned();

        let first =
            crate::probe::output_path_for(input.clone(), "mkv".to_owned()).expect("a name is free");
        let taken = crate::probe::output_path_for(input.clone(), "mkv".to_owned())
            .expect("a second name is free");
        assert_ne!(first, taken, "the reserved name is skipped");

        drop(OutputReservation(PathBuf::from(&first)));

        let again = crate::probe::output_path_for(input, "mkv".to_owned()).expect("a name is free");
        assert_eq!(again, first, "the released name is reused");
        let _removed = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_a_target_size_request_gets_a_bitrate_plan() {
        let missing = PathBuf::from("no-such-input.mp4");
        let mut request = video_request(&missing);
        request.compression_mode = Some("crf".to_owned());
        request.target_size_bytes = Some(1_000_000);

        assert!(matches!(FfmpegEncoder::bitrate_plan(&request), Ok(None)));

        request.compression_mode = Some(COMPRESSION_MODE_TARGET_SIZE.to_owned());
        // The input does not exist, so planning has to report why.
        assert!(FfmpegEncoder::bitrate_plan(&request).is_err());
    }

    #[test]
    fn a_tick_renders_the_job_it_ran() {
        use std::sync::Arc;

        let queue = ame_jobs::Queue::new(1, 0);
        let id = queue.enqueue_with("clip.mp4", Arc::new(()));

        let payload = tick(
            &queue,
            &FakeEncode(ame_jobs::JobOutcome::Failed("disk full".to_owned())),
            None,
        )
        .expect("the queued job runs");

        assert_eq!(payload.id, id.value());
        assert_eq!(payload.state, "failed");
        assert_eq!(payload.message.as_deref(), Some("disk full"));

        let idle = tick(&queue, &FakeEncode(ame_jobs::JobOutcome::Completed), None);
        assert!(idle.is_none());
    }

    #[test]
    fn the_recorded_result_says_whether_the_target_was_met() {
        let hit = result_for(1_000, Some(1_000));
        assert_eq!(hit.output_bytes, 1_000);
        assert_eq!(hit.target_size_achieved, Some(true));

        let missed = result_for(1_001, Some(1_000));
        assert_eq!(missed.target_size_achieved, Some(false));

        let open_ended = result_for(1_000, None);
        assert_eq!(open_ended.target_size_achieved, None);
    }

    #[test]
    fn a_finished_job_event_carries_the_state_the_window_switches_on() {
        let id = ame_jobs::JobId::from_value(7);
        let completed = describe(id, &super::JobOutcome::Completed);
        assert_eq!((completed.id, completed.state.as_str()), (7, "completed"));
        assert_eq!(completed.message, None);

        let cancelled = describe(id, &super::JobOutcome::Cancelled);
        assert_eq!(cancelled.state, "cancelled");
        assert_eq!(cancelled.message, None);

        let failed = describe(id, &super::JobOutcome::Failed("disk full".to_owned()));
        assert_eq!(failed.state, "failed");
        assert_eq!(failed.message.as_deref(), Some("disk full"));
    }

    #[test]
    fn every_queue_state_maps_to_the_name_the_window_expects() {
        assert_eq!(describe_state(&ame_jobs::JobState::Queued), "queued");
        assert_eq!(describe_state(&ame_jobs::JobState::Running), "running");
        assert_eq!(describe_state(&ame_jobs::JobState::Completed), "completed");
        assert_eq!(
            describe_state(&ame_jobs::JobState::Failed("boom".to_owned())),
            "failed"
        );
        assert_eq!(describe_state(&ame_jobs::JobState::Cancelled), "cancelled");
    }

    #[test]
    fn pruning_keeps_the_newest_entries() {
        let mut entries: HashMap<u64, u8> = (0..40).map(|id| (id, 0)).collect();

        let dropped = prune_oldest(&mut entries, 32);

        assert_eq!(dropped, (0..8).collect::<Vec<u64>>());
        assert_eq!(entries.len(), 32);
        assert_eq!(entries.keys().min().copied(), Some(8));
        assert_eq!(entries.keys().max().copied(), Some(39));
    }

    #[test]
    fn pruning_leaves_a_short_map_alone() {
        let mut entries: HashMap<u64, u8> = (0..32).map(|id| (id, 0)).collect();

        assert_eq!(prune_oldest(&mut entries, 32).len(), 0);
        assert_eq!(entries.len(), 32);
        let mut empty: HashMap<u64, u8> = HashMap::new();
        assert_eq!(prune_oldest(&mut empty, 0).len(), 0);
        assert_eq!(empty.len(), 0);
    }

    #[test]
    fn the_failure_reason_is_the_last_line_with_content() {
        let mut log = ame_ffmpeg::LogTail::new(16);
        log.push("frame= 10");
        log.push("Error opening output files: Invalid argument");
        log.push("   ");
        log.push("");

        assert_eq!(
            last_meaningful_line(&log),
            "Error opening output files: Invalid argument"
        );

        let empty = ame_ffmpeg::LogTail::new(4);
        assert_eq!(last_meaningful_line(&empty), "理由は不明です");
    }

    #[test]
    fn settings_land_under_appdata_when_it_exists() {
        let path = settings_path(Some(PathBuf::from(r"C:\Users\a\AppData\Roaming")), None);

        assert_eq!(
            path,
            Some(PathBuf::from(
                r"C:\Users\a\AppData\Roaming\AmeCompression\settings.json"
            ))
        );
    }

    #[test]
    fn settings_fall_back_to_the_config_directory() {
        let path = settings_path(None, Some(PathBuf::from("/home/a")));

        assert_eq!(
            path,
            Some(PathBuf::from(
                "/home/a/.config/AmeCompression/settings.json"
            ))
        );
        assert_eq!(settings_path(None, None), None);
    }
}

#[cfg(test)]
mod denoise_tests {
    use super::validate_denoise_level;

    #[test]
    fn a_level_inside_the_range_is_accepted() {
        assert!(validate_denoise_level(None).is_ok());
        assert!(validate_denoise_level(Some(0.0)).is_ok());
        assert!(validate_denoise_level(Some(0.5)).is_ok());
        assert!(validate_denoise_level(Some(1.0)).is_ok());
    }

    #[test]
    fn a_level_outside_the_range_names_the_setting() {
        for level in [12.0, -1.0, 1.5, f32::NAN] {
            let error = validate_denoise_level(Some(level)).expect_err("rejected");
            assert_eq!(error, "ノイズ除去の強さは 0〜1 で指定してください。");
        }
    }
}

#[cfg(test)]
mod settings_tests {
    use super::JobSettings;
    use std::time::Duration;

    /// Unique path per call: `cargo test` runs these in one process on several
    /// threads, so a PID-only name lets one test read another's fixture.
    fn unique_path() -> std::path::PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let mut path = std::env::temp_dir();
        path.push(format!(
            "ame-settings-{}-{}.json",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        path
    }

    fn load(text: &str) -> JobSettings {
        let path = unique_path();
        std::fs::write(&path, text).expect("the fixture is written");
        let settings = JobSettings::load(&path);
        let _removed = std::fs::remove_file(&path);
        settings
    }

    #[test]
    fn a_missing_file_keeps_the_python_defaults() {
        let mut path = unique_path();
        path.set_file_name("ame-settings-missing.json");
        let settings = JobSettings::load(&path);
        assert_eq!(settings.max_concurrent, 1);
        assert_eq!(settings.deadline, None);
    }

    #[test]
    fn both_keys_are_read() {
        let settings = load(r#"{"max_concurrent": 3, "encode_timeout_hours": 2}"#);
        assert_eq!(settings.max_concurrent, 3);
        assert_eq!(settings.deadline, Some(Duration::from_hours(2)));
    }

    #[test]
    fn a_zero_timeout_means_no_deadline() {
        let settings = load(r#"{"max_concurrent": 1, "encode_timeout_hours": 0}"#);
        assert_eq!(settings.deadline, None);
    }

    #[test]
    fn broken_json_falls_back_to_the_defaults() {
        let settings = load("{ not json");
        assert_eq!(settings.max_concurrent, 1);
        assert_eq!(settings.deadline, None);
    }

    #[test]
    fn a_zero_slot_count_is_ignored() {
        let settings = load(r#"{"max_concurrent": 0}"#);
        assert_eq!(settings.max_concurrent, 1);
    }
}
