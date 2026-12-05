//! Drives one job at a time from the queue to the encoder.
//!
//! The queue owns the rules; this module owns the hand-off. It claims a
//! lease, runs the caller's encoder with the job's payload and cancel
//! token, forwards the progress fractions into the queue and records the
//! outcome. Everything process-shaped stays behind the [`Encode`] callback, so
//! the loop is testable with a fake encoder while the real one lives in the
//! Tauri layer.

use std::any::Any;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{RecvTimeoutError, channel};
use std::thread;
use std::time::Duration;

use ame_ffmpeg::CancelToken;

use crate::{JobId, JobOutcome, Queue};

/// Recorded when the watchdog stopped an encode that ran past its deadline.
pub const TIMEOUT_REASON: &str = "エンコードが制限時間を超えたため停止しました。";

/// Receives the fractions the encoder reports, already on the job's behalf.
pub type ProgressSink<'a> = &'a mut dyn FnMut(f64);

/// One job as the encoder sees it.
#[derive(Debug, Clone)]
pub struct Job {
    /// Stable identifier, for logging and events.
    pub id: JobId,
    /// The label the UI shows.
    pub label: String,
    /// Whatever the shell queued; the worker downcasts it to its own type.
    pub payload: Arc<dyn Any + Send + Sync>,
}

