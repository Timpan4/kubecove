//! One pending, single-use operation review owned by a backend session (ADRs 0024 and 0037).
//!
//! Each guarded operation keeps its own `ReviewStore`, so confirming one kind of operation can
//! never consume another's review. The stored value is what Rust reviewed; a client only ever
//! holds the review ID.

use crate::models::{AppError, AppErrorKind};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::time::Instant;
use uuid::Uuid;

const REVIEW_LIFETIME: Duration = Duration::from_mins(5);

/// What Rust reviewed, bound to the exact target, source and connection it was reviewed on.
pub trait ReviewedOperation {
    /// Names the operation in errors, such as `resource action`.
    const LABEL: &'static str;
}

struct ReviewSlot<T> {
    id: String,
    deadline: Instant,
    review: Option<T>,
}

struct ReviewState<T> {
    closed: bool,
    pending: Option<ReviewSlot<T>>,
    /// The last review that was taken for execution.
    consumed: Option<String>,
}

/// Holds at most one review. A new review replaces the pending one, a confirmation consumes it
/// once, and it expires five minutes after the review began.
pub struct ReviewStore<T> {
    state: Mutex<ReviewState<T>>,
}

impl<T> Default for ReviewStore<T> {
    fn default() -> Self {
        Self {
            state: Mutex::new(ReviewState {
                closed: false,
                pending: None,
                consumed: None,
            }),
        }
    }
}

impl<T: ReviewedOperation> ReviewStore<T> {
    /// Starts a review and drops the pending one. The deadline runs from here, so a slow
    /// dry-run does not extend the review window.
    pub fn begin(&self) -> Result<String, AppError> {
        let id = Uuid::new_v4().to_string();
        self.active()?.pending = Some(ReviewSlot {
            deadline: Instant::now() + REVIEW_LIFETIME,
            id: id.clone(),
            review: None,
        });
        Ok(id)
    }

    pub fn complete(&self, id: &str, review: T) -> Result<(), AppError> {
        let mut state = self.active()?;
        let slot = state
            .pending
            .as_mut()
            .filter(|slot| slot.id == id)
            .ok_or_else(|| confirmation_required::<T>("review was superseded"))?;
        if let Err(error) = check_deadline::<T>(slot.deadline) {
            state.pending = None;
            return Err(error);
        }
        slot.review = Some(review);
        Ok(())
    }

    pub fn discard(&self, id: &str) {
        if let Ok(mut state) = self.state.lock()
            && state.pending.as_ref().is_some_and(|slot| slot.id == id)
        {
            state.pending = None;
        }
    }

    /// Takes the review for execution. The deadline is checked again right before the write by
    /// [`Self::ensure_active`].
    pub fn consume(&self, review_id: &str) -> Result<(T, Instant), AppError> {
        let mut state = self.active()?;
        let matches = state
            .pending
            .as_ref()
            .is_some_and(|slot| slot.id == review_id && slot.review.is_some());
        if !matches {
            return Err(unavailable::<T>());
        }
        let slot = state.pending.take().ok_or_else(unavailable::<T>)?;
        check_deadline::<T>(slot.deadline)?;
        let review = slot.review.ok_or_else(unavailable::<T>)?;
        state.consumed = Some(slot.id);
        Ok((review, slot.deadline))
    }

    /// Whether this is the last review that was taken for execution. A repeated confirmation then
    /// cannot say that nothing was written. It also answers after the session ended.
    pub fn was_consumed(&self, review_id: &str) -> bool {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.consumed.as_deref() == Some(review_id)
    }

    /// Call after the last permission check and before the write: expiry and session closure can
    /// both happen during that API call.
    pub fn ensure_active(&self, deadline: Instant) -> Result<(), AppError> {
        let _active = self.active()?;
        check_deadline::<T>(deadline)
    }

    /// Ends the session even if a preview or confirmation is still in flight.
    pub fn close(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.closed = true;
        state.pending = None;
    }

    fn active(&self) -> Result<MutexGuard<'_, ReviewState<T>>, AppError> {
        let state = self.state.lock().map_err(|_| {
            AppError::new(
                format!("{} review store is unavailable", T::LABEL),
                AppErrorKind::Internal,
            )
        })?;
        if state.closed {
            return Err(confirmation_required::<T>("session has ended"));
        }
        Ok(state)
    }
}

fn check_deadline<T: ReviewedOperation>(deadline: Instant) -> Result<(), AppError> {
    if Instant::now() >= deadline {
        return Err(confirmation_required::<T>(
            "review expired, review the action again",
        ));
    }
    Ok(())
}

fn unavailable<T: ReviewedOperation>() -> AppError {
    confirmation_required::<T>("review is missing, superseded, or already used")
}

fn confirmation_required<T: ReviewedOperation>(message: &str) -> AppError {
    AppError::new(
        format!("{} {message}", T::LABEL),
        AppErrorKind::ConfirmationRequired,
    )
}

#[cfg(test)]
#[path = "review_store_tests.rs"]
mod tests;
