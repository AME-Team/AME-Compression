//! The job queue's state machine.
//!
//! Phase 2 (#289) needs a queue that decides *which* job may run next and
//! *what* the UI should show, without spawning anything: the Tauri layer owns
//! the threads, `FFmpeg` execution and the event emission, and calls into this
//! crate to record what happened. Keeping the rules here means the limits
//! (concurrency, cancellation, cleanup) are unit-testable on any platform,
//! while the shell only ships for Windows.
//!
//! A claimed job is represented by a [`Lease`]. The lease is what makes the
//! concurrency limit safe: dropping it without reporting an outcome releases
//! the slot and records a failure, so a worker that panics or returns early
//! cannot wedge the queue.

pub mod runner;

use std::any::Any;
use std::collections::VecDeque;
use std::sync::Arc;

use ame_ffmpeg::CancelToken;
use parking_lot::{Mutex, MutexGuard};

/// Identifier of one queued job, unique for the lifetime of the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JobId(u64);

impl JobId {
    /// Returns the numeric id, for logging and event payloads.
    #[must_use]
    pub const fn value(self) -> u64 {
        self.0
    }

    /// Rebuilds an id from the number a command received.
    #[must_use]
    pub const fn from_value(value: u64) -> Self {
        Self(value)
    }
}

/// Where a job stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobState {
    /// Accepted and waiting for a free slot.
    Queued,
    /// Owned by a worker.
    Running,
    /// The encode finished successfully.
    Completed,
    /// The encode failed; the payload is the user-facing reason.
    Failed(String),
    /// The user cancelled the job before it finished.
    Cancelled,
}

impl JobState {
    /// Whether the job still occupies the queue (a slot or a place in line).
    #[must_use]
    pub const fn is_active(&self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }
}

/// What the UI shows for one job.
#[derive(Debug, Clone, PartialEq)]
pub struct JobSnapshot {
    /// Stable identifier.
    pub id: JobId,
    /// Input file name, used as the row label.
    pub label: String,
    /// Current state.
    pub state: JobState,
    /// Completion fraction in `0.0..=1.0`, when the encoder reported progress.
    pub progress: Option<f64>,
    /// Whether the user asked to stop a job that is still winding down.
    pub cancel_requested: bool,
}

/// Reason recorded when a worker drops its lease without reporting an outcome.
pub const WORKER_STOPPED: &str = "ワーカーが予期せず停止しました。";

/// How a worker finished a job.
///
/// Only terminal states exist here, so a worker cannot hand back a job that is
/// still "running" and strand its slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JobOutcome {
    /// The encode finished successfully.
    Completed,
    /// The encode failed; the payload is the user-facing reason.
    Failed(String),
    /// The user cancelled the job, or the worker stopped it on request.
    Cancelled,
}

impl JobOutcome {
    /// Converts the outcome into the state the queue records.
    #[must_use]
    pub fn into_state(self) -> JobState {
        match self {
            Self::Completed => JobState::Completed,
            Self::Failed(reason) => JobState::Failed(reason),
            Self::Cancelled => JobState::Cancelled,
        }
    }
}

/// The queue: admission control, ordering and history.
#[derive(Debug)]
pub struct Queue {
    /// Everything mutable, behind one lock so [`Queue::claim`] can hand out a
    /// lease that borrows the queue immutably.
    inner: Mutex<Inner>,
}

/// The mutable part of the queue.
#[derive(Debug)]
struct Inner {
    /// How many jobs may run at once.
    max_concurrent: usize,
    /// Identifier handed to the next job.
    next_id: u64,
    /// Jobs still in line, oldest first.
    waiting: VecDeque<JobId>,
    /// Every job that has not been pruned, in submission order.
    jobs: Vec<JobEntry>,
    /// How many finished jobs the history keeps.
    history_limit: usize,
}

/// One job and the bookkeeping around it.
#[derive(Debug)]
struct JobEntry {
    /// What the UI shows.
    snapshot: JobSnapshot,
    /// What the worker needs to run the job, opaque to the queue.
    payload: Arc<dyn Any + Send + Sync>,
    /// The token this job's worker polls for a user cancel.
    cancel: CancelToken,
}

