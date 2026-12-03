//! The editor bridge (§3.10).
//!
//! Git cannot open an editor itself: it runs a helper process, which joins the
//! server over a Unix socket, forwards the file Git wants edited, and blocks
//! until validated semantic confirmation, saved-file close or cancellation. All state
//! stays here in the server; the helper only connects, forwards and exits.
//!
//! Three parties share [`EditRegistry`] through a process-global map keyed by
//! opaque run: the worker that spawns Git (creates the entry), the socket
//! listener (takes the reply receiver, sends `editDocument`, answers the
//! helper) and the ordered confirmation/cancellation handlers (validate and reply).

use crate::git::GitRepo;
use crate::protocol::{EditDocumentMode, Effect};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{mpsc as std_mpsc, Arc, Mutex, OnceLock};

/// Bounded commit-message synchronization and validated native-file writeback.
#[cfg(unix)]
pub mod draft;

/// Advisory commit-message lint and Signed-off-by trailer helpers.
pub mod lint;

/// Bounded per-repository commit-message history, independent of Git log.
mod history;

/// Environment variable carrying the bridge socket path to Git and the helper.
pub const SOCKET_ENV: &str = "MAGIT_LSP_SOCKET";
/// Environment variable carrying the pending edit id to Git and the helper.
pub const EDIT_ID_ENV: &str = "MAGIT_LSP_EDIT_ID";
/// Private one-shot credential inherited by the spawned Git editor helper.
pub const HELPER_TOKEN_ENV: &str = "MAGIT_LSP_HELPER_TOKEN";
/// Reusable, admission-only credential for a bounded sequence of editor helpers.
pub const EDIT_SCOPE_ENV: &str = "MAGIT_LSP_EDIT_SCOPE";
/// The kind the helper reports for Git's commit message file.
pub const COMMIT_MESSAGE_KIND: &str = "commit-message";
/// The helper kind Git uses for an interactive rebase todo file.
pub const REBASE_TODO_KIND: &str = "rebase-todo";

/// Helper document kind and its independent completion policy.
///
/// This shared identity compiles on every platform so callers and the
/// unsupported-platform registry stubs agree on it even where the Unix-only
/// draft implementation is absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftKind {
    /// Git commit message file, with saved-file close support.
    CommitMessage,
    /// Interactive rebase todo file, resolved only by explicit intent.
    RebaseTodo,
}

impl DraftKind {
    /// Wire name reported by the editor helper.
    pub fn wire_name(self) -> &'static str {
        match self {
            Self::CommitMessage => COMMIT_MESSAGE_KIND,
            Self::RebaseTodo => REBASE_TODO_KIND,
        }
    }
}

/// The helper's hello: one JSON line naming the file Git wants edited.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct EditHello {
    #[serde(default)]
    edit_id: String,
    #[serde(default)]
    token: String,
    #[serde(default)]
    scope: Option<String>,
    path: String,
    kind: String,
}

/// Git's askpass hello: one JSON line carrying the prompt to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct AskpassHello {
    prompt: String,
}

/// The first line a helper sends: either an edit or an askpass request.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(untagged)]
enum BridgeHello {
    Edit(EditHello),
    Askpass(AskpassHello),
}

/// The answer the helper waits for; `ok: false` (or `abort: true`) aborts Git.
#[derive(Debug, Deserialize)]
struct HelperReply {
    #[serde(default)]
    ok: bool,
    #[serde(default)]
    secret: Option<String>,
}

/// How a pending edit was resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reply {
    Ok,
    Abort,
}

struct EditEntry {
    /// The repository (session) that spawned the blocking Git process.
    repo_path: String,
    /// The command thread answers through this; the listener holds the other end.
    replies: std_mpsc::Sender<Reply>,
    /// Taken by the listener once the helper joins, then blocked on.
    waiting: Option<std_mpsc::Receiver<Reply>>,
    #[cfg(unix)]
    draft: draft::Draft,
    owner: String,
    completed: std_mpsc::Receiver<bool>,
    completion: std_mpsc::Sender<bool>,
    scope_token: Option<String>,
}

#[cfg(all(test, unix))]
mod editor_history_tests {
    use super::*;
    use crate::protocol::{DraftFinishParams, DraftFinishReason};

    /// A Git repository whose path is already the canonical repository identity.
    ///
    /// Drafts remember the canonical root, and `pending_for` matches that exact
    /// identity, so the fixture must not hand out a noncanonical path: macOS
    /// temp roots are reported as `/var/...` but resolve as `/private/var/...`.
    fn repository() -> tempfile::TempDir {
        let base = std::fs::canonicalize(std::env::temp_dir()).unwrap();
        let dir = tempfile::tempdir_in(base).unwrap();
        assert!(std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(dir.path())
            .status()
            .unwrap()
            .success());
        std::fs::write(dir.path().join(".git/COMMIT_EDITMSG"), "initial\n").unwrap();
        dir
    }

    #[test]
    fn draft_kinds_bind_helper_kind_and_exact_target_and_todo_requires_explicit_intent() {
        let dir = repository();
        let repo = GitRepo::open(dir.path()).unwrap();
        let todo = repo.rebase_todo_path().unwrap();
        std::fs::create_dir_all(todo.parent().unwrap()).unwrap();
        std::fs::write(&todo, "pick deadbeef subject\n").unwrap();
        let commit = repo.commit_message_path().unwrap();
        let other = dir.path().join("other");
        std::fs::write(&other, "other\n").unwrap();

        for (kind, target, wrong_kind, right_kind) in [
            (
                DraftKind::CommitMessage,
                commit.as_path(),
                REBASE_TODO_KIND,
                COMMIT_MESSAGE_KIND,
            ),
            (
                DraftKind::RebaseTodo,
                todo.as_path(),
                COMMIT_MESSAGE_KIND,
                REBASE_TODO_KIND,
            ),
        ] {
            let mut draft = draft::Draft::for_kind(&repo, "owner", kind).unwrap();
            let repository = draft.repository().to_path_buf();
            let run = draft.run_id().to_string();
            let uri = draft.uri().to_string();
            let context = draft::DraftContext {
                owner: "owner",
                run_id: &run,
                uri: &uri,
                repository: &repository,
            };
            let token = draft.helper_token().to_string();
            assert!(draft
                .accept_helper(context, &token, wrong_kind, target)
                .is_err());
            assert!(draft
                .accept_helper(context, &token, right_kind, &other)
                .is_err());
            assert!(draft
                .accept_helper(context, &token, right_kind, target)
                .is_ok());
            if kind == DraftKind::RebaseTodo {
                draft
                    .did_open(context, 1, b"pick deadbeef subject\n")
                    .unwrap();
                assert!(draft
                    .finish(context, 1, DraftFinishReason::NormalClose)
                    .is_err());
                assert_eq!(
                    std::fs::read_to_string(&todo).unwrap(),
                    "pick deadbeef subject\n"
                );
                draft
                    .did_change(context, 2, b"drop deadbeef subject\n")
                    .unwrap();
                assert_eq!(
                    draft
                        .finish(context, 2, DraftFinishReason::Confirm)
                        .unwrap(),
                    Reply::Ok
                );
                assert_eq!(
                    std::fs::read_to_string(&todo).unwrap(),
                    "drop deadbeef subject\n"
                );
            }
        }

        let mut draft = draft::Draft::for_kind(&repo, "owner", DraftKind::RebaseTodo).unwrap();
        let repository = draft.repository().to_path_buf();
        let run = draft.run_id().to_string();
        let uri = draft.uri().to_string();
        let context = draft::DraftContext {
            owner: "owner",
            run_id: &run,
            uri: &uri,
            repository: &repository,
        };
        assert_eq!(draft.abort(context).unwrap(), Reply::Abort);
    }

