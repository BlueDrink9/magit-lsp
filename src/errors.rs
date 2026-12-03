use crate::git::GitFailure;
use crate::protocol::{Effect, MessageLevel};
use crate::{Error, ErrorKind, Result};
use serde::{Deserialize, Serialize};

/// Shown when a hunk action no longer matches the current diff.
pub const HUNK_CHANGED: &str =
    "That hunk changed since it was displayed. The view has been refreshed.";

/// Shown when an offered action no longer matches the current view tree.
pub const STALE_OFFER: &str =
    "That action was offered against an outdated view. The view has been refreshed; try again.";

/// Shown when positional input refers to a render the server no longer retains.
pub const STALE_VIEW: &str = "This view is stale; please retry on the current view.";

/// Git's effective-empty commit-message abort, shown as informational feedback.
pub const EMPTY_COMMIT_MESSAGE: &str = "Commit aborted: empty message";

/// Summary shown when Git stops an operation with unresolved conflicts.
pub const CONFLICT_SUMMARY: &str = "The operation stopped because of conflicts.";

/// Next step shown with [`CONFLICT_SUMMARY`].
pub const CONFLICT_HINT: &str = "Resolve the conflicts, then continue the operation.";

/// A Git failure explained in terms a user can act on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserError {
    /// One plain-language sentence describing what went wrong.
    pub summary: String,
    /// What the user can do next, when there is a useful answer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// Raw command output, for the error-detail view.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The command that failed, e.g. `git apply --cached`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
}

/// Map a failed Git command to a user-facing error.
///
/// This is the single place that knows Git's common failure messages. The
/// exit code is accepted for future distinctions; current rules match stderr.
pub fn map_git_failure(_exit_code: i32, stderr: &str, subcommand: &str) -> UserError {
    let text = stderr.to_lowercase();
    let command = Some(format!("git {subcommand}"));

    let (summary, hint) = if text.contains("could not resolve head")
        || text.contains("unborn")
        // Git versions word the same condition differently.
        || text.contains("does not have any commits yet")
        || text.contains("ambiguous argument 'head'")
        || text.contains("failed to resolve 'head'")
    {
        ("This repository has no commits yet.".to_string(), None)
    } else if text.contains("corrupt patch") {
        (
            "Git could not apply that selection. Try selecting whole lines that are changes."
                .to_string(),
            None,
        )
    } else if text.contains("index.lock") {
        (
            "Another Git process is running in this repository.".to_string(),
            Some(
                "If no Git process is running, remove the stale .git/index.lock file and try again."
                    .to_string(),
            ),
        )
    } else if text.contains("not a git repository") {
        (
            "This folder is not inside a Git repository.".to_string(),
            None,
        )
    } else if text.contains("dubious ownership") || text.contains("safe.directory") {
        // Git names the untrusted repository in stderr; reuse that path in the
        // remedy so the hint can be run as printed. The detail keeps the full
        // output, which is where the path lives when the wording differs.
        let path = stderr
            .split_once("repository at '")
            .and_then(|(_, rest)| rest.split_once('\''))
            .map(|(path, _)| path)
            .unwrap_or("<path>");
        return UserError {
            summary: "Git does not trust the owner of this repository.".to_string(),
            hint: Some(format!(
                "If you trust its owner, allow it: git config --global --add safe.directory {path}"
            )),
            detail: Some(stderr.trim_end().to_string()),
            command,
        };
    } else if text.contains("would be overwritten") {
        (
            "Your local changes would be overwritten. Commit, stash or discard them first."
                .to_string(),
            None,
        )
    } else if text.contains("non-fast-forward") || text.contains("rejected") {
        (
            "The remote has commits you do not have. Fetch or pull first.".to_string(),
            None,
        )
    } else if text.contains("authentication failed") || text.contains("permission denied") {
        (
            "Git could not authenticate with the remote.".to_string(),
            None,
        )
    } else if text.contains("conflict") {
        (
            CONFLICT_SUMMARY.to_string(),
            Some(CONFLICT_HINT.to_string()),
        )
    } else if text.contains("pathspec") && text.contains("did not match any files") {
        (
            "The requested file is no longer available to Git.".to_string(),
            Some("Refresh the status view and try again.".to_string()),
        )
    } else {
        // No dedicated explanation matched: name Git's own first stderr line
        // and point at the process log, which keeps the full command output.
        let first = stderr.lines().map(str::trim).find(|line| !line.is_empty());
        let summary = match first {
            Some(line) => format!("`git {subcommand}` failed. {line}"),
            None => format!("`git {subcommand}` failed."),
        };
        return UserError {
            summary,
            hint: Some(format!(
                "Check the process log (open.process-log; Shift+4 in the status view) for the full `git {subcommand}` output."
            )),
            detail: Some(stderr.trim_end().to_string()),
            command,
        };
    };

    UserError {
        summary,
        hint,
        detail: None,
        command,
    }
}

impl Effect {
    /// Build an error notification from a structured Git failure.
    pub fn from_git_failure(failure: &GitFailure) -> Effect {
        if failure.subcommand == "commit"
            && failure.stderr.lines().any(|line| {
                matches!(
                    line.trim(),
                    "Aborting commit due to empty commit message."
                        | "Aborting commit; you did not edit the message."
                )
            })
        {
            return Effect::message(MessageLevel::Info, EMPTY_COMMIT_MESSAGE);
        }
        let user = failure.user_error();
        Effect::Message {
            level: MessageLevel::Error,
            text: user.summary,
            hint: user.hint,
            detail: user.detail,
        }
    }

    /// The error effect for `err`, or `None` when it is an internal fault.
    pub fn from_error(err: &Error) -> Option<Effect> {
        err.git.as_deref().map(Effect::from_git_failure)
    }
}

impl GitFailure {
    /// Explain this failure to the user, including the full command line.
    pub fn user_error(&self) -> UserError {
        let mut user = map_git_failure(self.exit_code, &self.stderr, &self.subcommand);
        user.command = Some(format!("git {}", self.args.join(" ")));
        if let Some(warning) = &self.warning {
            user.hint = Some(match user.hint {
                Some(hint) => format!("{hint} {warning}"),
                None => warning.clone(),
            });
        }
        user
    }
}

/// The effect list for a mutation outcome.
///
/// A Git failure is not a request failure: the caller still gets a status.
pub fn effects_for_result(result: Result<bool>) -> Result<Vec<Effect>> {
    match result {
        Ok(true) => Ok(Vec::new()),
        Ok(false) => Ok(vec![Effect::message(
            MessageLevel::Info,
            crate::patch::NO_CHANGED_LINES,
        )]),
        Err(err) if err.kind == ErrorKind::HunkNotFound => {
            Ok(vec![Effect::message(MessageLevel::Warn, HUNK_CHANGED)])
        }
        Err(err) => match Effect::from_error(&err) {
            Some(effect) => Ok(vec![effect]),
            None => Err(err),
        },
    }
}