impl Queue {
    /// Creates a queue that runs at most `max_concurrent` jobs and keeps
    /// `history_limit` finished jobs; a `history_limit` of zero keeps every
    /// job, which the tests rely on to inspect the full history.
    ///
    /// A `max_concurrent` of zero is raised to one: a queue that can never run
    /// anything would strand every request.
    #[must_use]
    pub fn new(max_concurrent: usize, history_limit: usize) -> Self {
        Self {
            inner: Mutex::new(Inner {
                max_concurrent: max_concurrent.max(1),
                next_id: 0,
                waiting: VecDeque::new(),
                jobs: Vec::new(),
                history_limit,
            }),
        }
    }

    /// Accepts a job and returns its id.
    ///
    /// Ids are allocated in order and never reused; after `u64::MAX` jobs the
    /// counter saturates, which no realistic session can reach.
    pub fn enqueue(&self, label: impl Into<String>) -> JobId {
        self.enqueue_with(label, Arc::new(()))
    }

    /// Accepts a job with the payload its worker needs.
    ///
    /// The queue never looks inside the payload, so the shell can pass its own
    /// request type without this crate depending on it.
    pub fn enqueue_with(
        &self,
        label: impl Into<String>,
        payload: Arc<dyn Any + Send + Sync>,
    ) -> JobId {
        // `Into` is caller code: convert before taking the lock, so a panic in
        // it cannot leave the counters advanced without an entry.
        let text = label.into();
        let mut inner = self.lock();
        let id = JobId(inner.next_id);
        inner.next_id = inner.next_id.saturating_add(1);
        inner.waiting.push_back(id);
        inner.jobs.push(JobEntry {
            snapshot: JobSnapshot {
                id,
                label: text,
                state: JobState::Queued,
                progress: None,
                cancel_requested: false,
            },
            payload,
            cancel: CancelToken::new(),
        });
        id
    }

