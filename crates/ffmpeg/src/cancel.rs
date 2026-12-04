//! Cooperative cancellation for a running encode.
//!
//! The Tauri command layer clones a token into the worker thread; setting it is
//! the only way a job stops early, so the worker polls it between progress
//! blocks instead of being killed.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// A flag a worker polls to stop early.
#[derive(Debug, Clone, Default)]
pub struct CancelToken {
    /// Shared with every clone of the token.
    cancelled: Arc<AtomicBool>,
}

impl CancelToken {
    /// Creates a token that is not cancelled.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Asks the worker to stop.
    ///
    /// `Relaxed` is enough because the token only publishes this one flag: the
    /// worker re-reads it on its own thread and everything else it touches is
    /// guarded by its own synchronisation. Promote to `Release`/`Acquire` when
    /// the token starts guarding other shared state.
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    /// Whether [`CancelToken::cancel`] has been called on this token or a clone.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::CancelToken;

    #[test]
    fn a_fresh_token_is_not_cancelled() {
        assert!(!CancelToken::new().is_cancelled());
    }

    #[test]
    fn cancelling_one_clone_stops_the_worker_holding_another() {
        let worker = CancelToken::new();
        let ui = worker.clone();

        ui.cancel();

        assert!(worker.is_cancelled(), "the worker sees the request");
        assert!(ui.is_cancelled());
    }
}