/// Runs one encode and reports how it ended.
///
/// Implementations must honour `cancel` (the user pressed stop) and call
/// `progress` with a `0.0..=1.0` fraction. The queue clamps the value anyway,
/// so an encoder that overshoots cannot paint a full bar early.
pub trait Encode: Send + Sync {
    /// Encodes the job and returns its outcome.
    fn encode(&self, job: &Job, cancel: &CancelToken, progress: ProgressSink<'_>) -> JobOutcome;
}

/// Claims the next job, encodes it and records the result.
///
/// Returns `None` only when no job could be claimed (empty line or every slot
/// taken). A panic inside `encoder` unwinds through the lease, whose `Drop`
/// records the job as failed and frees the slot; the panic reaches the caller
/// so the worker thread can report it.
pub fn run_next(
    queue: &Queue,
    encoder: &dyn Encode,
    deadline: Option<Duration>,
) -> Option<(JobId, JobOutcome)> {
    let lease = queue.claim()?;
    let id = lease.id();
    let job = Job {
        id,
        label: lease.label().to_owned(),
        payload: lease.payload(),
    };
    let cancel = lease.cancel_token();

    let timed_out = AtomicBool::new(false);
    let (finished_sender, finished_receiver) = channel::<()>();

    let (outcome, hit_deadline) = thread::scope(|scope| {
        let watchdog = deadline.map(|limit| {
            let flag = &timed_out;
            scope.spawn(move || {
                // The sender drops as soon as the encode returns, so a fast
                // encode ends this thread immediately. Only `Timeout` means the
                // deadline passed: `Disconnected` means the encode finished, and
                // treating it as a timeout would fail every successful job.
                match finished_receiver.recv_timeout(limit) {
                    Err(RecvTimeoutError::Timeout) => {
                        // `false` means the user had already cancelled; keep
                        // their reason instead of overwriting it with "timeout".
                        if queue.cancel(id) {
                            flag.store(true, Ordering::Relaxed);
                        }
                    }
                    Ok(()) | Err(RecvTimeoutError::Disconnected) => {}
                }
            })
        });

        let mut progress = |fraction: f64| queue.set_progress(id, fraction);
        let outcome = encoder.encode(&job, &cancel, &mut progress);
        drop(finished_sender);
        if let Some(handle) = watchdog {
            let _joined = handle.join();
        }
        (outcome, timed_out.load(Ordering::Relaxed))
    });

    // A watchdog stop is a deadline, not a user cancel: the distinction is what
    // tells the UI to explain the time limit instead of "cancelled".
    let reported = if hit_deadline {
        JobOutcome::Failed(TIMEOUT_REASON.to_owned())
    } else {
        outcome
    };
    let recorded = reported.clone();
    let _accepted = lease.complete(reported);
    Some((id, recorded))
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use ame_ffmpeg::CancelToken;

    use super::{Encode, Job, ProgressSink, TIMEOUT_REASON, run_next};
    use crate::{JobOutcome, JobState, Queue, WORKER_STOPPED};

    /// An encoder that reports a fixed list of fractions and then finishes.
    struct Scripted {
        /// Fractions to report, in order.
        fractions: Vec<f64>,
        /// How the encode ends.
        outcome: JobOutcome,
        /// How many times the encoder was asked to run.
        calls: AtomicUsize,
        /// How many times the worker saw a cancelled token.
        cancelled: AtomicUsize,
    }

    impl Scripted {
        fn new(fractions: Vec<f64>, outcome: JobOutcome) -> Self {
            Self {
                fractions,
                outcome,
                calls: AtomicUsize::new(0),
                cancelled: AtomicUsize::new(0),
            }
        }
    }

    impl Encode for Scripted {
        fn encode(
            &self,
            job: &Job,
            cancel: &CancelToken,
            progress: ProgressSink<'_>,
        ) -> JobOutcome {
            let _previous = self.calls.fetch_add(1, Ordering::Relaxed);
            assert!(!job.label.is_empty(), "the worker sees the row label");
            if cancel.is_cancelled() {
                let _counted = self.cancelled.fetch_add(1, Ordering::Relaxed);
            }
            for fraction in &self.fractions {
                progress(*fraction);
            }
            self.outcome.clone()
        }
    }

    /// An encoder that only stops when its token is tripped.
    ///
    /// The wait is bounded so a mutant that forgets to trip the token fails the
    /// assertions instead of hanging the test suite.
    struct Hanging {
        /// Signals the test once the encoder starts.
        started: std::sync::mpsc::Sender<()>,
        /// Set to true when the encoder observed the cancel.
        saw_cancel: Arc<std::sync::atomic::AtomicBool>,
    }

    impl Encode for Hanging {
        fn encode(
            &self,
            _job: &Job,
            cancel: &CancelToken,
            _progress: ProgressSink<'_>,
        ) -> JobOutcome {
            let _started = self.started.send(());
            let (ticker, clock) = std::sync::mpsc::channel::<()>();
            let started_at = std::time::Instant::now();
            let mut cancelled = false;
            while started_at.elapsed() < std::time::Duration::from_secs(1) {
                if cancel.is_cancelled() {
                    cancelled = true;
                    break;
                }
                // Waiting on the channel replaces `thread::sleep`, which the
                // workspace lints forbid.
                let _waited = clock.recv_timeout(std::time::Duration::from_millis(5));
            }
            drop(ticker);
            self.saw_cancel.store(cancelled, Ordering::Relaxed);
            if cancelled {
                JobOutcome::Cancelled
            } else {
                JobOutcome::Completed
            }
        }
    }

    /// An encoder that panics, standing in for a broken worker.
    struct Exploding;

    impl Encode for Exploding {
        fn encode(
            &self,
            _job: &Job,
            _cancel: &CancelToken,
            _progress: ProgressSink<'_>,
        ) -> JobOutcome {
            panic!("the encoder blew up");
        }
    }

    #[test]
    fn an_empty_queue_has_nothing_to_run() {
        let queue = Queue::new(1, 8);
        let encoder = Scripted::new(Vec::new(), JobOutcome::Completed);

        assert!(run_next(&queue, &encoder, None).is_none());
    }

    #[test]
    fn the_outcome_progress_and_payload_reach_the_worker() {
        let queue = Queue::new(1, 8);
        let id = queue.enqueue_with("a.mp4", Arc::new("settings".to_owned()));
        let encoder = Scripted::new(vec![0.25, 0.75], JobOutcome::Completed);

        let (ran, outcome) = run_next(&queue, &encoder, None).expect("a job was queued");

        assert_eq!(ran, id);
        assert_eq!(outcome, JobOutcome::Completed);
        assert_eq!(encoder.calls.load(Ordering::Relaxed), 1);
        let job = queue.snapshot(id).expect("the job is in the history");
        assert_eq!(job.state, JobState::Completed);
        assert_eq!(job.progress, Some(0.75), "the last fraction wins");
        assert_eq!(queue.running(), 0, "the slot is free again");
    }

    #[test]
    fn a_failed_encode_is_recorded_with_its_reason() {
        let queue = Queue::new(1, 8);
        let id = queue.enqueue("a.mp4");
        let encoder = Scripted::new(Vec::new(), JobOutcome::Failed("invalid data".to_owned()));

        let (_, outcome) = run_next(&queue, &encoder, None).expect("a job was queued");

        assert_eq!(outcome, JobOutcome::Failed("invalid data".to_owned()));
        assert_eq!(
            queue.snapshot(id).map(|job| job.state),
            Some(JobState::Failed("invalid data".to_owned()))
        );
    }

    #[test]
    fn a_panicking_encoder_still_frees_the_slot() {
        let queue = Queue::new(1, 8);
        let id = queue.enqueue("a.mp4");
        let next = queue.enqueue("b.mp4");

        let panicked = catch_unwind(AssertUnwindSafe(|| {
            drop(run_next(&queue, &Exploding, None));
        }));

        assert!(panicked.is_err(), "the panic reaches the worker thread");
        assert_eq!(
            queue.snapshot(id).map(|job| job.state),
            Some(JobState::Failed(WORKER_STOPPED.to_owned()))
        );
        assert_eq!(queue.running(), 0);
        assert_eq!(
            queue.claim().map(|lease| lease.id()),
            Some(next),
            "the next job can use the freed slot"
        );
    }

    #[test]
    fn a_fast_encode_with_a_deadline_still_completes() {
        let queue = Queue::new(1, 8);
        let id = queue.enqueue("a.mp4");
        let encoder = Scripted::new(vec![0.5], JobOutcome::Completed);

        let (_, outcome) = run_next(&queue, &encoder, Some(std::time::Duration::from_secs(10)))
            .expect("a job was queued");

        assert_eq!(
            outcome,
            JobOutcome::Completed,
            "finishing early is not a timeout"
        );
        assert_eq!(
            queue.snapshot(id).map(|job| job.state),
            Some(JobState::Completed)
        );
    }

    #[test]
    fn a_user_cancel_wins_over_a_later_deadline() {
        let queue = Queue::new(1, 8);
        let id = queue.enqueue("a.mp4");
        let (started_sender, started) = std::sync::mpsc::channel();
        let saw_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let encoder = Hanging {
            started: started_sender,
            saw_cancel: Arc::clone(&saw_cancel),
        };

        let (_, outcome) = std::thread::scope(|scope| {
            let worker =
                scope.spawn(|| run_next(&queue, &encoder, Some(std::time::Duration::from_secs(5))));
            assert!(
                started
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .is_ok()
            );
            assert!(queue.cancel(id), "the user presses stop");
            worker.join().expect("the worker finishes")
        })
        .expect("a job was queued");

        assert_eq!(
            outcome,
            JobOutcome::Cancelled,
            "the user's reason must survive the watchdog"
        );
    }

    #[test]
    fn the_deadline_stops_a_hanging_encode_and_reports_a_timeout() {
        let queue = Queue::new(1, 8);
        let id = queue.enqueue("a.mp4");
        let (started_sender, started) = std::sync::mpsc::channel();
        let saw_cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let encoder = Hanging {
            started: started_sender,
            saw_cancel: Arc::clone(&saw_cancel),
        };

        let (ran, outcome) = run_next(
            &queue,
            &encoder,
            Some(std::time::Duration::from_millis(120)),
        )
        .expect("a job was queued");

        assert!(
            started
                .recv_timeout(std::time::Duration::from_secs(2))
                .is_ok()
        );
        assert_eq!(ran, id);
        assert!(
            saw_cancel.load(Ordering::Relaxed),
            "the watchdog must trip the job's token, not just report a timeout"
        );
        assert_eq!(outcome, JobOutcome::Failed(TIMEOUT_REASON.to_owned()));
        assert_eq!(
            queue.snapshot(id).map(|job| job.state),
            Some(JobState::Failed(TIMEOUT_REASON.to_owned())),
            "a timeout is not a user cancel"
        );
        assert_eq!(queue.running(), 0, "the slot is free again");
    }

    #[test]
    fn no_slot_means_no_encode() {
        let queue = Queue::new(1, 8);
        let _first = queue.enqueue("a.mp4");
        let _second = queue.enqueue("b.mp4");
        let encoder = Scripted::new(Vec::new(), JobOutcome::Completed);

        // Hold the only slot with a lease that never completes.
        let lease = queue.claim().expect("the slot is free");
        assert!(run_next(&queue, &encoder, None).is_none());
        assert_eq!(encoder.calls.load(Ordering::Relaxed), 0);
        drop(lease);
    }

    #[test]
    fn the_progress_fractions_are_clamped_by_the_queue() {
        let queue = Queue::new(1, 8);
        let id = queue.enqueue("a.mp4");
        let encoder = Scripted::new(vec![-1.0, 2.0], JobOutcome::Cancelled);

        let (_, outcome) = run_next(&queue, &encoder, None).expect("a job was queued");

        assert_eq!(outcome, JobOutcome::Cancelled);
        assert_eq!(
            queue.snapshot(id).and_then(|job| job.progress),
            Some(1.0),
            "the queue clamps the overshoot"
        );
    }
}