    #[test]
    fn helper_target_accepts_a_symlinked_alias_of_the_expected_file() {
        let dir = repository();
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(dir.path(), &alias).unwrap();
        let repo = GitRepo::open(dir.path()).unwrap();
        let expected = repo.commit_message_path().unwrap();
        let supplied = alias.join(".git/COMMIT_EDITMSG");
        assert_ne!(supplied, expected);
        assert_eq!(std::fs::canonicalize(&supplied).unwrap(), expected);

        let mut draft = draft::Draft::for_kind(&repo, "owner", DraftKind::CommitMessage).unwrap();
        let repository = draft.repository().to_path_buf();
        let run = draft.run_id().to_string();
        let uri = draft.uri().to_string();
        let context = draft::DraftContext {
            owner: "owner",
            run_id: &run,
            uri: &uri,
            repository: &repository,
        };
        let token = draft.helper_token().to_string();
        draft
            .accept_helper(context, &token, COMMIT_MESSAGE_KIND, &supplied)
            .unwrap();
    }

    fn opened(registry: &EditRegistry, repo: &Path) -> (String, String) {
        let run = registry
            .create(repo.to_str().unwrap(), "owner", DraftKind::CommitMessage)
            .unwrap();
        let uri = registry.lock()[&run].draft.uri().to_string();
        registry
            .apply("owner", &run, &uri, |draft, context| {
                let token = draft.helper_token().to_string();
                draft.accept_helper(
                    context,
                    &token,
                    COMMIT_MESSAGE_KIND,
                    &repo.join(".git/COMMIT_EDITMSG"),
                )?;
                draft.did_open(context, 1, b"initial\n")
            })
            .unwrap();
        (run, uri)
    }

    fn retained(registry: &EditRegistry, repo: &Path) -> Vec<String> {
        registry
            .history
            .lock()
            .unwrap()
            .get(&std::fs::canonicalize(repo).unwrap())
            .map(|history| history.entries().iter().cloned().collect())
            .unwrap_or_default()
    }

    #[test]
    fn todo_registry_runs_never_retain_commit_history() {
        let registry = EditRegistry::new();
        let dir = repository();
        let repo = GitRepo::open(dir.path()).unwrap();
        let (commit_run, commit_uri) = opened(&registry, dir.path());
        registry
            .apply("owner", &commit_run, &commit_uri, |draft, context| {
                draft.did_change(context, 2, b"existing commit history\n")?;
                draft.save(context, 2)?;
                Ok(())
            })
            .unwrap();
        assert!(registry.resolve(&commit_run, Reply::Abort));
        let existing_history = retained(&registry, dir.path());
        assert!(!existing_history.is_empty());
        let target = repo.rebase_todo_path().unwrap();
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(&target, "pick deadbeef subject\n").unwrap();
        let run = registry
            .create(dir.path().to_str().unwrap(), "owner", DraftKind::RebaseTodo)
            .unwrap();
        let uri = registry.lock()[&run].draft.uri().to_string();
        let token = registry.lock()[&run].draft.helper_token().to_string();
        assert!(registry
            .apply("owner", &run, &uri, |draft, context| {
                assert!(draft
                    .accept_helper(context, &token, COMMIT_MESSAGE_KIND, &target)
                    .is_err());
                assert!(draft
                    .accept_helper(
                        context,
                        &token,
                        REBASE_TODO_KIND,
                        &repo.commit_message_path()?
                    )
                    .is_err());
                draft.accept_helper(context, &token, REBASE_TODO_KIND, &target)?;
                draft.did_open(context, 1, b"pick deadbeef subject\n")?;
                draft.did_change(context, 2, b"drop deadbeef subject\n")?;
                draft.save(context, 2)?;
                Ok(())
            })
            .is_ok());
        assert!(registry.resolve(&run, Reply::Abort));
        assert_eq!(retained(&registry, dir.path()), existing_history);

        let confirm = registry
            .create(dir.path().to_str().unwrap(), "owner", DraftKind::RebaseTodo)
            .unwrap();
        let confirm_uri = registry.lock()[&confirm].draft.uri().to_string();
        registry
            .apply("owner", &confirm, &confirm_uri, |draft, context| {
                let token = draft.helper_token().to_string();
                draft.accept_helper(context, &token, REBASE_TODO_KIND, &target)?;
                draft.did_open(context, 1, b"pick deadbeef subject\n")?;
                draft.did_change(context, 2, b"drop deadbeef subject\n")?;
                draft.save(context, 2)?;
                Ok(())
            })
            .unwrap();
        registry.lock()[&confirm].completion.send(true).unwrap();
        registry
            .finish(
                "owner",
                &DraftFinishParams {
                    run_id: confirm,
                    uri: confirm_uri,
                    version: 2,
                    reason: DraftFinishReason::Confirm,
                },
            )
            .unwrap();
        assert_eq!(retained(&registry, dir.path()), existing_history);
    }

    fn joined(registry: &EditRegistry, repo: &Path) -> (String, String) {
        let run = registry
            .create(repo.to_str().unwrap(), "owner", DraftKind::CommitMessage)
            .unwrap();
        let uri = registry.lock()[&run].draft.uri().to_string();
        registry
            .apply("owner", &run, &uri, |draft, context| {
                let token = draft.helper_token().to_string();
                draft.accept_helper(
                    context,
                    &token,
                    COMMIT_MESSAGE_KIND,
                    &repo.join(".git/COMMIT_EDITMSG"),
                )
            })
            .unwrap();
        (run, uri)
    }

    #[test]
    fn saved_abort_and_finish_retention_are_repository_and_registry_isolated() {
        let registry = EditRegistry::new();
        let first = repository();
        let second = repository();
        let (run, uri) = opened(&registry, first.path());
        registry
            .apply("owner", &run, &uri, |draft, context| {
                draft.did_change(context, 2, b"saved abort\r\n# exact")?;
                draft.save(context, 2)?;
                draft.did_change(context, 3, b"unsaved never retained")
            })
            .unwrap();
        assert!(
            retained(&registry, first.path()).is_empty(),
            "save alone never retains"
        );
        assert!(registry.resolve(&run, Reply::Abort));
        assert!(
            !registry.resolve(&run, Reply::Abort),
            "terminal arbitration is once-only"
        );
        assert_eq!(
            retained(&registry, first.path()),
            ["saved abort\r\n# exact"]
        );

        let (run, uri) = opened(&registry, first.path());
        registry
            .apply("owner", &run, &uri, |draft, context| {
                draft.did_change(context, 2, b"confirmed even if Git later fails")
            })
            .unwrap();
        // Acknowledge helper completion without adding a production browsing API.
        registry.lock()[&run].completion.send(true).unwrap();
        registry
            .finish(
                "owner",
                &DraftFinishParams {
                    run_id: run,
                    uri,
                    version: 2,
                    reason: DraftFinishReason::Confirm,
                },
            )
            .unwrap();
        assert_eq!(
            retained(&registry, first.path()),
            [
                "saved abort\r\n# exact",
                "confirmed even if Git later fails"
            ]
        );
        assert_eq!(
            std::fs::read_to_string(first.path().join(".git/COMMIT_EDITMSG")).unwrap(),
            "confirmed even if Git later fails"
        );

        let (run, uri) = opened(&registry, second.path());
        registry
            .apply("owner", &run, &uri, |draft, context| {
                draft.did_change(context, 2, b"second repository")?;
                draft.save(context, 2).map(|_| ())
            })
            .unwrap();
        assert!(registry.resolve(&run, Reply::Abort));
        assert_eq!(retained(&registry, second.path()), ["second repository"]);
        assert_eq!(
            retained(&registry, first.path()),
            [
                "saved abort\r\n# exact",
                "confirmed even if Git later fails"
            ]
        );
        let (run, _) = opened(&registry, second.path());
        assert!(registry.resolve(&run, Reply::Abort));
        assert_eq!(
            retained(&registry, second.path()),
            ["second repository"],
            "unchanged template excluded"
        );
        assert!(
            retained(&EditRegistry::new(), first.path()).is_empty(),
            "server lifetime isolation"
        );
    }

