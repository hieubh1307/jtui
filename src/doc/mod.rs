//! Rich-text document parsing (ADF, Jira wiki markup), rendering, and markdown composition.

pub mod adf;
pub mod compose;
pub mod links;
pub mod lossless;
pub mod render;
pub mod wiki;

use thiserror::Error;

/// Errors produced during rich-text document parsing, lossless editing, or composition.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum DocError {
    /// Functionality is not yet implemented for this milestone.
    #[error("doc operation not yet implemented: {0}")]
    NotYet(&'static str),

    /// Original document payload from Jira is not in a structure that can be losslessly edited.
    #[error("cannot safely edit document: {0}")]
    UnsupportedDocument(String),

    /// Edited content could not preserve all non-deleted embedded Jira elements.
    #[error("cannot preserve embedded content: {0}")]
    UnpreservableContent(String),

    /// Target field or comment does not allow an empty body.
    #[error("content cannot be empty")]
    EmptyContent,
}