    /// Takes the next job that may run, if a slot is free.
    ///
    /// Returns `None` while the concurrency limit is reached or the line is
    /// empty, which is the worker loop's cue to sleep. The returned [`Lease`]
    /// owns the slot: dropping it without reporting an outcome records
    /// [`WORKER_STOPPED`], so a panicking worker cannot stall the queue.
    pub fn claim(&self) -> Option<Lease<'_>> {
        self.pick_next().map(|picked| Lease {
            queue: self,
            id: picked.id,
            label: picked.label,
            payload: picked.payload,
            cancel: picked.cancel,
            released: false,
        })
    }

    /// Marks the next queued job as running and returns what its lease needs.
    fn pick_next(&self) -> Option<LeaseData> {
        let mut inner = self.lock();
        let mut next: Option<LeaseData> = None;
        if inner.running() < inner.max_concurrent {
            while let Some(id) = inner.waiting.pop_front() {
                if let Some(entry) = inner.entry_mut(id)
                    && entry.snapshot.state == JobState::Queued
                {
                    entry.snapshot.state = JobState::Running;
                    next = Some(LeaseData {
                        id,
                        label: entry.snapshot.label.clone(),
                        payload: Arc::clone(&entry.payload),
                        cancel: entry.cancel.clone(),
                    });
                    break;
                }
            }
        }
        next
    }

    /// Records a progress fraction, clamped to `0.0..=1.0`.
    ///
    /// Updates for a job that is no longer running are ignored: a late line
    /// from a killed encoder must not resurrect its row.
    pub fn set_progress(&self, id: JobId, fraction: f64) {
        if !fraction.is_finite() {
            return;
        }
        let clamped = fraction.clamp(0.0, 1.0);
        let mut inner = self.lock();
        if let Some(entry) = inner.entry_mut(id)
            && entry.snapshot.state == JobState::Running
        {
            entry.snapshot.progress = Some(clamped);
        }
    }

    /// Moves a job to a terminal state.
    ///
    /// Returns `false` when the job is unknown or already finished, so a
    /// duplicated completion cannot overwrite a cancellation.
    pub fn finish(&self, id: JobId, state: JobState) -> bool {
        if state.is_active() {
            return false;
        }
        let mut inner = self.lock();
        let updated = if let Some(entry) = inner.entry_mut(id)
            && entry.snapshot.state.is_active()
        {
            entry.snapshot.state = state;
            // A finished job is no longer winding down, even if the user had
            // asked to stop it and the encoder completed first.
            entry.snapshot.cancel_requested = false;
            true
        } else {
            false
        };
        if updated {
            // Symmetry with `cancel`: a finished job leaves the line as well.
            inner.waiting.retain(|queued| *queued != id);
            inner.prune();
        }
        updated
    }

    /// Cancels a job that has not finished.
    ///
    /// A queued job is finished immediately. A running one only gets the flag:
    /// its worker still owns the `FFmpeg` process and will report `Cancelled`
    /// once it has stopped, so the concurrency limit keeps holding until then.
    pub fn cancel(&self, id: JobId) -> bool {
        let mut inner = self.lock();
        let mut cancelled = false;
        let mut leaves_line = false;
        if let Some(entry) = inner.entry_mut(id) {
            match entry.snapshot.state {
                JobState::Queued => {
                    entry.snapshot.state = JobState::Cancelled;
                    entry.snapshot.progress = None;
                    entry.cancel.cancel();
                    cancelled = true;
                    leaves_line = true;
                }
                JobState::Running => {
                    if !entry.snapshot.cancel_requested {
                        entry.snapshot.cancel_requested = true;
                        entry.cancel.cancel();
                        cancelled = true;
                    }
                }
                JobState::Completed | JobState::Failed(_) | JobState::Cancelled => {}
            }
        }
        if leaves_line {
            // Drop it from the line as well, so a long session cannot
            // accumulate ids that `claim` has to skip over.
            inner.waiting.retain(|queued| *queued != id);
            inner.prune();
        }
        cancelled
    }

    /// Replaces the concurrency limit, for a settings change.
    pub fn set_max_concurrent(&self, max_concurrent: usize) {
        self.lock().max_concurrent = max_concurrent.max(1);
    }

    /// Cancels every job that has not finished yet.
    ///
    /// The app calls this on shutdown. A worker holding an `FFmpeg` process only
    /// stops it when its token trips, so exiting without this leaves the child
    /// running with no parent left to reap it (#400). Returns how many jobs were
    /// active, which is what the caller needs to decide whether it has to wait
    /// for the workers before letting the process go.
    pub fn cancel_active(&self) -> usize {
        // Collect first, then cancel: `cancel` takes the same lock this would
        // hold while iterating.
        let active: Vec<JobId> = self
            .snapshots()
            .into_iter()
            .filter(|job| job.state.is_active())
            .map(|job| job.id)
            .collect();
        for id in &active {
            let _cancelled = self.cancel(*id);
        }
        active.len()
    }

    /// How many jobs are running right now.
    #[must_use]
    pub fn running(&self) -> usize {
        self.lock().running()
    }

    /// How many jobs are waiting for a slot.
    #[must_use]
    pub fn waiting(&self) -> usize {
        self.lock()
            .jobs
            .iter()
            .filter(|entry| entry.snapshot.state == JobState::Queued)
            .count()
    }

    /// Returns the current state of one job.
    #[must_use]
    pub fn snapshot(&self, id: JobId) -> Option<JobSnapshot> {
        self.lock()
            .jobs
            .iter()
            .find(|entry| entry.snapshot.id == id)
            .map(|entry| entry.snapshot.clone())
    }

    /// Returns every job the history still holds, in submission order.
    #[must_use]
    pub fn snapshots(&self) -> Vec<JobSnapshot> {
        self.lock()
            .jobs
            .iter()
            .map(|entry| entry.snapshot.clone())
            .collect()
    }

    /// Records the state of a job whose worker vanished without an outcome.
    ///
    /// The cancel check and the state change happen under one lock, so a
    /// `cancel` that races with the drop cannot be reported as a worker fault.
    fn finish_unreported(&self, id: JobId) -> bool {
        let mut inner = self.lock();
        let recorded = if let Some(entry) = inner.entry_mut(id)
            && entry.snapshot.state.is_active()
        {
            entry.snapshot.state = if entry.snapshot.cancel_requested {
                JobState::Cancelled
            } else {
                JobState::Failed(WORKER_STOPPED.to_owned())
            };
            entry.snapshot.cancel_requested = false;
            true
        } else {
            false
        };
        if recorded {
            inner.waiting.retain(|queued| *queued != id);
            inner.prune();
        }
        recorded
    }

    /// Locks the queue.
    ///
    /// `parking_lot` does not poison, so this is only sound while the critical
    /// sections below cannot panic: they move values and update counters, with
    /// no indexing, allocation failure or user callback in between. Adding a
    /// panic point there would need a poisoning strategy instead of this
    /// comment.
    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock()
    }
}