    #[test]
    fn saved_file_close_retains_disk_not_unsaved_sync() {
        let registry = EditRegistry::new();
        let repo = repository();
        let (run, uri) = opened(&registry, repo.path());
        registry
            .apply("owner", &run, &uri, |draft, context| {
                draft.did_change(context, 2, b"unsaved")
            })
            .unwrap();
        std::fs::write(repo.path().join(".git/COMMIT_EDITMSG"), "native saved\n").unwrap();
        registry.lock()[&run].completion.send(true).unwrap();
        registry
            .finish(
                "owner",
                &DraftFinishParams {
                    run_id: run,
                    uri,
                    version: 2,
                    reason: DraftFinishReason::NormalClose,
                },
            )
            .unwrap();
        assert_eq!(retained(&registry, repo.path()), ["native saved\n"]);
    }

    #[test]
    fn delivery_guard_keeps_an_opened_draft_pending_through_a_symlinked_root() {
        let registry = EditRegistry::new();
        let dir = repository();
        let alias = dir.path().join("alias");
        std::os::unix::fs::symlink(dir.path(), &alias).unwrap();
        // A helper may reach the repository through a symlinked parent, as with
        // macOS `/var/...` versus `/private/var/...`; the draft still owns the
        // canonical identity and only that identity resolves its pending entry.
        let (run, uri) = joined(&registry, &alias);
        let _waiting = registry.lock().get_mut(&run).unwrap().waiting.take();
        let delivery = registry.begin_delivery(&run);
        registry
            .apply("owner", &run, &uri, |draft, context| {
                draft.did_open(context, 1, b"initial\n")
            })
            .unwrap();
        assert!(
            !registry.abort_unopened_delivery(&run, delivery),
            "an opened draft is never canceled by a late delivery failure"
        );
        assert_eq!(
            registry
                .pending_for("owner", dir.path().to_str().unwrap())
                .len(),
            1,
            "the opened draft stays pending for the canonical identity"
        );
        assert!(
            registry
                .pending_for("owner", alias.to_str().unwrap())
                .is_empty(),
            "a noncanonical path is not the repository identity"
        );
        assert!(registry.resolve(&run, Reply::Abort));
    }

    #[test]
    fn delivery_guard_aborts_only_the_current_unopened_delivery() {
        let registry = EditRegistry::new();
        let repo = repository();
        let (run, _uri) = joined(&registry, repo.path());
        let waiting = registry
            .lock()
            .get_mut(&run)
            .unwrap()
            .waiting
            .take()
            .unwrap();

        let superseded = registry.begin_delivery(&run);
        let current = registry.begin_delivery(&run);
        assert!(
            !registry.abort_unopened_delivery(&run, superseded),
            "a superseded delivery never cancels"
        );
        assert!(
            registry.abort_unopened_delivery(&run, current),
            "the current unopened delivery cancels"
        );
        assert_eq!(
            waiting.recv_timeout(std::time::Duration::from_secs(2)),
            Ok(Reply::Abort),
            "the helper is released"
        );
        assert!(
            !registry.abort_unopened_delivery(&run, current),
            "cancellation is once-only"
        );
        assert!(
            !registry.abort_unopened_delivery("missing", 1),
            "an unknown run never cancels"
        );

        // An opened draft is never canceled by a late delivery failure, even
        // when its delivery identity is still the current one: record the
        // delivery before the exact didOpen so only the opened state can save
        // the run, not a replacement identity.
        let (run, uri) = joined(&registry, repo.path());
        let _waiting = registry.lock().get_mut(&run).unwrap().waiting.take();
        let delivery = registry.begin_delivery(&run);
        registry
            .apply("owner", &run, &uri, |draft, context| {
                draft.did_open(context, 1, b"initial\n")
            })
            .unwrap();
        assert!(!registry.abort_unopened_delivery(&run, delivery));
        assert_eq!(
            registry
                .pending_for("owner", repo.path().to_str().unwrap())
                .len(),
            1,
            "the opened draft stays pending"
        );
        assert!(registry.resolve(&run, Reply::Abort));
    }
}

/// The process-global map of edits Git is waiting on.
pub struct EditRegistry {
    entries: Mutex<HashMap<String, EditEntry>>,
    history: Mutex<HashMap<PathBuf, history::History>>,
    /// The current Plain edit-document delivery identity per run, in its own
    /// lock so a delivery can be recorded while the lifecycle lock is held.
    deliveries: Mutex<HashMap<String, u64>>,
    next_delivery: std::sync::atomic::AtomicU64,
    scopes: Mutex<HashMap<String, EditScopeState>>,
}

struct EditScopeState {
    owner: String,
    repo_path: String,
    active: bool,
    on_admit: Arc<dyn Fn(&str) + Send + Sync>,
    on_release: Arc<dyn Fn(&str) + Send + Sync>,
}

/// Admission credential for sequential fresh editor runs; revoke on operation exit.
/// This reusable bearer credential admits helpers only and never confirms drafts.
pub struct EditScope {
    token: String,
}

fn opaque_scope_id() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| Error::new(error.to_string()))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

impl Drop for EditScope {
    fn drop(&mut self) {
        registry().revoke_scope(&self.token);
    }
}

struct ScopeInvocation {
    token: String,
    run_id: Option<String>,
}

impl Drop for ScopeInvocation {
    fn drop(&mut self) {
        let on_release = registry()
            .scopes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_mut(&self.token)
            .map(|scope| {
                scope.active = false;
                scope.on_release.clone()
            });
        if let Some(run_id) = self.run_id.take() {
            registry().resolve(&run_id, Reply::Abort);
            if let Some(on_release) = on_release {
                on_release(&run_id);
            }
        }
    }
}

impl EditScope {
    /// Credential for inherited helper environment; admission only, never confirmation.
    pub fn credential(&self) -> &str {
        &self.token
    }

    /// Close admission and abort any active editor run immediately.
    pub fn revoke(&self) {
        registry().revoke_scope(&self.token);
    }
}

/// One registry-owned pending draft identity and exact issued URI.
#[cfg(unix)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingDraft {
    /// Stable server-issued run identity.
    pub run_id: String,
    /// Exact URI issued for the run.
    pub uri: String,
}

impl EditRegistry {
    fn new() -> Self {
        Self {
            entries: Mutex::new(HashMap::new()),
            history: Mutex::new(HashMap::new()),
            deliveries: Mutex::new(HashMap::new()),
            next_delivery: std::sync::atomic::AtomicU64::new(0),
            scopes: Mutex::new(HashMap::new()),
        }
    }

    /// Create an admission-only scope bound to one owner and canonical repository.
    #[cfg(unix)]
    pub fn scope(&self, repo_path: &str, owner: &str) -> Result<EditScope> {
        self.scope_with_lifecycle(repo_path, owner, Arc::new(|_| {}), Arc::new(|_| {}))
    }

