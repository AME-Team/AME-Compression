//! The job queue's state machine.
//!
//! Phase 2 (#289) needs a queue that decides *which* job may run next and
//! *what* the UI should show, without spawning anything: the Tauri layer owns
//! the threads, `FFmpeg` execution and the event emission, and calls into this
//! crate to record what happened. Keeping the rules here means the limits
//! (concurrency, cancellation, cleanup) are unit-testable on any platform,
//! while the shell only ships for Windows.
//!
//! The state machine mirrors the Flask job registry the UI talks to today:
//! queued → running → completed / failed / cancelled, with a bounded history
//! so a long session does not grow without limit.

use std::collections::VecDeque;

/// Identifier of one queued job, unique for the lifetime of the process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct JobId(u64);

impl JobId {
    /// Returns the numeric id, for logging and event payloads.
    #[must_use]
    pub const fn value(self) -> u64 {
        self.0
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

/// The queue: admission control, ordering and history.
#[derive(Debug)]
pub struct Queue {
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
            max_concurrent: max_concurrent.max(1),
            next_id: 0,
            waiting: VecDeque::new(),
            jobs: Vec::new(),
            history_limit,
        }
    }

    /// Accepts a job and returns its id.
    ///
    /// Ids are allocated in order and never reused; after `u64::MAX` jobs the
    /// counter saturates, which no realistic session can reach.
    pub fn enqueue(&mut self, label: impl Into<String>) -> JobId {
        let id = JobId(self.next_id);
        self.next_id = self.next_id.saturating_add(1);
        self.waiting.push_back(id);
        self.jobs.push(JobEntry {
            snapshot: JobSnapshot {
                id,
                label: label.into(),
                state: JobState::Queued,
                progress: None,
                cancel_requested: false,
            },
        });
        id
    }

    /// Takes the next job that may run, if a slot is free.
    ///
    /// Returns `None` while the concurrency limit is reached or the line is
    /// empty, which is the worker loop's cue to sleep.
    pub fn claim(&mut self) -> Option<JobId> {
        if self.running() >= self.max_concurrent {
            return None;
        }
        while let Some(id) = self.waiting.pop_front() {
            if let Some(entry) = self.entry_mut(id)
                && entry.snapshot.state == JobState::Queued
            {
                entry.snapshot.state = JobState::Running;
                return Some(id);
            }
        }
        None
    }

    /// Records a progress fraction, clamped to `0.0..=1.0`.
    ///
    /// Updates for a job that is no longer running are ignored: a late line
    /// from a killed encoder must not resurrect its row.
    pub fn set_progress(&mut self, id: JobId, fraction: f64) {
        let Some(entry) = self.entry_mut(id) else {
            return;
        };
        if entry.snapshot.state != JobState::Running {
            return;
        }
        // `f64::clamp` passes NaN through, which would render as an empty bar
        // forever; a non-finite value is a broken line, not a position.
        if !fraction.is_finite() {
            return;
        }
        entry.snapshot.progress = Some(fraction.clamp(0.0, 1.0));
    }

    /// Moves a job to a terminal state.
    ///
    /// Returns `false` when the job is unknown or already finished, so a
    /// duplicated completion cannot overwrite a cancellation.
    pub fn finish(&mut self, id: JobId, state: JobState) -> bool {
        if state.is_active() {
            return false;
        }
        let Some(entry) = self.entry_mut(id) else {
            return false;
        };
        if !entry.snapshot.state.is_active() {
            return false;
        }
        entry.snapshot.state = state;
        self.prune();
        true
    }

    /// Cancels a job that has not finished.
    ///
    /// A queued job is finished immediately. A running one only gets the flag:
    /// its worker still owns the `FFmpeg` process and will report `Cancelled`
    /// once it has stopped, so the concurrency limit keeps holding until then.
    pub fn cancel(&mut self, id: JobId) -> bool {
        let Some(entry) = self.entry_mut(id) else {
            return false;
        };
        match entry.snapshot.state {
            JobState::Queued => {
                entry.snapshot.state = JobState::Cancelled;
                entry.snapshot.progress = None;
                // Drop it from the line as well, so a long session cannot
                // accumulate ids that `claim` has to skip over.
                self.waiting.retain(|queued| *queued != id);
                self.prune();
                true
            }
            JobState::Running => {
                if entry.snapshot.cancel_requested {
                    return false;
                }
                entry.snapshot.cancel_requested = true;
                true
            }
            JobState::Completed | JobState::Failed(_) | JobState::Cancelled => false,
        }
    }

    /// Replaces the concurrency limit, for a settings change.
    pub fn set_max_concurrent(&mut self, max_concurrent: usize) {
        self.max_concurrent = max_concurrent.max(1);
    }

    /// How many jobs are running right now.
    #[must_use]
    pub fn running(&self) -> usize {
        self.jobs
            .iter()
            .filter(|entry| entry.snapshot.state == JobState::Running)
            .count()
    }

    /// How many jobs are waiting for a slot.
    #[must_use]
    pub fn waiting(&self) -> usize {
        self.jobs
            .iter()
            .filter(|entry| entry.snapshot.state == JobState::Queued)
            .count()
    }

    /// Returns the current state of one job.
    #[must_use]
    pub fn snapshot(&self, id: JobId) -> Option<&JobSnapshot> {
        self.jobs
            .iter()
            .find(|entry| entry.snapshot.id == id)
            .map(|entry| &entry.snapshot)
    }

