use thiserror::Error;

/// Error variants aligned with `openai/codex` `codex-rs/ext/memories/src/backend.rs`
/// plus bridge-level safety guardrails.
#[derive(Debug, Error)]
pub enum MemoriesError {
    #[error("filename '{filename}' {reason}")]
    InvalidFilename { filename: String, reason: String },

    #[error("ad-hoc note must not be empty")]
    EmptyAdHocNote,

    #[error("ad-hoc note '{filename}' already exists")]
    AdHocNoteAlreadyExists { filename: String },

    #[error("write rejected by bridge policy: {0}")]
    WriteRejected(String),

    #[error("path '{path}' {reason}")]
    InvalidPath { path: String, reason: String },

    #[error("cursor '{cursor}' {reason}")]
    InvalidCursor { cursor: String, reason: String },

    #[error("path '{path}' was not found")]
    NotFound { path: String },

    #[error("line_offset must be a 1-indexed line number")]
    InvalidLineOffset,

    #[error("max_lines must be a positive integer")]
    InvalidMaxLines,

    #[error("line_offset exceeds file length")]
    LineOffsetExceedsFileLength,

    #[error("path '{path}' is not a file")]
    NotFile { path: String },

    #[error("queries must not be empty or contain empty strings")]
    EmptyQuery,

    #[error("all_within_lines.line_count must be a positive integer")]
    InvalidMatchWindow,

    #[error("read-only mode is enabled; writing ad-hoc notes is disabled")]
    ReadOnly,

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
}

impl MemoriesError {
    pub fn invalid_filename(filename: impl Into<String>, reason: impl Into<String>) -> Self {
        Self::InvalidFilename {
            filename: filename.into(),
            reason: reason.into(),
        }
    }

    pub fn invalid_path(path: impl Into<String>, reason: impl Into<String>) -> Self {
        Self::InvalidPath {
            path: path.into(),
            reason: reason.into(),
        }
    }

    pub fn invalid_cursor(cursor: impl Into<String>, reason: impl Into<String>) -> Self {
        Self::InvalidCursor {
            cursor: cursor.into(),
            reason: reason.into(),
        }
    }
}