    /// Create an admission-only scope; managed editor scopes require Unix.
    #[cfg(not(unix))]
    pub fn scope(&self, _repo_path: &str, _owner: &str) -> Result<EditScope> {
        Err(Error::new("managed commit drafts require Unix"))
    }

    /// Create a scope whose fresh runs notify worker-owned configuration lifecycle hooks.
    #[cfg(unix)]
    pub fn scope_with_lifecycle(
        &self,
        repo_path: &str,
        owner: &str,
        on_admit: Arc<dyn Fn(&str) + Send + Sync>,
        on_release: Arc<dyn Fn(&str) + Send + Sync>,
    ) -> Result<EditScope> {
        let repo = GitRepo::open(repo_path)?;
        let token = opaque_scope_id()?;
        self.scopes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(
                token.clone(),
                EditScopeState {
                    owner: owner.to_string(),
                    repo_path: repo.root().to_string_lossy().into_owned(),
                    active: false,
                    on_admit,
                    on_release,
                },
            );
        Ok(EditScope { token })
    }

    /// Create a lifecycle scope; managed editor scopes require Unix.
    #[cfg(not(unix))]
    pub fn scope_with_lifecycle(
        &self,
        _repo_path: &str,
        _owner: &str,
        _on_admit: Arc<dyn Fn(&str) + Send + Sync>,
        _on_release: Arc<dyn Fn(&str) + Send + Sync>,
    ) -> Result<EditScope> {
        Err(Error::new("managed commit drafts require Unix"))
    }

    fn revoke_scope(&self, token: &str) {
        if let Some(scope) = self
            .scopes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(token)
        {
            if scope.active {
                self.abort_scope_runs(token);
            }
        }
    }

