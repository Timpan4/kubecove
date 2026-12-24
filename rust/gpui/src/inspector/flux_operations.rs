//! Reviewed Flux operations in the Actions tab of a Kustomization, `HelmRelease` or source
//! (ADR 0039): why each one is or is not available, one review, one submission.
//!
//! Rust owns the review and the write. What the request did is read by `recovery`, which Argo CD
//! operations share.

mod model;
mod review;
mod state;
mod view;

pub(super) use state::{FluxOperations, FluxSubmissions};
