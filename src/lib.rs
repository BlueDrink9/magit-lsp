// The LSP wire protocol owns stdout; a stray print would corrupt it.
#![deny(clippy::print_stdout)]
#![deny(clippy::dbg_macro)]

pub mod blame_view;
pub mod cherry_view;
pub mod cli;
pub mod commands;
pub mod config;
pub mod diff_text;
pub mod diff_view;
pub mod dispatch;
pub mod docstore;
pub mod editor;
pub mod errors;
pub mod file_at_revision_view;
pub mod file_uri;
pub mod git;
pub mod instant_rebase;
pub mod keyhandler;
pub mod keymap;
pub mod keys;
pub mod line_history_view;
pub mod log_view;
pub mod logging;
pub mod manifest;
pub mod menu;
pub mod menus;
pub mod parity;
pub use magit_lsp_patch as patch;
pub mod path;
pub mod presentation;
pub mod process_log;
pub mod protocol;
pub use magit_lsp_quirks as quirks;
pub use magit_lsp_wire as wire;
pub mod rebase_plan;
pub mod rebase_sequence_editor;
pub mod rebase_todo;
pub mod rebase_todo_view;
pub mod reflog_view;
pub mod refs_view;
pub mod revision_data;
pub mod revision_view;
pub mod runner;
pub mod semantic_tokens;
pub mod server;
pub mod session;
pub mod stash_view;
pub mod status_view;
pub mod transport;
pub mod tree;
pub mod ui;
pub mod view;
pub mod watcher;
pub mod wirelog;

use std::fmt;

/// Why an error happened, when callers need to tell cases apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Internal,
    /// The action addressed a hunk that is no longer in the current diff.
    HunkNotFound,
}

/// A crate-wide error, optionally carrying a structured Git failure.
#[derive(Debug, Clone)]
pub struct Error {
    pub message: String,
    pub git: Option<Box<git::GitFailure>>,
    pub kind: ErrorKind,
}

impl Error {
    /// Create an internal error from a plain message.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            git: None,
            kind: ErrorKind::Internal,
        }
    }

    /// Create an error that wraps a failed Git command.
    pub fn git(failure: git::GitFailure) -> Self {
        Self {
            message: failure.to_string(),
            git: Some(Box::new(failure)),
            kind: ErrorKind::Internal,
        }
    }

    /// The addressed hunk is absent from the current diff for `path`.
    pub fn hunk_not_found(path: &str) -> Self {
        Self {
            message: format!("hunk not found for {path}"),
            git: None,
            kind: ErrorKind::HunkNotFound,
        }
    }

    /// The user-facing explanation, when this was a Git failure.
    pub fn user_error(&self) -> Option<errors::UserError> {
        self.git.as_deref().map(git::GitFailure::user_error)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::new(e.to_string())
    }
}

impl From<serde_json::Error> for Error {
    fn from(e: serde_json::Error) -> Self {
        Error::new(e.to_string())
    }
}

/// Crate-wide result type.
pub type Result<T> = std::result::Result<T, Error>;