    fn abort_scope_runs(&self, token: &str) {
        let ids: Vec<String> = self
            .lock()
            .iter()
            .filter(|(_, e)| e.scope_token.as_deref() == Some(token))
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            self.resolve(&id, Reply::Abort);
        }
    }

    /// Allocate a draft before Git, bound to a trusted connection and repository.
    #[cfg(unix)]
    pub fn create(&self, repo_path: &str, owner: &str, kind: DraftKind) -> Result<String> {
        let repo = GitRepo::open(repo_path)?;
        let draft = draft::Draft::for_kind(&repo, owner, kind)?;
        let edit_id = draft.run_id().to_string();
        let (replies, waiting) = std_mpsc::channel();
        let (completion, completed) = std_mpsc::channel();
        self.lock().insert(
            edit_id.clone(),
            EditEntry {
                repo_path: repo_path.to_string(),
                replies,
                waiting: Some(waiting),
                draft,
                owner: owner.to_string(),
                completed,
                completion,
                scope_token: None,
            },
        );
        Ok(edit_id)
    }

    /// Managed drafts require the Unix helper/validated file-descriptor boundary.
    #[cfg(not(unix))]
    pub fn create(&self, _repo_path: &str, _owner: &str, _kind: DraftKind) -> Result<String> {
        Err(Error::new("managed commit drafts require Unix"))
    }

    /// Apply an operation under the registry's sole lifecycle lock. Repository
    /// and owner come from trusted server state, never client parameters.
    #[cfg(unix)]
    pub fn apply<T>(
        &self,
        owner: &str,
        run_id: &str,
        uri: &str,
        action: impl FnOnce(&mut draft::Draft, draft::DraftContext<'_>) -> Result<T>,
    ) -> Result<T> {
        let mut entries = self.lock();
        let entry = entries
            .get_mut(run_id)
            .ok_or_else(|| Error::new("Commit draft run is not pending"))?;
        let repository = entry.draft.repository().to_path_buf();
        let result = action(
            &mut entry.draft,
            draft::DraftContext {
                owner,
                run_id,
                uri,
                repository: &repository,
            },
        )?;
        if entry.draft.is_terminal() {
            let entry = entries.remove(run_id).unwrap();
            self.forget_delivery(run_id);
            entry
                .replies
                .send(Reply::Ok)
                .map_err(|_| Error::new("Commit draft helper disconnected"))?;
            drop(entries);
            if entry
                .completed
                .recv_timeout(std::time::Duration::from_secs(2))
                != Ok(true)
            {
                return Err(Error::new("Commit draft helper did not accept completion"));
            }
        }
        Ok(result)
    }

    /// Resolve the exact issued URI on this connection for standard LSP sync.
    #[cfg(unix)]
    pub fn run_for_uri(&self, owner: &str, uri: &str) -> Result<String> {
        self.lock()
            .iter()
            .find(|(_, entry)| entry.owner == owner && entry.draft.uri() == uri)
            .map(|(id, _)| id.clone())
            .ok_or_else(|| Error::new("Commit draft URI is not pending on this connection"))
    }

    /// Resolve the repository key of the pending draft for this URI on this
    /// connection, for publication-order coordination.
    #[cfg(unix)]
    pub fn repo_for_uri(&self, owner: &str, uri: &str) -> Result<String> {
        self.lock()
            .iter()
            .find(|(_, entry)| entry.owner == owner && entry.draft.uri() == uri)
            .map(|(_, entry)| entry.repo_path.clone())
            .ok_or_else(|| Error::new("Commit draft URI is not pending on this connection"))
    }

    /// Snapshot pending draft identities for one trusted owner and repository.
    #[cfg(unix)]
    pub fn pending_for(&self, owner: &str, repo_path: &str) -> Vec<PendingDraft> {
        let mut pending: Vec<_> = self
            .lock()
            .iter()
            .filter(|(_, entry)| {
                entry.owner == owner
                    && entry.draft.repository() == Path::new(repo_path)
                    && !entry.draft.is_terminal()
            })
            .map(|(run_id, entry)| PendingDraft {
                run_id: run_id.clone(),
                uri: entry.draft.uri().to_string(),
            })
            .collect();
        pending.sort_by(|left, right| left.run_id.cmp(&right.run_id));
        pending
    }
    /// No editor-helper file synchronization is available outside Unix yet.
    #[cfg(not(unix))]
    pub fn run_for_uri(&self, _owner: &str, _uri: &str) -> Result<String> {
        Err(Error::new("commit message editing requires Unix"))
    }

    /// No editor-helper file synchronization is available outside Unix yet.
    #[cfg(not(unix))]
    pub fn repo_for_uri(&self, _owner: &str, _uri: &str) -> Result<String> {
        Err(Error::new("commit message editing requires Unix"))
    }

    /// Report rejected synchronization through existing effects, re-presenting
    /// only the same still-pending run after a failed native close.
    pub(crate) fn notification_failure(
        &self,
        owner: &str,
        run_id: &str,
        uri: &str,
        message: String,
        reopen: bool,
        emit: impl FnOnce(Vec<Effect>),
    ) {
        #[cfg(unix)]
        {
            let entries = self.lock();
            let Some(entry) = entries.get(run_id) else {
                return;
            };
            if entry.owner != owner || entry.draft.uri() != uri || entry.draft.is_terminal() {
                return;
            }
            let mut effects = vec![Effect::message(
                crate::protocol::MessageLevel::Error,
                format!(
                    "commit draft: {message}. Your text is retained; retry or abort explicitly."
                ),
            )];
            if reopen {
                if let Some(snapshot) = entry.draft.live() {
                    let metadata = edit_document_metadata(COMMIT_MESSAGE_KIND);
                    effects.push(Effect::EditDocument {
                        run_id: run_id.to_string(),
                        uri: uri.to_string(),
                        text: snapshot.text().to_string(),
                        version: snapshot.version(),
                        kind: COMMIT_MESSAGE_KIND.to_string(),
                        title: metadata.title.to_string(),
                        mode: EditDocumentMode::RealFile,
                        scope: metadata.scope.to_string(),
                    });
                }
            }
            // Queue while holding the lifecycle lock: terminal progress cannot
            // overtake this recovery and resurrect an already-completed run.
            emit(effects);
        }
        #[cfg(not(unix))]
        let _ = (owner, run_id, uri, message, reopen, emit);
    }

    /// Retain only a validated submitted checkpoint, before Git's eventual result.
    /// A retention warning never converts a successful submission into an abort.
    #[cfg(unix)]
    pub(crate) fn finish(
        &self,
        owner: &str,
        p: &crate::protocol::DraftFinishParams,
    ) -> Result<Option<String>> {
        self.apply(owner, &p.run_id, &p.uri, |draft, context| {
            draft.finish(context, p.version, p.reason)?;
            if draft.kind() != DraftKind::CommitMessage {
                return Ok(None);
            }
            let mut histories = self.history.lock().unwrap_or_else(|p| p.into_inner());
            Ok(histories
                .entry(context.repository.to_path_buf())
                .or_default()
                .retain(draft.saved().unwrap().text(), draft.initial().unwrap())
                .err()
                .map(|error| error.to_string()))
        })
    }

    /// Private credential for Git's environment; never exposed on the LSP wire.
    fn helper_token(&self, edit_id: &str) -> Result<String> {
        #[cfg(unix)]
        if let Some(entry) = self.lock().get(edit_id) {
            return Ok(entry.draft.helper_token().to_string());
        }
        Err(Error::new("Commit draft run is not pending"))
    }

    /// Abort and drop a pending run. Unvalidated `Ok` release is always rejected.
    pub fn resolve(&self, edit_id: &str, reply: Reply) -> bool {
        // Successful release is possible only through validated draft.finish.
        if reply == Reply::Ok {
            return false;
        }
        let entry = self.lock().remove(edit_id);
        self.forget_delivery(edit_id);
        match entry {
            Some(entry) => {
                // Only a Unix draft carries validated saved-file text to retain.
                #[cfg(unix)]
                if reply == Reply::Abort {
                    self.retain_saved(&entry.draft);
                }
                let _ = entry.replies.send(reply);
                true
            }
            None => false,
        }
    }

    /// Expire a pending run the client never opened: drop the entry, keep its
    /// saved history and release the Git helper with an abort reply.
    ///
    /// Return whether this call actually canceled the run. A terminal or already
    /// opened run is left untouched.
    #[cfg(unix)]
    pub fn expire_unopened(&self, edit_id: &str) -> bool {
        let entry = {
            let mut entries = self.lock();
            let Some(entry) = entries.get(edit_id) else {
                return false;
            };
            if entry.draft.is_terminal() || entry.draft.opened() {
                return false;
            }
            self.forget_delivery(edit_id);
            entries.remove(edit_id).expect("entry was just read")
        };
        self.retain_saved(&entry.draft);
        let _ = entry.replies.send(Reply::Abort);
        true
    }

    /// Record a new Plain edit-document delivery for `edit_id` and return its
    /// identity.
    ///
    /// The lifecycle lock may already be held by the emitter that delivers a
    /// draft, so this never takes it: a late result compares this identity
    /// under that lock before it may abort the run.
    pub fn begin_delivery(&self, edit_id: &str) -> u64 {
        let delivery = self
            .next_delivery
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        self.deliveries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(edit_id.to_string(), delivery);
        delivery
    }

    /// Abort only the current, unopened, nonterminal delivery of `edit_id` and
    /// report whether this call canceled the run.
    ///
    /// A result for a superseded delivery, an opened draft or a terminal run is
    /// ignored. The identity check, the draft-state check and the removal all
    /// happen under the lifecycle lock, so a later `didOpen` or replacement
    /// delivery can never be canceled by an earlier delivery's late failure.
    #[cfg(unix)]
    pub fn abort_unopened_delivery(&self, edit_id: &str, delivery: u64) -> bool {
        let mut entries = self.lock();
        let mut deliveries = self
            .deliveries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        // Both locks stay held across the identity check and the removal, so a
        // replacement delivery can never be recorded between them and a run a
        // `didOpen` just opened can never be canceled by a stale result.
        if deliveries.get(edit_id).copied() != Some(delivery) {
            return false;
        }
        let canceled = match entries.get(edit_id) {
            Some(entry) if !entry.draft.is_terminal() && !entry.draft.opened() => {
                Some(entries.remove(edit_id).expect("entry was just read"))
            }
            _ => None,
        };
        deliveries.remove(edit_id);
        drop(deliveries);
        drop(entries);
        let Some(entry) = canceled else {
            return false;
        };
        // Same release as expiry: keep saved history, then let Git abort.
        self.retain_saved(&entry.draft);
        let _ = entry.replies.send(Reply::Abort);
        true
    }

    /// No managed drafts exist outside Unix, so no delivery can be aborted.
    #[cfg(not(unix))]
    pub fn abort_unopened_delivery(&self, _edit_id: &str, _delivery: u64) -> bool {
        false
    }

    /// No managed drafts exist outside Unix, so nothing can expire.
    #[cfg(not(unix))]
    pub fn expire_unopened(&self, _edit_id: &str) -> bool {
        false
    }

    #[cfg(unix)]
    fn retain_saved(&self, draft: &draft::Draft) {
        if draft.kind() != DraftKind::CommitMessage {
            return;
        }
        if let (Some(saved), Some(initial)) = (draft.saved(), draft.initial()) {
            let mut histories = self.history.lock().unwrap_or_else(|p| p.into_inner());
            let _ = histories
                .entry(draft.repository().to_path_buf())
                .or_default()
                .retain(saved.text(), initial);
        }
    }

    /// Forget an edit that finished or will never reach a helper.
    pub fn remove(&self, edit_id: &str) {
        self.lock().remove(edit_id);
        self.forget_delivery(edit_id);
    }

    /// Forget the recorded Plain delivery identity of a run whose lifecycle ended.
    fn forget_delivery(&self, edit_id: &str) {
        self.deliveries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(edit_id);
    }

    /// Abort every pending edit: the client is gone, so Git must never hang.
    ///
    /// A helper that already connected receives the abort reply and Git aborts
    /// (§3.10 step 7); an entry no helper connected to is dropped, so the
    /// helper fails fast once it finally connects.
    pub fn abort_all(&self) {
        let ids: Vec<String> = self.lock().keys().cloned().collect();
        for edit_id in ids {
            self.resolve(&edit_id, Reply::Abort);
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, EditEntry>> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

/// The edit registry every commit worker and confirm/cancel shares.
pub fn registry() -> &'static EditRegistry {
    static REGISTRY: OnceLock<EditRegistry> = OnceLock::new();
    REGISTRY.get_or_init(EditRegistry::new)
}

/// How the listener hands an effect to the server's writer.
pub type EffectEmitter = Arc<dyn Fn(Vec<Effect>) + Send + Sync>;

/// How the listener asks the client for an askpass answer; `None` cancels.
pub type AskpassPrompt = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

static SOCKET: OnceLock<Option<PathBuf>> = OnceLock::new();

/// Bind the bridge socket and start accepting helpers, once per process.
pub fn start_listener(emitter: EffectEmitter, askpass: AskpassPrompt) -> Option<&'static Path> {
    SOCKET
        .get_or_init(|| match bind_listener(emitter, askpass) {
            Ok(path) => Some(path),
            Err(error) => {
                tracing::warn!(%error, "editor bridge unavailable");
                None
            }
        })
        .as_deref()
}

/// The bridge socket path, when the listener was started.
pub fn socket_path() -> Option<&'static Path> {
    SOCKET.get().and_then(|path| path.as_deref())
}