/// What `claim` needs to build a lease once the lock is released.
#[derive(Debug)]
struct LeaseData {
    /// The job id.
    id: JobId,
    /// The UI label.
    label: String,
    /// The worker payload.
    payload: Arc<dyn Any + Send + Sync>,
    /// The job's cancel token.
    cancel: CancelToken,
}

/// Permission to run one job; the slot is released when the lease drops.
///
/// A worker either reports the outcome with [`Lease::complete`] or simply drops
/// the lease, which records [`WORKER_STOPPED`] and frees the slot. There is no
/// path that takes a slot without giving it back.
#[derive(Debug)]
pub struct Lease<'a> {
    /// The queue that owns the job.
    queue: &'a Queue,
    /// The job this lease covers.
    id: JobId,
    /// The label the UI shows for this job.
    label: String,
    /// What the worker needs to run the job.
    payload: Arc<dyn Any + Send + Sync>,
    /// The token this job's worker polls for a user cancel.
    cancel: CancelToken,
    /// Whether the outcome was already recorded.
    released: bool,
}

impl Lease<'_> {
    /// Returns the job this lease covers.
    #[must_use]
    pub const fn id(&self) -> JobId {
        self.id
    }

    /// The label the UI shows for this job.
    #[must_use]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The payload the job was queued with.
    #[must_use]
    pub fn payload(&self) -> Arc<dyn Any + Send + Sync> {
        Arc::clone(&self.payload)
    }

    /// The token this job's worker polls; a [`Queue::cancel`] trips it.
    #[must_use]
    pub fn cancel_token(&self) -> CancelToken {
        self.cancel.clone()
    }

    /// Whether the user asked to stop this job.
    #[must_use]
    pub fn cancel_requested(&self) -> bool {
        self.queue
            .snapshot(self.id)
            .is_some_and(|job| job.cancel_requested)
    }

    /// Records the outcome and releases the slot.
    ///
    /// Returns `false` when the job had already finished, which can only happen
    /// if something other than this lease recorded it.
    #[must_use]
    pub fn complete(mut self, outcome: JobOutcome) -> bool {
        let finished = self.queue.finish(self.id, outcome.into_state());
        if finished {
            // Anything else leaves the lease armed, so `Drop` still releases
            // the slot instead of leaking it.
            self.released = true;
        }
        finished
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        if self.released {
            return;
        }
        self.released = true;
        let _finished = self.queue.finish_unreported(self.id);
    }
}

impl Inner {
    /// How many jobs are running.
    fn running(&self) -> usize {
        self.jobs
            .iter()
            .filter(|entry| entry.snapshot.state == JobState::Running)
            .count()
    }

    /// Drops the oldest finished jobs once the history exceeds its limit.
    fn prune(&mut self) {
        if self.history_limit == 0 {
            return;
        }
        let mut finished = self
            .jobs
            .iter()
            .filter(|entry| !entry.snapshot.state.is_active())
            .count();
        while finished > self.history_limit {
            let Some(position) = self
                .jobs
                .iter()
                .position(|entry| !entry.snapshot.state.is_active())
            else {
                break;
            };
            let _removed = self.jobs.remove(position);
            finished = finished.saturating_sub(1);
        }
    }

    /// Looks a job up by id.
    fn entry_mut(&mut self, id: JobId) -> Option<&mut JobEntry> {
        self.jobs.iter_mut().find(|entry| entry.snapshot.id == id)
    }
}