    /// Returns every job the history still holds, in submission order.
    #[must_use]
    pub fn snapshots(&self) -> Vec<JobSnapshot> {
        self.jobs
            .iter()
            .map(|entry| entry.snapshot.clone())
            .collect()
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
    use super::{JobId, JobState, Queue};

    fn queue() -> Queue {
        Queue::new(2, 8)
    }

    #[test]
    fn jobs_run_in_submission_order() {
        let mut queue = queue();
        let first = queue.enqueue("a.mp4");
        let second = queue.enqueue("b.mp4");

        assert_eq!(queue.claim(), Some(first));
        assert_eq!(queue.claim(), Some(second));
        assert_eq!(queue.claim(), None);
    }

    #[test]
    fn the_concurrency_limit_holds_until_a_job_finishes() {
        let mut queue = queue();
        let first = queue.enqueue("a.mp4");
        let second = queue.enqueue("b.mp4");
        let _third = queue.enqueue("c.mp4");

        assert_eq!(queue.claim(), Some(first));
        assert_eq!(queue.claim(), Some(second));
        assert_eq!(queue.claim(), None, "two slots are already taken");
        assert_eq!(queue.running(), 2);
        assert_eq!(queue.waiting(), 1);

        assert!(queue.finish(first, JobState::Completed));
        assert_eq!(queue.claim().map(JobId::value), Some(2));
        assert_eq!(queue.running(), 2);
        assert_eq!(queue.waiting(), 0, "the line is empty again");
    }

    #[test]
    fn a_zero_limit_still_runs_one_job() {
        let mut queue = Queue::new(0, 8);
        let first = queue.enqueue("a.mp4");
        let _second = queue.enqueue("b.mp4");

        assert_eq!(queue.claim(), Some(first));
        assert_eq!(queue.claim(), None);
    }

    #[test]
    fn progress_is_clamped_and_ignored_after_finishing() {
        let mut queue = queue();
        let id = queue.enqueue("a.mp4");
        assert_eq!(queue.claim(), Some(id));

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

        assert!(queue.finish(id, JobState::Failed("boom".to_owned())));
        queue.set_progress(id, 0.9);
        assert_eq!(
            queue.snapshot(id).and_then(|job| job.progress),
            Some(0.0),
            "a late progress line must not revive a finished job"
        );
    }

    #[test]
    fn cancelling_a_queued_job_keeps_it_out_of_the_line() {
        let mut queue = queue();
        let first = queue.enqueue("a.mp4");
        let second = queue.enqueue("b.mp4");

        assert!(queue.cancel(second));
        assert_eq!(queue.waiting(), 1);
        assert_eq!(queue.claim(), Some(first));
        assert_eq!(queue.claim(), None, "the cancelled job must not run");
        assert_eq!(
            queue.snapshot(second).map(|job| job.state.clone()),
            Some(JobState::Cancelled)
        );
    }

    #[test]
    fn cancelling_a_running_job_keeps_its_slot() {
        let mut queue = Queue::new(1, 8);
        let first = queue.enqueue("a.mp4");
        let _second = queue.enqueue("b.mp4");
        assert_eq!(queue.claim(), Some(first));

        assert!(queue.cancel(first));
        assert_eq!(queue.running(), 1, "the worker still owns its slot");
        assert!(
            queue
                .snapshot(first)
                .is_some_and(|job| job.state == JobState::Running && job.cancel_requested)
        );
        assert!(!queue.cancel(first), "a job is cancelled only once");
        assert_eq!(
            queue.claim(),
            None,
            "no slot frees up before the worker stops"
        );
    }

    #[test]
    fn a_finished_job_cannot_change_state_again() {
        let mut queue = queue();
        let id = queue.enqueue("a.mp4");
        assert_eq!(queue.claim(), Some(id));

        assert!(queue.finish(id, JobState::Completed));
        assert!(!queue.finish(id, JobState::Failed("late".to_owned())));
        assert!(
            queue
                .snapshot(id)
                .is_some_and(|job| job.state == JobState::Completed)
        );
    }

    #[test]
    fn a_terminal_state_cannot_be_recorded_as_the_next_state() {
        let mut queue = queue();
        let id = queue.enqueue("a.mp4");

        assert!(!queue.finish(id, JobState::Running));
        assert!(!queue.finish(id, JobState::Queued));
    }

    #[test]
    fn an_unknown_job_is_ignored() {
        let mut queue = queue();
        let id = queue.enqueue("a.mp4");
        let stranger = JobId(id.value().saturating_add(99));

        assert!(!queue.finish(stranger, JobState::Completed));
        assert!(!queue.cancel(stranger));
        queue.set_progress(stranger, 0.5);
        assert!(queue.snapshot(stranger).is_none());
    }

    #[test]
    fn the_history_is_bounded() {
        let mut queue = Queue::new(1, 2);
        let mut ids = Vec::new();
        for index in 0..4 {
            let id = queue.enqueue(format!("{index}.mp4"));
            assert_eq!(queue.claim(), Some(id));
            assert!(queue.finish(id, JobState::Completed));
            ids.push(id);
        }

        assert_eq!(queue.snapshots().len(), 2, "only the last two remain");
        assert!(queue.snapshot(ids[0]).is_none());
    }

    #[test]
    fn a_zero_history_limit_keeps_every_job() {
        let mut queue = Queue::new(1, 0);
        let id = queue.enqueue("a.mp4");
        assert_eq!(queue.claim(), Some(id));
        assert!(queue.finish(id, JobState::Completed));

        assert_eq!(queue.snapshots().len(), 1);
    }

    #[test]
    fn the_limit_can_be_raised_and_lowered() {
        let mut queue = Queue::new(1, 8);
        let first = queue.enqueue("a.mp4");
        let second = queue.enqueue("b.mp4");
        assert_eq!(queue.claim(), Some(first));
        assert_eq!(queue.claim(), None);

        queue.set_max_concurrent(2);
        assert_eq!(queue.claim(), Some(second));

        queue.set_max_concurrent(0);
        assert_eq!(queue.running(), 2, "lowering the limit does not kill jobs");
    }
}