/// Run `git commit` with the helper as its editor and return the committed
/// message, read back from `git log -1 --format=%B`. Repository discovery is
/// not a cancellation target; only the commit inherits the caller's handle.
pub fn commit(
    repo_path: &str,
    edit_id: &str,
    socket: &Path,
    operation: &crate::git::CommitOperation,
) -> Result<crate::git::CommitOutcome> {
    let repo = crate::runner::with_cancel(None, || GitRepo::open(repo_path))?;
    let env = registered_editor_environment(edit_id, socket, operation, &repo)?;
    let args = operation.argv();
    let env = env
        .iter()
        .map(|(key, value)| (*key, value.as_str()))
        .collect::<Vec<_>>();
    repo.commit(&args.iter().map(String::as_str).collect::<Vec<_>>(), &env)
}

/// Execute a typed repository operation using the registered editor bridge.
pub fn execute_operation(
    repo_path: &str,
    edit_id: &str,
    socket: &Path,
    operation: &crate::git::RepositoryOperation,
    executable: &Path,
) -> Result<crate::git::RepositoryOperationOutcome> {
    execute_operation_scoped(repo_path, edit_id, socket, operation, executable, None)
}

/// Execute a typed repository operation with optional bounded fresh-editor admission.
pub fn execute_operation_scoped(
    repo_path: &str,
    edit_id: &str,
    socket: &Path,
    operation: &crate::git::RepositoryOperation,
    executable: &Path,
    scope: Option<&EditScope>,
) -> Result<crate::git::RepositoryOperationOutcome> {
    match operation {
        crate::git::RepositoryOperation::Commit(operation) => {
            commit(repo_path, edit_id, socket, operation)
                .map(crate::git::RepositoryOperationOutcome::Commit)
        }
        crate::git::RepositoryOperation::InstantRebase(authority) => {
            let repo = crate::runner::with_cancel(None, || GitRepo::open(repo_path))?;
            let env = match scope {
                Some(scope) => scoped_editor_environment(scope, socket, executable),
                None => Vec::new(),
            };
            let env = env
                .iter()
                .map(|(key, value)| (*key, value.as_str()))
                .collect::<Vec<_>>();
            Ok(crate::git::RepositoryOperationOutcome::InstantRebase(
                authority.execute(&repo, executable, &env),
            ))
        }
        crate::git::RepositoryOperation::PreparedRebase(plan) => {
            let repo = crate::runner::with_cancel(None, || GitRepo::open(repo_path))?;
            let env = match scope {
                Some(scope) => scoped_editor_environment(scope, socket, executable),
                None => Vec::new(),
            };
            let env = env
                .iter()
                .map(|(key, value)| (*key, value.as_str()))
                .collect::<Vec<_>>();
            let result = match plan.launch_outcome(&repo, executable, &env)? {
                crate::rebase_plan::LaunchOutcome::Started(result) => result,
            };
            Ok(crate::git::RepositoryOperationOutcome::PreparedRebase(
                result,
            ))
        }
    }
}

fn scoped_editor_environment(
    scope: &EditScope,
    socket: &Path,
    executable: &Path,
) -> Vec<(&'static str, String)> {
    let editor = format!(
        "{} --editor-helper",
        shell_quote(&executable.to_string_lossy())
    );
    vec![
        ("GIT_EDITOR", editor.clone()),
        ("EDITOR", editor.clone()),
        ("VISUAL", editor),
        (SOCKET_ENV, socket.to_string_lossy().into_owned()),
        (EDIT_SCOPE_ENV, scope.credential().to_string()),
    ]
}

fn registered_editor_environment(
    edit_id: &str,
    socket: &Path,
    operation: &crate::git::CommitOperation,
    repo: &GitRepo,
) -> Result<Vec<(&'static str, String)>> {
    let editor = helper_invocation()?;
    let socket = socket.to_string_lossy();
    let token = registry().helper_token(edit_id)?;
    let committer_date = match operation {
        crate::git::CommitOperation::Extend(_) | crate::git::CommitOperation::Reword(_) => {
            Some(repo.head_committer_date()?)
        }
        _ => None,
    };
    let mut env = vec![
        ("GIT_EDITOR", editor.clone()),
        ("EDITOR", editor.clone()),
        ("VISUAL", editor.clone()),
        (SOCKET_ENV, socket.into_owned()),
        (EDIT_ID_ENV, edit_id.to_string()),
        (HELPER_TOKEN_ENV, token),
    ];
    if let Some(date) = &committer_date {
        env.push(("GIT_COMMITTER_DATE", date.clone()));
    }
    Ok(env)
}

/// The helper subcommand: forward the file Git passed, then wait for a reply.
///
/// Returns whether the client confirmed; the caller maps `false` to exit 1 so
/// Git aborts the operation.
pub fn run_helper(file: &str) -> Result<bool> {
    #[cfg(unix)]
    {
        unix_helper(file)
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        Err(Error::new(
            "the editor bridge needs a Unix socket; this build has none",
        ))
    }
}

/// The askpass helper: forward Git's prompt and return the secret, if any.
///
/// The secret travels only over stdout; callers must never log it.
pub fn run_askpass(prompt: &str) -> Result<Option<String>> {
    #[cfg(unix)]
    {
        unix_askpass(prompt)
    }
    #[cfg(not(unix))]
    {
        let _ = prompt;
        Err(Error::new(
            "the askpass bridge needs a Unix socket; this build has none",
        ))
    }
}

/// Our own executable followed by the helper subcommand, quoted for `sh`.
fn helper_invocation() -> Result<String> {
    invocation("--editor-helper")
}

/// Our own executable followed by `--askpass`, quoted for `sh`.
pub fn askpass_command() -> Result<String> {
    invocation("--askpass")
}

fn invocation(subcommand: &str) -> Result<String> {
    let exe = std::env::current_exe()
        .map_err(|error| Error::new(format!("cannot locate magit-lsp: {error}")))?;
    Ok(format!(
        "{} {subcommand}",
        shell_quote(&exe.to_string_lossy())
    ))
}

/// The askpass command every spawned Git process should use.
static ASKPASS: OnceLock<String> = OnceLock::new();

/// Remember how a spawned Git process should ask for a password.
///
/// Only the server process knows its own path, so only the server sets this.
/// A process that never runs the server (a test binary) leaves it unset and Git
/// keeps its normal behaviour.
pub fn set_askpass_invocation(invocation: String) {
    let _ = ASKPASS.set(invocation);
}

/// The askpass command for spawned Git processes, when the server runs.
pub fn askpass_invocation() -> Option<&'static str> {
    ASKPASS.get().map(String::as_str)
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