#[cfg(test)]
mod tests {
    use super::{JobId, JobOutcome, JobState, Queue, WORKER_STOPPED};

    fn queue() -> Queue {
        Queue::new(2, 8)
    }

    #[test]
    fn ids_are_allocated_in_order() {
        let queue = queue();
        let first = queue.enqueue("a.mp4");
        let second = queue.enqueue("b.mp4");

        assert_eq!(first.value(), 0);
        assert_eq!(second.value(), 1);
        assert_eq!(JobId::from_value(1), second);
    }

    #[test]
    fn a_lease_reports_no_cancel_before_the_user_asks() {
        let queue = queue();
        let id = queue.enqueue("a.mp4");
        let lease = queue.claim().expect("a slot is free");

        assert!(!lease.cancel_requested());
        assert!(queue.cancel(id));
        assert!(lease.cancel_requested());
    }

    #[test]
    fn jobs_run_in_submission_order() {
        let queue = queue();
        let first = queue.enqueue("a.mp4");
        let second = queue.enqueue("b.mp4");

        assert_eq!(queue.claim().map(|claimed| claimed.id()), Some(first));
        assert_eq!(queue.claim().map(|claimed| claimed.id()), Some(second));
        assert!(queue.claim().is_none());
    }

    #[test]
    fn the_concurrency_limit_holds_until_a_job_finishes() {
        let queue = queue();
        let first = queue.enqueue("a.mp4");
        let second = queue.enqueue("b.mp4");
        let third = queue.enqueue("c.mp4");

        let first_lease = queue.claim().expect("the first slot is free");
        let second_lease = queue.claim().expect("the second slot is free");
        assert_eq!(first_lease.id(), first);
        assert_eq!(second_lease.id(), second);
        assert!(queue.claim().is_none(), "two slots are already taken");
        assert_eq!(queue.running(), 2);
        assert_eq!(queue.waiting(), 1);

        assert!(first_lease.complete(JobOutcome::Completed));
        let third_lease = queue.claim().expect("the freed slot is reused");
        assert_eq!(third_lease.id(), third);
        assert_eq!(queue.running(), 2);
        assert_eq!(queue.waiting(), 0, "the line is empty again");
        assert!(second_lease.complete(JobOutcome::Completed));
        assert!(third_lease.complete(JobOutcome::Completed));
    }

    #[test]
    fn a_zero_limit_still_runs_one_job() {
        let queue = Queue::new(0, 8);
        let first = queue.enqueue("a.mp4");
        let _second = queue.enqueue("b.mp4");

        let lease = queue.claim().expect("the only slot is free");
        assert_eq!(lease.id(), first);
        assert!(queue.claim().is_none(), "the lease still holds the slot");
    }

    #[test]
    fn progress_is_clamped_and_ignored_after_finishing() {
        let queue = queue();
        let id = queue.enqueue("a.mp4");
        let lease = queue.claim().expect("a slot is free");

        queue.set_progress(id, 0.5);
        assert_eq!(queue.snapshot(id).and_then(|job| job.progress), Some(0.5));
        queue.set_progress(id, 2.0);
        assert_eq!(queue.snapshot(id).and_then(|job| job.progress), Some(1.0));
        queue.set_progress(id, -1.0);
        assert_eq!(queue.snapshot(id).and_then(|job| job.progress), Some(0.0));
        queue.set_progress(id, f64::NAN);
        assert_eq!(
            queue.snapshot(id).and_then(|job| job.progress),
            Some(0.0),
            "a non-finite value must not replace the last real position"
        );

        assert!(lease.complete(JobOutcome::Failed("boom".to_owned())));
        queue.set_progress(id, 0.9);
        assert_eq!(
            queue.snapshot(id).and_then(|job| job.progress),
            Some(0.0),
            "a late progress line must not revive a finished job"
        );
    }

