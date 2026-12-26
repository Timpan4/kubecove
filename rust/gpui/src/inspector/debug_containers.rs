//! The "Debug containers" section of a Pod (ADR 0048): the setup form, one review that names the
//! lasting change, one submission, then the status of the container until its shell can be joined.
//! The Details and the Exec tab show the same section.
//!
//! Rust owns the review and the write. The shell opens in the session dock (`exec/attach.rs`).

mod form;
mod model;
mod review;
mod state;
mod view;

pub(super) use state::{DebugContainers, DebugSubmissions};
