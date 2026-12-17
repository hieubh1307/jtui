//! Jira backend trait, auto-detection, and typed backend errors.
// TODO(M1): implement `JiraBackend` trait and `detect()` via `/rest/api/2/serverInfo`.

pub mod agile;
pub mod cloud;
pub mod dc;
pub mod http;

use thiserror::Error;

/// Errors produced by Jira backend implementations.
#[derive(Debug, Error)]
pub enum BackendError {
    /// Functionality is not yet implemented for this milestone.
    #[error("backend operation not yet implemented: {0}")]
    NotYet(&'static str),
}
