//! Rich-text document parsing (ADF, Jira wiki markup), rendering, and markdown composition.
// TODO(M5): implement compose (markdown -> ADF / wiki markup).

pub mod adf;
pub mod compose;
pub mod render;
pub mod wiki;

use thiserror::Error;

/// Errors produced during rich-text document parsing or composition.
#[derive(Debug, Error)]
pub enum DocError {
    /// Functionality is not yet implemented for this milestone.
    #[error("doc operation not yet implemented: {0}")]
    NotYet(&'static str),
}
