//! Drives one job at a time from the queue to the encoder.
//!
//! The queue owns the rules; this module owns the hand-off. It claims a
//! [`Lease`], runs the caller's encoder with the job's payload and cancel
//! token, forwards the progress fractions into the queue and records the
//! outcome. Everything process-shaped stays behind the [`Encode`] callback, so
//! the loop is testable with a fake encoder while the real one lives in the
//! Tauri layer.

use std::any::Any;
use std::sync::Arc;

use ame_ffmpeg::CancelToken;

use crate::{JobId, JobOutcome, Queue};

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
pub fn run_next(queue: &Queue, encoder: &dyn Encode) -> Option<(JobId, JobOutcome)> {
    let lease = queue.claim()?;
    let id = lease.id();
    let job = Job {
        id,
        label: lease.label().to_owned(),
        payload: lease.payload(),
    };
    let cancel = lease.cancel_token();

    let mut progress = |fraction: f64| queue.set_progress(id, fraction);
    let outcome = encoder.encode(&job, &cancel, &mut progress);

    let reported = outcome.clone();
    // `complete` can only refuse when the job was already finished elsewhere;
    // that state stands, and the lease released the slot either way.
    let _accepted = lease.complete(outcome);
    Some((id, reported))
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use ame_ffmpeg::CancelToken;

    use super::{Encode, Job, ProgressSink, run_next};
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

        assert!(run_next(&queue, &encoder).is_none());
    }

    #[test]
    fn the_outcome_progress_and_payload_reach_the_worker() {
        let queue = Queue::new(1, 8);
        let id = queue.enqueue_with("a.mp4", Arc::new("settings".to_owned()));
        let encoder = Scripted::new(vec![0.25, 0.75], JobOutcome::Completed);

        let (ran, outcome) = run_next(&queue, &encoder).expect("a job was queued");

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

        let (_, outcome) = run_next(&queue, &encoder).expect("a job was queued");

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
            drop(run_next(&queue, &Exploding));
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
    fn no_slot_means_no_encode() {
        let queue = Queue::new(1, 8);
        let _first = queue.enqueue("a.mp4");
        let _second = queue.enqueue("b.mp4");
        let encoder = Scripted::new(Vec::new(), JobOutcome::Completed);

        // Hold the only slot with a lease that never completes.
        let lease = queue.claim().expect("the slot is free");
        assert!(run_next(&queue, &encoder).is_none());
        assert_eq!(encoder.calls.load(Ordering::Relaxed), 0);
        drop(lease);
    }

    #[test]
    fn the_progress_fractions_are_clamped_by_the_queue() {
        let queue = Queue::new(1, 8);
        let id = queue.enqueue("a.mp4");
        let encoder = Scripted::new(vec![-1.0, 2.0], JobOutcome::Cancelled);

        let (_, outcome) = run_next(&queue, &encoder).expect("a job was queued");

        assert_eq!(outcome, JobOutcome::Cancelled);
        assert_eq!(
            queue.snapshot(id).and_then(|job| job.progress),
            Some(1.0),
            "the queue clamps the overshoot"
        );
    }
}