    #[test]
    fn cancelling_a_queued_job_keeps_it_out_of_the_line() {
        let queue = queue();
        let first = queue.enqueue("a.mp4");
        let second = queue.enqueue("b.mp4");

        assert!(queue.cancel(second));
        assert_eq!(queue.waiting(), 1);
        assert_eq!(queue.claim().map(|claimed| claimed.id()), Some(first));
        assert!(queue.claim().is_none(), "the cancelled job must not run");
        assert_eq!(
            queue.snapshot(second).map(|job| job.state),
            Some(JobState::Cancelled)
        );

        let third = queue.enqueue("c.mp4");
        assert!(queue.cancel(third));
        assert_eq!(queue.waiting(), 0, "a cancelled job leaves the line");
        assert!(queue.claim().is_none());
    }

    #[test]
    fn cancelling_every_active_job_leaves_the_finished_ones_alone() {
        let queue = Queue::new(2, 8);
        let done = queue.enqueue("done.mp4");
        let running = queue.enqueue("running.mp4");
        let waiting = queue.enqueue("waiting.mp4");
        let lease = queue.claim().expect("a slot is free");
        assert_eq!(lease.id(), done);
        assert!(lease.complete(JobOutcome::Completed));
        let held = queue.claim().expect("the second slot is free");
        assert_eq!(held.id(), running);

        let cancelled = queue.cancel_active();

        assert_eq!(cancelled, 2, "the running and the queued job were active");
        assert!(held.cancel_requested(), "the running job's token tripped");
        assert_eq!(
            queue.snapshot(waiting).map(|job| job.state),
            Some(JobState::Cancelled)
        );
        assert_eq!(
            queue.snapshot(done).map(|job| job.state),
            Some(JobState::Completed),
            "a finished job keeps its result"
        );
        assert_eq!(queue.running(), 1, "the worker still owns its slot");
        assert_eq!(queue.waiting(), 0, "the queued job left the line");
    }

    #[test]
    fn a_queue_with_nothing_running_has_nothing_to_cancel() {
        let queue = queue();

        assert_eq!(queue.cancel_active(), 0);
    }

    #[test]
    fn cancelling_a_running_job_keeps_its_slot() {
        let queue = Queue::new(1, 8);
        let first = queue.enqueue("a.mp4");
        let _second = queue.enqueue("b.mp4");
        let lease = queue.claim().expect("the only slot is free");

        assert!(queue.cancel(first));
        assert_eq!(queue.running(), 1, "the worker still owns its slot");
        assert_eq!(
            queue.snapshot(first).map(|job| job.state),
            Some(JobState::Running)
        );
        assert!(lease.cancel_requested(), "the lease sees the request");
        assert!(!queue.cancel(first), "a job is cancelled only once");
        assert!(
            queue.claim().is_none(),
            "no slot frees up before the worker stops"
        );
    }

    #[test]
    fn dropping_a_lease_releases_the_slot_and_records_a_failure() {
        let queue = Queue::new(1, 8);
        let first = queue.enqueue("a.mp4");
        let second = queue.enqueue("b.mp4");

        let lease = queue.claim().expect("the only slot is free");
        drop(lease);

        assert_eq!(
            queue.snapshot(first).map(|job| job.state),
            Some(JobState::Failed(WORKER_STOPPED.to_owned()))
        );
        assert_eq!(queue.running(), 0);
        assert_eq!(
            queue.claim().map(|claimed| claimed.id()),
            Some(second),
            "the abandoned slot must be reusable"
        );
    }

    #[test]
    fn finishing_a_cancelled_job_clears_the_cancel_flag() {
        let queue = Queue::new(1, 8);
        let id = queue.enqueue("a.mp4");
        let lease = queue.claim().expect("the only slot is free");

        assert!(queue.cancel(id));
        assert!(lease.complete(JobOutcome::Completed));

        let job = queue.snapshot(id).expect("the job is still in the history");
        assert_eq!(job.state, JobState::Completed, "the encoder finished first");
        assert!(
            !job.cancel_requested,
            "the row must stop showing a pending cancel"
        );
    }