#[cfg(unix)]
fn unix_helper(file: &str) -> Result<bool> {
    use std::os::unix::net::UnixStream;

    let socket = std::env::var_os(SOCKET_ENV)
        .ok_or_else(|| Error::new(format!("{SOCKET_ENV} is not set")))?;
    let edit_id = std::env::var(EDIT_ID_ENV).unwrap_or_default();
    let path = absolute(file)?;

    let mut stream = UnixStream::connect(Path::new(&socket))
        .map_err(|error| Error::new(format!("cannot connect to the editor bridge: {error}")))?;
    let hello = EditHello {
        edit_id,
        token: std::env::var(HELPER_TOKEN_ENV).unwrap_or_default(),
        scope: std::env::var(EDIT_SCOPE_ENV).ok(),
        path: path.to_string_lossy().into_owned(),
        kind: COMMIT_MESSAGE_KIND.to_string(),
    };
    let mut line = serde_json::to_string(&hello)
        .map_err(|error| Error::new(format!("cannot encode the edit hello: {error}")))?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    stream.flush()?;

    let mut reply = String::new();
    BufReader::new(
        stream
            .try_clone()
            .map_err(|error| Error::new(format!("cannot read the bridge reply: {error}")))?,
    )
    .read_line(&mut reply)?;
    let reply: HelperReply = serde_json::from_str(reply.trim())
        .map_err(|error| Error::new(format!("bad bridge reply: {error}")))?;
    Ok(reply.ok)
}

#[cfg(unix)]
fn unix_askpass(prompt: &str) -> Result<Option<String>> {
    use std::os::unix::net::UnixStream;

    let socket = std::env::var_os(SOCKET_ENV)
        .ok_or_else(|| Error::new(format!("{SOCKET_ENV} is not set")))?;
    let mut stream = UnixStream::connect(Path::new(&socket))
        .map_err(|error| Error::new(format!("cannot connect to the askpass bridge: {error}")))?;
    let hello = AskpassHello {
        prompt: prompt.to_string(),
    };
    let mut line = serde_json::to_string(&hello)
        .map_err(|error| Error::new(format!("cannot encode the askpass hello: {error}")))?;
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    stream.flush()?;

    let mut reply = String::new();
    BufReader::new(
        stream
            .try_clone()
            .map_err(|error| Error::new(format!("cannot read the askpass reply: {error}")))?,
    )
    .read_line(&mut reply)?;
    let reply: HelperReply = serde_json::from_str(reply.trim())
        .map_err(|error| Error::new(format!("bad askpass reply: {error}")))?;
    if reply.ok {
        Ok(reply.secret)
    } else {
        Ok(None)
    }
}

/// Make Git's relative edit path absolute, so the client can open it.
#[cfg(unix)]
fn absolute(file: &str) -> Result<PathBuf> {
    let path = Path::new(file);
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| Error::new(format!("cannot resolve the edit path: {error}")))?
            .join(path)
    };
    Ok(crate::path::canonical_or_raw(&path))
}

/// The bridge directory to remove when the process exits normally.
#[cfg(unix)]
static BRIDGE_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Remove the bridge socket and its private directory at normal process exit.
///
/// Registered with `atexit` once per process from [`bind_listener`]: a hard
/// kill skips it, so [`reclaim_stale_bridge_dir`] repairs that on the next
/// start with the same PID.
#[cfg(unix)]
extern "C" fn remove_bridge_dir() {
    if let Some(dir) = BRIDGE_DIR.get() {
        let _ = std::fs::remove_file(dir.join("editor.sock"));
        let _ = std::fs::remove_dir(dir);
    }
}

/// Remember `dir` for exit-time removal, registering the handler once.
#[cfg(unix)]
fn arm_bridge_cleanup(dir: &Path) {
    if BRIDGE_DIR.set(dir.to_path_buf()).is_ok() {
        // SAFETY: the handler only reads the immutable path stored in
        // `BRIDGE_DIR` and removes that directory; it runs once as the process
        // exits.
        let _ = unsafe { libc::atexit(remove_bridge_dir) };
    }
}

/// Whether a process still accepts connections on `socket`.
///
/// Probes with a non-blocking connect so a foreign listener that never accepts
/// cannot wedge startup; anything but a refusal counts as live.
#[cfg(unix)]
fn bridge_socket_is_live(socket: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;

    let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
    if fd < 0 {
        return true;
    }
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        unsafe { libc::close(fd) };
        return true;
    }
    let path = socket.as_os_str().as_bytes();
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    if path.len() >= address.sun_path.len() {
        unsafe { libc::close(fd) };
        return true;
    }
    for (target, byte) in address.sun_path.iter_mut().zip(path) {
        *target = *byte as libc::c_char;
    }
    let length = (std::mem::size_of::<libc::sa_family_t>() + path.len() + 1) as libc::socklen_t;
    let connected = unsafe {
        libc::connect(
            fd,
            &address as *const libc::sockaddr_un as *const libc::sockaddr,
            length,
        )
    };
    let error = std::io::Error::last_os_error().raw_os_error();
    unsafe { libc::close(fd) };
    connected == 0 || error == Some(libc::EINPROGRESS) || error == Some(libc::EAGAIN)
}

/// Reclaim a bridge directory a crashed predecessor with our PID left behind.
///
/// Only a private directory holding at most our own dead socket qualifies. A
/// foreign directory, symlink or live socket is preserved and keeps startup
/// refusing it, so the bridge never binds inside content it did not create.
#[cfg(unix)]
fn reclaim_stale_bridge_dir(dir: &Path) -> bool {
    use std::os::unix::fs::FileTypeExt;

    let Ok(metadata) = std::fs::symlink_metadata(dir) else {
        return false;
    };
    if !metadata.file_type().is_dir() {
        return false;
    }
    let socket = dir.join("editor.sock");
    if let Ok(socket_metadata) = std::fs::symlink_metadata(&socket) {
        if !socket_metadata.file_type().is_socket() || bridge_socket_is_live(&socket) {
            return false;
        }
        if std::fs::remove_file(&socket).is_err() {
            return false;
        }
    }
    std::fs::remove_dir(dir).is_ok()
}

/// Create a fresh, uniquely suffixed bridge directory for this start.
#[cfg(unix)]
fn fresh_bridge_dir(builder: &mut std::fs::DirBuilder, temp: &Path) -> Result<PathBuf> {
    let pid = std::process::id();
    for attempt in 1..=100u32 {
        let dir = temp.join(format!("magit-lsp-{pid}-{attempt}"));
        match builder.create(&dir) {
            Ok(()) => return Ok(dir),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(Error::new(format!(
                    "cannot exclusively create the editor bridge directory: {error}"
                )));
            }
        }
    }
    Err(Error::new(format!(
        "cannot find a free editor bridge directory for pid {pid}"
    )))
}

#[cfg(unix)]
fn bind_listener(emitter: EffectEmitter, askpass: AskpassPrompt) -> Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    use std::os::unix::net::UnixListener;

    let temp = std::env::temp_dir();
    let base = temp.join(format!("magit-lsp-{}", std::process::id()));
    let mut builder = std::fs::DirBuilder::new();
    builder.mode(0o700);
    let dir = match builder.create(&base) {
        Ok(()) => base,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if !reclaim_stale_bridge_dir(&base) {
                return Err(Error::new(format!(
                    "cannot exclusively create the editor bridge directory: {error}"
                )));
            }
            // Never reuse a reclaimed name: a fresh start gets a fresh directory.
            fresh_bridge_dir(&mut builder, &temp)?
        }
        Err(error) => {
            return Err(Error::new(format!(
                "cannot exclusively create the editor bridge directory: {error}"
            )));
        }
    };
    let path = dir.join("editor.sock");
    let listener = match UnixListener::bind(&path) {
        Ok(listener) => listener,
        Err(error) => {
            let _ = std::fs::remove_dir(&dir);
            return Err(Error::new(format!(
                "cannot bind the editor bridge: {error}"
            )));
        }
    };
    let cleanup_path = path.clone();
    let cleanup_dir = dir.clone();
    std::thread::Builder::new()
        .name("magit-lsp-editor".to_string())
        .spawn(move || {
            accept_loop(listener, emitter, askpass);
            let _ = std::fs::remove_file(cleanup_path);
            let _ = std::fs::remove_dir(cleanup_dir);
        })
        .map_err(|error| {
            let _ = std::fs::remove_file(&path);
            let _ = std::fs::remove_dir(&dir);
            Error::new(format!("cannot start the editor bridge: {error}"))
        })?;
    arm_bridge_cleanup(&dir);
    Ok(path)
}

#[cfg(not(unix))]
fn bind_listener(_emitter: EffectEmitter, _askpass: AskpassPrompt) -> Result<PathBuf> {
    Err(Error::new(
        "the editor bridge needs a Unix socket; this build has none",
    ))
}

#[cfg(unix)]
fn accept_loop(
    listener: std::os::unix::net::UnixListener,
    emitter: EffectEmitter,
    askpass: AskpassPrompt,
) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            continue;
        };
        let emitter = Arc::clone(&emitter);
        let askpass = Arc::clone(&askpass);
        let _ = std::thread::Builder::new()
            .name("magit-lsp-editor-edit".to_string())
            .spawn(move || {
                if let Err(error) = handle_connection(stream, emitter, askpass) {
                    tracing::debug!(%error, "editor bridge connection failed");
                }
            });
    }
}

#[cfg(unix)]
fn handle_connection(
    mut stream: std::os::unix::net::UnixStream,
    emitter: EffectEmitter,
    askpass: AskpassPrompt,
) -> Result<()> {
    let mut reader = BufReader::new(
        stream
            .try_clone()
            .map_err(|error| Error::new(format!("cannot read the bridge hello: {error}")))?,
    );
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let hello: BridgeHello = serde_json::from_str(line.trim())
        .map_err(|error| Error::new(format!("bad bridge hello: {error}")))?;

    match hello {
        BridgeHello::Edit(hello) => handle_edit(&mut stream, emitter, hello),
        BridgeHello::Askpass(hello) => {
            tracing::debug!("editor bridge: askpass");
            match askpass(&hello.prompt) {
                Some(secret) => write_reply(&mut stream, true, Some(&secret)),
                None => write_reply(&mut stream, false, None),
            }
        }
    }
}

#[cfg(unix)]
fn handle_edit(
    stream: &mut std::os::unix::net::UnixStream,
    emitter: EffectEmitter,
    mut hello: EditHello,
) -> Result<()> {
    let mut admission = None;
    if let Some(scope_token) = hello.scope.take() {
        let (owner, repo_path, on_admit) = {
            let scopes = registry().scopes.lock().unwrap_or_else(|p| p.into_inner());
            let Some(scope) = scopes.get(&scope_token) else {
                return write_reply(stream, false, None);
            };
            if scope.active {
                return write_reply(stream, false, None);
            }
            (
                scope.owner.clone(),
                scope.repo_path.clone(),
                scope.on_admit.clone(),
            )
        };
        let repo = GitRepo::open(&repo_path)?;
        let draft = draft::Draft::for_kind(&repo, owner.clone(), DraftKind::CommitMessage)?;
        hello.edit_id = draft.run_id().to_string();
        hello.token = draft.helper_token().to_string();
        let (replies, waiting) = std_mpsc::channel();
        let (completion, completed) = std_mpsc::channel();
        let mut scopes = registry().scopes.lock().unwrap_or_else(|p| p.into_inner());
        let Some(scope) = scopes.get_mut(&scope_token) else {
            return write_reply(stream, false, None);
        };
        if scope.active || scope.owner != owner || scope.repo_path != repo_path {
            return write_reply(stream, false, None);
        }
        scope.active = true;
        registry().lock().insert(
            hello.edit_id.clone(),
            EditEntry {
                repo_path,
                replies,
                waiting: Some(waiting),
                draft,
                owner,
                completed,
                completion,
                scope_token: Some(scope_token.clone()),
            },
        );
        on_admit(&hello.edit_id);
        admission = Some(ScopeInvocation {
            token: scope_token,
            run_id: Some(hello.edit_id.clone()),
        });
    }
    let (replies, completion) = {
        let mut entries = registry().lock();
        let Some(entry) = entries.get_mut(&hello.edit_id) else {
            return write_reply(stream, false, None);
        };
        let uri = entry.draft.uri().to_string();
        let repository = entry.draft.repository().to_path_buf();
        let context = draft::DraftContext {
            owner: &entry.owner,
            run_id: &hello.edit_id,
            uri: &uri,
            repository: &repository,
        };
        if entry
            .draft
            .accept_helper(context, &hello.token, &hello.kind, Path::new(&hello.path))
            .is_err()
        {
            return write_reply(stream, false, None);
        }
        let Some(replies) = entry.waiting.take() else {
            return write_reply(stream, false, None);
        };
        tracing::debug!(edit_id = %hello.edit_id, repo = %entry.repo_path, "editor bridge: edit");
        let metadata = edit_document_metadata(&hello.kind);
        emitter(vec![Effect::EditDocument {
            run_id: hello.edit_id.clone(),
            uri,
            text: entry.draft.initial().unwrap().to_string(),
            version: 1,
            kind: hello.kind,
            title: metadata.title.to_string(),
            mode: EditDocumentMode::RealFile,
            scope: metadata.scope.to_string(),
        }]);
        (replies, entry.completion.clone())
    };
    let reply = loop {
        match replies.recv_timeout(std::time::Duration::from_millis(50)) {
            Ok(reply) => break reply,
            Err(std_mpsc::RecvTimeoutError::Disconnected) => break Reply::Abort,
            Err(std_mpsc::RecvTimeoutError::Timeout) => {
                use std::os::fd::AsRawFd;
                let mut byte = 0u8;
                // SAFETY: the live socket and one-byte writable buffer are valid.
                let received = unsafe {
                    libc::recv(
                        stream.as_raw_fd(),
                        (&mut byte as *mut u8).cast(),
                        1,
                        libc::MSG_PEEK | libc::MSG_DONTWAIT,
                    )
                };
                if received == 0
                    || (received < 0
                        && !matches!(
                            std::io::Error::last_os_error().kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                        ))
                {
                    registry().resolve(&hello.edit_id, Reply::Abort);
                    break Reply::Abort;
                }
            }
        }
    };
    drop(admission.take());
    let result = write_reply(stream, reply == Reply::Ok, None);
    let _ = completion.send(result.is_ok());
    result
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct EditDocumentMetadata {
    title: &'static str,
    scope: &'static str,
}

/// Metadata for a Git-owned real file, including its command/keymap scope.
fn edit_document_metadata(kind: &str) -> EditDocumentMetadata {
    match kind {
        COMMIT_MESSAGE_KIND => EditDocumentMetadata {
            title: "Commit message",
            scope: "commit-message",
        },
        "merge-message" => EditDocumentMetadata {
            title: "Merge message",
            scope: "commit-message",
        },
        "tag-message" => EditDocumentMetadata {
            title: "Tag message",
            scope: "commit-message",
        },
        _ => EditDocumentMetadata {
            title: "Edit Git file",
            scope: "common",
        },
    }
}

#[cfg(unix)]
fn write_reply(
    stream: &mut std::os::unix::net::UnixStream,
    ok: bool,
    secret: Option<&str>,
) -> Result<()> {
    let mut value = serde_json::json!({ "ok": ok });
    if let Some(secret) = secret {
        value["secret"] = serde_json::Value::String(secret.to_string());
    }
    let mut line = value.to_string();
    line.push('\n');
    stream.write_all(line.as_bytes())?;
    stream.flush()?;
    Ok(())
}