    #[test]
    fn each_lease_returns_its_own_payload() {
        let queue = queue();
        let _first = queue.enqueue_with("a.mp4", std::sync::Arc::new(1_u32));
        let _second = queue.enqueue_with("b.mp4", std::sync::Arc::new(2_u32));

        let first_lease = queue.claim().expect("the first slot is free");
        let second_lease = queue.claim().expect("the second slot is free");

        assert_eq!(first_lease.label(), "a.mp4");
        assert_eq!(second_lease.label(), "b.mp4");
        assert_eq!(
            first_lease.payload().downcast_ref::<u32>().copied(),
            Some(1)
        );
        assert_eq!(
            second_lease.payload().downcast_ref::<u32>().copied(),
            Some(2)
        );
    }

    #[test]
    fn cancelling_a_running_job_trips_its_token() {
        let queue = Queue::new(1, 8);
        let id = queue.enqueue("a.mp4");
        let lease = queue.claim().expect("the only slot is free");
        let token = lease.cancel_token();

        assert!(!token.is_cancelled());
        assert!(queue.cancel(id));
        assert!(token.is_cancelled(), "the worker polls this token");
    }

    #[test]
    fn dropping_a_cancelled_lease_records_a_cancellation() {
        let queue = Queue::new(1, 8);
        let id = queue.enqueue("a.mp4");
        let lease = queue.claim().expect("the only slot is free");

        assert!(queue.cancel(id));
        drop(lease);

        assert_eq!(
            queue.snapshot(id).map(|job| job.state),
            Some(JobState::Cancelled),
            "a user cancel must not be reported as a worker fault"
        );
        assert_eq!(queue.running(), 0);
    }

    #[test]
    fn a_finished_job_cannot_change_state_again() {
        let queue = queue();
        let id = queue.enqueue("a.mp4");
        let lease = queue.claim().expect("a slot is free");

        assert!(lease.complete(JobOutcome::Completed));
        assert!(!queue.finish(id, JobState::Failed("late".to_owned())));
        assert_eq!(
            queue.snapshot(id).map(|job| job.state),
            Some(JobState::Completed)
        );
    }

    #[test]
    fn a_terminal_state_cannot_be_recorded_as_the_next_state() {
        let queue = queue();
        let id = queue.enqueue("a.mp4");

        assert!(!queue.finish(id, JobState::Running));
        assert!(!queue.finish(id, JobState::Queued));
    }

    #[test]
    fn an_unknown_job_is_ignored() {
        let queue = queue();
        let id = queue.enqueue("a.mp4");
        let stranger = JobId(id.value().saturating_add(99));

        assert!(!queue.finish(stranger, JobState::Completed));
        assert!(!queue.cancel(stranger));
        queue.set_progress(stranger, 0.5);
        assert!(queue.snapshot(stranger).is_none());
    }

    #[test]
    fn the_history_is_bounded() {
        let queue = Queue::new(1, 2);
        let mut ids = Vec::new();
        for index in 0..4 {
            let id = queue.enqueue(format!("{index}.mp4"));
            let lease = queue.claim().expect("the only slot is free");
            assert!(lease.complete(JobOutcome::Completed));
            ids.push(id);
        }

        assert_eq!(queue.snapshots().len(), 2, "only the last two remain");
        assert!(queue.snapshot(ids[0]).is_none());
    }

    #[test]
    fn a_zero_history_limit_keeps_every_job() {
        let queue = Queue::new(1, 0);
        let id = queue.enqueue("a.mp4");
        let lease = queue.claim().expect("the only slot is free");
        assert_eq!(lease.id(), id);
        assert!(lease.complete(JobOutcome::Completed));

        assert_eq!(queue.snapshots().len(), 1);
    }

    #[test]
    fn the_limit_can_be_raised_and_lowered() {
        let queue = Queue::new(1, 8);
        let first = queue.enqueue("a.mp4");
        let second = queue.enqueue("b.mp4");
        let first_lease = queue.claim().expect("the only slot is free");
        assert_eq!(first_lease.id(), first);
        assert!(queue.claim().is_none());

        queue.set_max_concurrent(2);
        let second_lease = queue.claim().expect("the raised limit admits a job");
        assert_eq!(second_lease.id(), second);

        queue.set_max_concurrent(0);
        assert_eq!(queue.running(), 2, "lowering the limit does not kill jobs");
    }
}
