//! The command registry: every key action is a [`Command`].
//!
//! Handlers synchronously prepare outcomes, including typed prompt actions.
//! The session owns continuation state; only its driver waits for input.
//! [`CommandCtx`] carries the view, repository, positional input and effects.

use crate::dispatch;
use crate::editor::{self, Reply};
use crate::errors;
use crate::git::{GitLogOptions, GitRepo, NetworkOutcome, PushDefault, RebaseValue};
use crate::keymap::Keymap;
use crate::log_view::CommitSelection;
use crate::menu::Menu;
use crate::patch::{FileLayout, SelectionOp};
use crate::protocol::{
    Cursor, Effect, MessageLevel, PromptChoiceAnswer, PromptItem, PromptKind, PromptValue,
    Selection, ViewPromptParams,
};
use crate::session::{re_resolve, OpenView};
use crate::tree::{Node, NodeKind, Tree};
use crate::view::{Placement, ViewKind, ViewMode, VisibilityCommand};
use crate::Result;
use lsp_types::Position;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

thread_local! {
    /// Set while `view/key` asks the commit command to skip its slow preflight.
    static DEFER_COMMIT_PREFLIGHT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Run `f` with the commit command's slow preflight deferred to the caller.
///
/// The server's key path sets this so the session command only validates
/// arguments here; the detached setup worker then reads status and resolves the
/// clean-tree/stage-confirm branches without the session lock, so the `view/key`
/// response never waits on a slow filesystem.
pub(crate) fn with_deferred_commit_preflight<T>(f: impl FnOnce() -> T) -> T {
    struct Restore(bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            DEFER_COMMIT_PREFLIGHT.with(|flag| flag.set(self.0));
        }
    }
    let previous = DEFER_COMMIT_PREFLIGHT.with(|flag| flag.replace(true));
    let _restore = Restore(previous);
    f()
}

fn defer_commit_preflight() -> bool {
    DEFER_COMMIT_PREFLIGHT.with(std::cell::Cell::get)
}

/// The registry group a command belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Common,
    Status,
    Select,
    Log,
    LogSelect,
    Menu,
    CommitMessage,
    /// The read-only process log.
    ProcessLog,
    /// Commands available only inside the paused rebase todo editor.
    RebaseTodo,
    /// A command run from inside a menu. It is bound by the menu item, not by
    /// a profile, so it has no profile-scope keymap of its own.
    MenuAction,
}

impl Scope {
    /// The scope name as it appears in a command id.
    pub fn as_str(self) -> &'static str {
        match self {
            Scope::Common => "common",
            Scope::Status => "status",
            Scope::Select => "select",
            Scope::Log => "log",
            Scope::LogSelect => "log.select",
            Scope::Menu => "menu",
            Scope::CommitMessage => "commit-message",
            Scope::ProcessLog => "process-log",
            Scope::RebaseTodo => "rebase-todo",
            Scope::MenuAction => "menu-action",
        }
    }

    /// Whether a command in this scope applies to a view with `view_scope`.
    ///
    /// `common` commands apply everywhere; `menu.*` commands apply to every
    /// menu; the rest apply only to their own view-kind scope. Menu actions
    /// apply everywhere except menus: they run against the view the menu was
    /// opened from.
    pub fn matches(self, view_scope: &str) -> bool {
        match self {
            Scope::Common => true,
            Scope::Menu => view_scope == "menu" || view_scope.starts_with("menu."),
            Scope::Log if view_scope == "log.select" => true,
            Scope::Select if view_scope == "log.select" => true,
            Scope::LogSelect if view_scope == "log.select" => true,
            Scope::MenuAction => !view_scope.starts_with("menu"),
            Scope::RebaseTodo => view_scope == "rebase-todo",
            other => other.as_str() == view_scope,
        }
    }
}

/// Where a command acts when a menu item invokes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandTarget {
    /// The nearest view that owns a document; transient menus above it are skipped.
    Document,
    /// The view the command was invoked from, including a menu.
    View,
}

/// Pure availability shared by command dispatch and Plain action discovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Availability {
    /// The command handler is implemented.
    Implemented,
    /// The command is tracked by a roadmap item.
    Planned(&'static str),
}

/// Whether a command can run, and what to say when it cannot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandStatus {
    Implemented,
    /// Listed but not built yet; the roadmap item it will arrive with.
    Planned {
        roadmap_id: &'static str,
    },
}

/// A synchronous command handler.
pub type RunFn = fn(&mut CommandCtx<'_>) -> Result<CommandOutcome>;

/// An optional client effect a command may need to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EffectKind {
    /// Copy text to the client's clipboard.
    Clipboard,
    /// Apply a workspace edit to a document.
    EditDocument,
    /// Open a file at a location in the client.
    VisitFile,
    /// Open the client's native merge tool for unresolved merge paths.
    OpenMergeTool,
}

impl EffectKind {
    /// The wire name clients declare for this effect.
    pub fn name(self) -> &'static str {
        match self {
            EffectKind::Clipboard => "clipboard",
            EffectKind::EditDocument => "editDocument",
            EffectKind::VisitFile => "visitFile",
            EffectKind::OpenMergeTool => "openMergeTool",
        }
    }
}

macro_rules! command {
    (
        id: $id:expr,
        scope: $scope:expr,
        doc: $doc:expr,
        status: $status:expr,
        run: $run:expr,
        effects: $effects:expr,
        target: $target:expr $(,)?
    ) => {
        Command {
            id: $id,
            scope: $scope,
            doc: $doc,
            status: $status,
            run: $run,
            destructive: false,
            effects: $effects,
            target: $target,
        }
    };
    (
        id: $id:expr,
        scope: $scope:expr,
        doc: $doc:expr,
        status: $status:expr,
        run: $run:expr,
        destructive: $destructive:expr,
        effects: $effects:expr,
        target: $target:expr $(,)?
    ) => {
        Command {
            id: $id,
            scope: $scope,
            doc: $doc,
            status: $status,
            run: $run,
            destructive: $destructive,
            effects: $effects,
            target: $target,
        }
    };
    (
        id: $id:expr,
        scope: $scope:expr,
        doc: $doc:expr,
        status: $status:expr,
        run: $run:expr,
        effects: $effects:expr $(,)?
    ) => {
        Command {
            id: $id,
            scope: $scope,
            doc: $doc,
            status: $status,
            run: $run,
            destructive: false,
            effects: $effects,
            target: CommandTarget::Document,
        }
    };
    (
        id: $id:expr,
        scope: $scope:expr,
        doc: $doc:expr,
        status: $status:expr,
        run: $run:expr,
        destructive: $destructive:expr,
        effects: $effects:expr $(,)?
    ) => {
        Command {
            id: $id,
            scope: $scope,
            doc: $doc,
            status: $status,
            run: $run,
            destructive: $destructive,
            effects: $effects,
            target: CommandTarget::Document,
        }
    };
}

/// A named server operation; see §3.5.
pub struct Command {
    pub id: &'static str,
    pub scope: Scope,
    pub doc: &'static str,
    pub status: CommandStatus,
    pub run: RunFn,
    /// Whether this command can discard data or perform an irreversible remote operation.
    pub destructive: bool,
    /// Optional effects this command may emit, in declaration order.
    pub effects: &'static [EffectKind],
    /// Where the command acts when a menu item invokes it.
    pub target: CommandTarget,
}

/// Return the registered command's declared effects; empty when unknown.
pub fn required_effects(command: &str) -> &'static [EffectKind] {
    registry()
        .get(command)
        .map(|command| command.effects)
        .unwrap_or(&[])
}

/// The declaration kind an optional client effect requires, or `None` for
/// effects that clients always support.
pub fn effect_kind(effect: &crate::protocol::Effect) -> Option<EffectKind> {
    match effect {
        Effect::VisitFile { .. } => Some(EffectKind::VisitFile),
        Effect::EditDocument { .. } => Some(EffectKind::EditDocument),
        Effect::Clipboard { .. } => Some(EffectKind::Clipboard),
        Effect::OpenMergeTool { .. } => Some(EffectKind::OpenMergeTool),
        _ => None,
    }
}

/// Enforce that every optional effect a command emits was declared by it.
///
/// Debug builds panic on an undeclared emission; release builds replace it
/// with a readable warning. Effects added by delivery after this point are not
/// subject to the check.
pub fn enforce_effects(command_id: &str, effects: &mut [crate::protocol::Effect]) {
    let declared = required_effects(command_id);
    for effect in effects {
        let Some(kind) = effect_kind(effect) else {
            continue;
        };
        if declared.contains(&kind) {
            continue;
        }
        #[cfg(debug_assertions)]
        panic!(
            "undeclared optional effect {} emitted by {command_id}",
            kind.name()
        );
        #[cfg(not(debug_assertions))]
        {
            *effect = Effect::message(
                MessageLevel::Warn,
                format!(
                    "Internal error: {command_id} emitted an undeclared {} effect",
                    kind.name()
                ),
            );
        }
    }
}

impl Command {
    /// Whether shipped profiles must explicitly bind or unbind this command.
    pub fn requires_profile_binding(&self) -> bool {
        !matches!(self.scope, Scope::MenuAction)
            && !matches!(
                self.id,
                "rebase.todo-set-action"
                    | "rebase.todo-move-before"
                    | "commit.absorb-and-rebase"
                    | "select.inspect"
            )
    }

    /// Whether this command applies to a view scope, including command-specific exceptions.
    pub fn applies_to(&self, view_scope: &str) -> bool {
        self.scope.matches(view_scope) || (self.id == "open.commit" && view_scope == "log")
    }
}

/// The operation requested for a commit selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectionOperation {
    /// Copy the selected commits' object IDs.
    CopyCommits,
    /// Pick one commit as the value of the caller's menu option.
    PickCommit,
    /// Create a fixup commit for one selected commit.
    FixupCommit,
    /// Create a squash commit for one selected commit.
    SquashCommit,
    /// Run an instant autosquash for one selected commit.
    InstantAutosquash(crate::instant_rebase::InstantAutosquashKind),
    /// Use one selected commit as the exclusive base for an initial rebase,
    /// carrying the `git rebase` arguments captured from the rebase menu.
    InitialRebase(Vec<String>),
}

/// Request to open a commit-selection view for a typed operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectionRequest {
    /// Filters and presentation settings for the selection log.
    pub options: GitLogOptions,
    /// Settings controlling the selection view.
    pub settings: CommitSelection,
    /// Operation that consumes the selected commits.
    pub operation: SelectionOperation,
}

/// What a handler asks the session to do after it runs.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct CommandOutcome {
    /// A prepared question and typed action; no handler waits for input.
    pub prompt: Option<(ViewPromptParams, PromptAction)>,
    /// Re-read the backing state before rendering.
    pub refresh: bool,
    /// A cursor to move to that the old node cannot describe.
    pub cursor: Option<Cursor>,
    /// Ordered stable targets from the source tree; use the first surviving node after render.
    pub cursor_nodes: Vec<String>,
    /// A mode change the session must apply (and push a keymap for).
    pub mode: Option<ViewMode>,
    /// Push a new menu view and return to the current one on `popView`.
    pub open_menu: Option<Menu>,
    /// Push a non-menu view (with its placement) above the current one.
    pub open_view: Option<(ViewKind, Placement)>,
    /// Arguments used to construct the pushed view.
    pub open_args: Option<serde_json::Value>,
    /// Open a commit-selection view for an operation.
    pub open_selection: Option<SelectionRequest>,
    /// Selected commit IDs returned by a selection operation.
    pub selected_commits: Option<Vec<String>>,
    /// Close the current view and return to the previous one.
    pub pop: bool,
    /// Run a repository operation on a detached worker once this command returns.
    pub commit: Option<crate::git::RepositoryOperation>,
}

/// A prepared operation resumed exactly once after the user answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptAction {
    /// Stage the captured working tree before starting commit.
    Commit {
        fingerprint: RepositoryFingerprint,
        untracked: bool,
        operation: crate::git::CommitOperation,
    },
    /// Confirm rewriting a published HEAD without replaying menu arguments.
    PublishedCommit {
        fingerprint: RepositoryFingerprint,
        operation: crate::git::CommitOperation,
    },
    /// Offer tracked `--all` for Extend without adding untracked files.
    ExtendAll {
        fingerprint: RepositoryFingerprint,
        options: crate::git::CommitOptions,
    },
    /// Apply the captured resolution against the displayed patch identities.
    Discard {
        fingerprint: RepositoryFingerprint,
        resolution: dispatch::Resolution,
        tree: Tree,
    },
    /// Resolve a revision for the originating selection view.
    Revision,
    /// Merge the answered branch or revision into the current branch.
    MergePlain,
    /// Apply the plain patch file at the answered path.
    PatchApplyPlain,
    /// New branch flow: the answered starting point, then the name.
    BranchCreateStart,
    /// Second half of a create: create at this validated startpoint.
    BranchCreateTarget {
        /// The starting point answered at the first prompt.
        startpoint: String,
    },
    /// New create-and-checkout flow: the answered starting point, then the name.
    BranchCreateAndCheckoutStart,
    /// Second half of a create-and-checkout: create and switch at this startpoint.
    BranchCreateAndCheckoutTarget {
        /// The starting point answered at the first prompt.
        startpoint: String,
    },
    /// Check out the answered branch or revision.
    BranchCheckout,
    /// Check out the answered existing local branch.
    BranchCheckoutLocal,
    /// Create and check out a local tracking branch for the answered remote ref.
    BranchCheckoutRemote,
    /// Spin the current branch's unpushed commits onto the answered branch.
    BranchSpinoff,
    /// Spin out the current branch's unpushed commits onto the answered branch.
    BranchSpinout,
    /// Rename the answered branch to a second answered name.
    BranchRename,
    /// Second half of a rename: move this validated source to the answered name.
    BranchRenameTarget {
        /// The branch name answered at the first prompt.
        source: String,
    },
    /// Reset the answered branch to a second answered revision.
    BranchReset,
    /// Second half of a reset: point this validated branch at the answered revision.
    BranchResetTarget {
        /// The branch name answered at the first prompt.
        source: String,
    },
    /// Delete the answered branch.
    BranchDelete,
    /// Create a branch from the stash entry at this stable commit.
    StashBranch {
        /// The stash commit selected when the prompt opened.
        commit: String,
    },
    /// Confirm dropping the stash entry at this stable commit.
    StashDrop {
        /// The stash commit selected when the prompt opened.
        commit: String,
    },
    /// Set a description on the answered branch.
    BranchDescription,
    /// Second half of a description set: store it for this validated branch.
    BranchDescriptionText {
        /// The branch name answered at the first prompt.
        name: String,
    },
    /// Choose a branch configuration field or repository-wide field.
    BranchConfigureSetting,
    /// Select the local branch for a branch-specific configuration field.
    BranchConfigureBranch { setting: String },
    /// Apply the selected configuration value, with `unset` clearing it.
    BranchConfigureValue {
        setting: String,
        branch: Option<String>,
    },
    /// Apply one configuration setting in the scope chosen from the config menu.
    ConfigValue {
        setting: String,
        scope: crate::git::ConfigScope,
    },
    /// Apply one allowlisted server setting to the resolved user config file.
    ServerConfigValue { setting: String },
    /// Create a tag with the answered name.
    TagCreate {
        /// The tag menu's `-a` selection.
        annotate: bool,
        /// The tag menu's `-f` selection.
        force: bool,
    },
    /// Create the named tag at the answered revision.
    TagCreateRevision {
        /// The tag name answered at the first prompt.
        name: String,
        /// The tag menu's `-a` selection.
        annotate: bool,
        /// The tag menu's `-f` selection.
        force: bool,
    },
    /// Create the annotated tag with the answered message.
    TagCreateMessage {
        /// The tag name answered at the first prompt.
        name: String,
        /// The validated revision answered at the second prompt.
        revision: String,
        /// The tag menu's `-f` selection.
        force: bool,
    },
    /// Delete the answered tag.
    TagDelete,
    /// Prompt for the explicit commit used by a notes operation.
    NotesTarget { operation: NotesOperation },
    /// Apply note content to the already resolved commit.
    NotesContent { commit: String, replace: bool },
    /// Confirm removal of a note from the already resolved commit.
    NotesRemove { commit: String },
    /// Choose whether the pinned path is entered literally or as a pattern.
    IgnoreRuleKind {
        scope: crate::git::IgnoreScope,
        path: String,
    },
    /// Apply the answered ignore rule to the pinned scope and path.
    IgnoreRuleValue {
        scope: crate::git::IgnoreScope,
        path: String,
        pattern: bool,
    },
    /// Require explicit confirmation before writing the user-wide excludes file.
    IgnoreUserConfirm {
        path: String,
        rule: String,
        pattern: bool,
    },
    /// Apply the answered repository-relative path to one index flag.
    IndexFlagPath {
        /// Whether this toggles assume-unchanged rather than skip-worktree.
        assume_unchanged: bool,
        /// `true` sets the selected bit, `false` clears it.
        enabled: bool,
    },
    /// Add a remote with the answered name.
    RemoteAdd,
    /// Second half of a remote add: point this validated name at the answered URL.
    RemoteAddUrl {
        /// The remote name answered at the first prompt.
        name: String,
    },
    /// Remove the answered remote.
    RemoteRemove,
    /// Remove the named remote only after explicit confirmation.
    RemoteRemoveConfirm {
        /// The remote name answered at the first prompt.
        name: String,
    },
    /// Select the remote whose fetch and push URLs should be configured.
    RemoteConfigure,
    /// Read the fetch URL for the selected remote.
    RemoteConfigureFetch {
        /// The remote name answered at the first prompt.
        name: String,
    },
    /// Read the push URL before applying both URL changes together.
    RemoteConfigurePush {
        /// The selected remote name.
        name: String,
        /// The fetch URL answered at the previous prompt.
        fetch: String,
    },
    /// Rename a remote: the answered name is the existing remote.
    RemoteRename,
    /// Second half of a remote rename: rename this remote to the answered name.
    RemoteRenameTarget {
        /// The existing remote name answered at the first prompt.
        source: String,
    },
    /// Prune stale tracking branches of the answered remote.
    RemotePrune,
    /// Push the current branch to the answered remote.
    PushOther {
        /// Git switches resolved from the push menu before the prompt opened.
        switches: Vec<String>,
    },
    /// Confirm pushing the current branch to its push remote.
    PushPushremote {
        /// Git switches resolved from the push menu before the prompt opened.
        switches: Vec<String>,
    },
    /// Confirm pushing the current branch to its configured upstream.
    PushUpstream {
        /// Git switches resolved from the push menu before the prompt opened.
        switches: Vec<String>,
    },
    /// Pull the current branch from the answered remote.
    PullOther {
        /// Git switches resolved from the pull menu before the prompt opened.
        switches: Vec<String>,
    },
    /// Reset HEAD and the index to the answered revision.
    ResetMixed,
    /// Move HEAD to the answered revision.
    ResetSoft,
    /// Reset HEAD, index and worktree to the answered revision.
    ResetHard,
    /// Second half of a hard reset: the revision accepted after the dirty-tree warning.
    ResetHardConfirm {
        /// The revision text shown when the confirmation was presented.
        label: String,
        /// The commit `label` resolved to when the confirmation was presented.
        commit: String,
        /// Repository content captured when the confirmation was presented.
        fingerprint: RepositoryFingerprint,
    },
    /// Reset HEAD and the index to the answered revision, keeping local changes.
    ResetKeep,
    /// Run the answered whitespace-separated git arguments in the repository root.
    RunCommand,
    /// Ask for the path of a new submodule, then its URL.
    SubmoduleAdd {
        /// Git switches resolved from the submodule menu before the prompt opened.
        switches: Vec<String>,
    },
    /// Add the submodule at the answered path from this URL.
    SubmoduleAddUrl {
        /// The repository-relative path answered at the previous prompt.
        path: String,
        /// Git switches resolved from the submodule menu before the prompt opened.
        switches: Vec<String>,
    },
    /// Confirm removing the submodule at point from the worktree and index.
    SubmoduleRemoveConfirm {
        /// The repository-relative path of the module under the cursor.
        path: String,
    },
    /// Confirm deinitializing the submodule at point, keeping its configuration.
    SubmoduleUnpopulateConfirm {
        /// The repository-relative path of the module under the cursor.
        path: String,
        /// Whether the menu selected `--force`; a prompt only opens without it.
        force: bool,
    },
}

/// Notes operation selected before asking for its explicit commit target.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotesOperation {
    Read,
    Add,
    Edit,
    Remove,
}

/// Content snapshot used to reject external changes during destructive prompts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepositoryFingerprint {
    status: crate::git::Status,
    contents: Vec<(String, Option<Vec<u8>>)>,
    index: Vec<u8>,
}

impl RepositoryFingerprint {
    /// Capture HEAD, index bytes, patches and changed file contents.
    pub fn capture(repo: &GitRepo) -> Result<Self> {
        let status = repo.status()?;
        let mut contents = Vec::new();
        for entry in status
            .staged
            .iter()
            .chain(&status.unstaged)
            .chain(&status.untracked)
        {
            let path = repo.root().join(&entry.path);
            let content = match std::fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    let mut bytes = vec![b'L'];
                    bytes.extend_from_slice(
                        std::fs::read_link(&path)?.as_os_str().as_encoded_bytes(),
                    );
                    Some(bytes)
                }
                Ok(metadata) if metadata.is_dir() => Some(vec![b'D']),
                Ok(_) => {
                    let mut bytes = vec![b'F'];
                    bytes.extend(std::fs::read(&path)?);
                    Some(bytes)
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
                Err(error) => return Err(error.into()),
            };
            contents.push((entry.path.clone(), content));
        }
        let dot_git = repo.root().join(".git");
        let git_dir = if dot_git.is_file() {
            let text = std::fs::read_to_string(&dot_git)?;
            let path = text
                .trim()
                .strip_prefix("gitdir: ")
                .ok_or_else(|| crate::Error::new("Invalid Git directory file"))?;
            repo.root().join(path)
        } else {
            dot_git
        };
        let index = match std::fs::read(git_dir.join("index")) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(error) => return Err(error.into()),
        };
        Ok(Self {
            status,
            contents,
            index,
        })
    }
}

/// Apply a prepared action without replaying command or coordinate resolution.
pub fn resume_prompt(
    ctx: &mut CommandCtx<'_>,
    action: PromptAction,
    answer: Option<crate::protocol::PromptValue>,
) -> Result<CommandOutcome> {
    use crate::protocol::PromptValue;
    let Some(answer) = answer else {
        return Ok(CommandOutcome::default());
    };
    match action {
        PromptAction::ExtendAll {
            fingerprint,
            mut options,
        } => {
            if !matches!(answer, PromptValue::Bool(true)) {
                return Ok(CommandOutcome::default());
            }
            let repo = GitRepo::open(ctx.repo_path)?;
            if RepositoryFingerprint::capture(&repo)? != fingerprint {
                ctx.info("Repository changed while the prompt was open; try again");
                return Ok(CommandOutcome::default());
            }
            options.all = true;
            prepare_head_commit(ctx, &repo, crate::git::CommitOperation::Extend(options))
        }
        PromptAction::PublishedCommit {
            fingerprint,
            operation,
        } => {
            if !matches!(answer, PromptValue::Bool(true)) {
                return Ok(CommandOutcome::default());
            }
            let repo = GitRepo::open(ctx.repo_path)?;
            if RepositoryFingerprint::capture(&repo)? != fingerprint {
                ctx.info("Repository changed while the prompt was open; try again");
                return Ok(CommandOutcome::default());
            }
            ctx.info("Committing…");
            Ok(CommandOutcome {
                commit: Some(crate::git::RepositoryOperation::Commit(operation)),
                ..Default::default()
            })
        }
        PromptAction::Commit {
            fingerprint,
            untracked,
            operation,
        } => {
            if !matches!(answer, PromptValue::Bool(true)) {
                return Ok(CommandOutcome::default());
            }
            let repo = GitRepo::open(ctx.repo_path)?.with_diff_context(ctx.diff_context);
            if RepositoryFingerprint::capture(&repo)? != fingerprint {
                ctx.info("Repository changed while the prompt was open; try again");
                return Ok(CommandOutcome::default());
            }
            ctx.extend(run_resolution(
                ctx.repo_path,
                dispatch::Resolution::StageAllUnstaged,
            )?);
            if untracked {
                ctx.extend(run_resolution(
                    ctx.repo_path,
                    dispatch::Resolution::StageAllUntracked,
                )?);
            }
            ctx.info("Committing…");
            Ok(CommandOutcome {
                commit: Some(crate::git::RepositoryOperation::Commit(operation)),
                ..Default::default()
            })
        }
        PromptAction::Discard {
            fingerprint,
            resolution,
            tree,
        } => {
            if !matches!(answer, PromptValue::Bool(true)) {
                return Ok(CommandOutcome::default());
            }
            let repo = GitRepo::open(ctx.repo_path)?.with_diff_context(ctx.diff_context);
            if RepositoryFingerprint::capture(&repo)? != fingerprint {
                ctx.info("Repository changed while the prompt was open; nothing discarded");
                return Ok(CommandOutcome::default());
            }
            if let dispatch::Resolution::DiscardFile { path } = &resolution {
                let section = file_worktree_section(&tree, path);
                if !displayed_file_is_current(&repo, &tree, path, section)? {
                    ctx.info(errors::HUNK_CHANGED);
                    return Ok(CommandOutcome {
                        refresh: true,
                        ..Default::default()
                    });
                }
            }
            let effects = match resolution {
                dispatch::Resolution::DiscardSelection { start, end } => {
                    execute_displayed_selection(&repo, &tree, start, end, false, true)?
                }
                _ => dispatch::execute(&repo, &resolution, &[])?,
            };
            ctx.extend(effects);
            Ok(CommandOutcome {
                refresh: true,
                ..Default::default()
            })
        }
        PromptAction::Revision => {
            let PromptValue::Text(revision) = answer else {
                return Err(crate::Error::new("Expected a revision"));
            };
            let oid = match GitRepo::open(ctx.repo_path)
                .and_then(|repo| repo.resolve_commit(revision.trim()))
            {
                Ok(oid) if !revision.trim().is_empty() => oid,
                _ => {
                    ctx.info(format!("Invalid commit revision: {}", revision.trim()));
                    return Ok(CommandOutcome::default());
                }
            };
            Ok(CommandOutcome {
                selected_commits: Some(vec![oid]),
                ..Default::default()
            })
        }
        PromptAction::MergePlain => merge_plain_answered(ctx, answer),
        PromptAction::PatchApplyPlain => {
            let Some(path) = prompt_text(answer) else {
                ctx.effects.push(Effect::message(
                    MessageLevel::Warn,
                    "Enter a patch file to apply",
                ));
                return Ok(CommandOutcome {
                    refresh: true,
                    ..Default::default()
                });
            };
            let repo = GitRepo::open(ctx.repo_path)?;
            apply_plain_patch(ctx, &repo, &path)
        }
        PromptAction::RunCommand => {
            let PromptValue::Text(text) = answer else {
                return Err(crate::Error::new("Expected git arguments"));
            };
            let args: Vec<&str> = text.split_whitespace().collect();
            if args.is_empty() {
                ctx.effects.push(Effect::message(
                    MessageLevel::Warn,
                    "Enter a git command to run",
                ));
                return Ok(CommandOutcome::default());
            }
            let repo = GitRepo::open(ctx.repo_path)?;
            match repo.run_command(&args) {
                Ok(stdout) => {
                    let stdout = stdout.trim_end();
                    if stdout.is_empty() {
                        ctx.info(format!("Ran git {}", args.join(" ")));
                    } else {
                        ctx.info(format!("Ran git {}\n{stdout}", args.join(" ")));
                    }
                }
                Err(err) => ctx.effects.push(Effect::Message {
                    level: MessageLevel::Warn,
                    text: err.to_string(),
                    hint: None,
                    detail: None,
                }),
            }
            Ok(CommandOutcome {
                refresh: true,
                ..Default::default()
            })
        }
        PromptAction::BranchCreateStart => {
            let PromptValue::Text(startpoint) = answer else {
                return Err(crate::Error::new("Expected a starting point"));
            };
            let startpoint = startpoint.trim().to_owned();
            if startpoint.is_empty() {
                ctx.info("A starting point is required");
                return Ok(CommandOutcome::default());
            }
            if startpoint.starts_with('-') {
                ctx.info("A starting point cannot begin with '-'");
                return Ok(CommandOutcome::default());
            }
            Ok(CommandOutcome {
                prompt: Some((
                    branch_name_prompt("Create branch", "", "New branch name"),
                    PromptAction::BranchCreateTarget { startpoint },
                )),
                ..Default::default()
            })
        }
        PromptAction::BranchCreateTarget { startpoint } => {
            let PromptValue::Text(name) = answer else {
                return Err(crate::Error::new("Expected a branch name"));
            };
            let name = name.trim().to_owned();
            branch_action(
                ctx,
                |repo| repo.create_branch_at(&name, &startpoint),
                format!("Created branch {name}"),
            )
        }
        PromptAction::BranchCreateAndCheckoutStart => {
            let PromptValue::Text(startpoint) = answer else {
                return Err(crate::Error::new("Expected a starting point"));
            };
            let startpoint = startpoint.trim().to_owned();
            if startpoint.is_empty() {
                ctx.info("A starting point is required");
                return Ok(CommandOutcome::default());
            }
            if startpoint.starts_with('-') {
                ctx.info("A starting point cannot begin with '-'");
                return Ok(CommandOutcome::default());
            }
            Ok(CommandOutcome {
                prompt: Some((
                    branch_name_prompt("Create branch", "", "New branch name"),
                    PromptAction::BranchCreateAndCheckoutTarget { startpoint },
                )),
                ..Default::default()
            })
        }
        PromptAction::BranchCreateAndCheckoutTarget { startpoint } => {
            let PromptValue::Text(name) = answer else {
                return Err(crate::Error::new("Expected a branch name"));
            };
            let name = name.trim().to_owned();
            branch_action(
                ctx,
                |repo| repo.create_and_checkout_branch(&name, &startpoint),
                format!("Created and checked out branch {name}"),
            )
        }
        PromptAction::BranchCheckout => {
            let label = match answer {
                PromptValue::Text(text) => text,
                PromptValue::Choice(PromptChoiceAnswer::Id { id }) => {
                    // A qualified tag ref checks out that exact tag, which may
                    // share its bare name with a branch at another commit.
                    if let Some(tag) = id.strip_prefix("refs/tags/") {
                        let tag = tag.to_owned();
                        let repo = GitRepo::open(ctx.repo_path)?;
                        return report_git_result(
                            ctx,
                            repo.checkout_detached(&id),
                            format!("Checked out tag {tag} (detached HEAD)"),
                        );
                    }
                    id
                }
                PromptValue::Choice(PromptChoiceAnswer::Custom { custom }) => custom,
                _ => return Err(crate::Error::new("Expected a branch or revision")),
            };
            let label = label.trim().to_owned();
            if label.is_empty() {
                ctx.effects.push(Effect::message(
                    MessageLevel::Warn,
                    "Enter a branch or revision to check out",
                ));
                return Ok(CommandOutcome::default());
            }
            let repo = GitRepo::open(ctx.repo_path)?;
            if repo.is_local_branch(&label) {
                return report_git_result(
                    ctx,
                    repo.checkout_branch(&label),
                    format!("Checked out branch {label}"),
                );
            }
            if repo.is_remote_ref(&label) {
                ctx.effects.push(Effect::message(
                    MessageLevel::Warn,
                    format!(
                        "{label} is a remote-tracking ref; use the remote ref checkout action to create a tracking branch"
                    ),
                ));
                return Ok(CommandOutcome::default());
            }
            report_git_result(
                ctx,
                repo.checkout_detached(&label),
                format!("Checked out {label} (detached HEAD)"),
            )
        }
        PromptAction::BranchCheckoutLocal => {
            let PromptValue::Choice(PromptChoiceAnswer::Id { id }) = answer else {
                return Err(crate::Error::new("Expected a local branch choice"));
            };
            branch_action(
                ctx,
                |repo| repo.checkout_branch(&id),
                format!("Checked out branch {id}"),
            )
        }
        PromptAction::BranchCheckoutRemote => {
            let PromptValue::Text(remote_ref) = answer else {
                return Err(crate::Error::new("Expected a remote-tracking ref"));
            };
            let remote_ref = remote_ref.trim().to_owned();
            if remote_ref.is_empty() {
                ctx.effects.push(Effect::message(
                    MessageLevel::Warn,
                    "Enter a remote-tracking ref to check out",
                ));
                return Ok(CommandOutcome::default());
            }
            let repo = GitRepo::open(ctx.repo_path)?;
            match repo.checkout_remote_ref(&remote_ref) {
                Ok(local) => report_git_result(
                    ctx,
                    Ok(()),
                    format!("Checked out {local} tracking {remote_ref}"),
                ),
                Err(err) => report_git_result(ctx, Err(err), String::new()),
            }
        }
        PromptAction::BranchSpinoff => spin_answered(ctx, answer, SpinMode::Spinoff),
        PromptAction::BranchSpinout => spin_answered(ctx, answer, SpinMode::Spinout),
        PromptAction::BranchRename => {
            let PromptValue::Text(source) = answer else {
                return Err(crate::Error::new("Expected a branch name"));
            };
            let source = source.trim().to_owned();
            if source.is_empty() {
                ctx.info("A branch name is required");
                return Ok(CommandOutcome::default());
            }
            Ok(CommandOutcome {
                prompt: Some((
                    branch_name_prompt("Rename branch to", &source, "New branch name"),
                    PromptAction::BranchRenameTarget { source },
                )),
                ..Default::default()
            })
        }
        PromptAction::BranchRenameTarget { source } => {
            let PromptValue::Text(target) = answer else {
                return Err(crate::Error::new("Expected a branch name"));
            };
            let target = target.trim().to_owned();
            branch_action(
                ctx,
                |repo| repo.rename_branch(&source, &target),
                format!("Renamed branch {source} to {target}"),
            )
        }
        PromptAction::BranchReset => {
            let PromptValue::Text(source) = answer else {
                return Err(crate::Error::new("Expected a branch name"));
            };
            let source = source.trim().to_owned();
            Ok(CommandOutcome {
                prompt: Some((
                    branch_name_prompt("Reset to", "", "Target revision"),
                    PromptAction::BranchResetTarget { source },
                )),
                ..Default::default()
            })
        }
        PromptAction::BranchResetTarget { source } => {
            let PromptValue::Text(target) = answer else {
                return Err(crate::Error::new("Expected a revision"));
            };
            let target = target.trim().to_owned();
            let repo = GitRepo::open(ctx.repo_path)?;
            if repo.current_branch().as_deref() == Some(source.as_str()) {
                return reset_answered(ctx, PromptValue::Text(target), ResetMode::Hard);
            }
            branch_action(
                ctx,
                |repo| repo.reset_branch(&source, &target),
                format!("Reset branch {source} to {target}"),
            )
        }
        PromptAction::BranchDelete => {
            let PromptValue::Text(name) = answer else {
                return Err(crate::Error::new("Expected a branch name"));
            };
            let name = name.trim().to_owned();
            branch_action(
                ctx,
                |repo| repo.delete_branch(&name),
                format!("Deleted branch {name}"),
            )
        }
        PromptAction::StashBranch { commit } => {
            let PromptValue::Text(name) = answer else {
                return Err(crate::Error::new("Expected a branch name"));
            };
            let name = name.trim().to_owned();
            if name.is_empty() {
                ctx.info("A branch name is required");
                return Ok(CommandOutcome::default());
            }
            let repo = GitRepo::open(ctx.repo_path)?;
            report_stash_result(
                ctx,
                &repo,
                repo.stash_branch(&commit, &name),
                format!("Created branch {name} from stash"),
            )
        }
        PromptAction::StashDrop { commit } => {
            if !matches!(answer, PromptValue::Bool(true)) {
                return Ok(CommandOutcome::default());
            }
            let repo = GitRepo::open(ctx.repo_path)?;
            report_stash_result(
                ctx,
                &repo,
                repo.stash_drop(&commit),
                "Dropped stash".to_string(),
            )
        }
        PromptAction::BranchDescription => {
            let PromptValue::Text(name) = answer else {
                return Err(crate::Error::new("Expected a branch name"));
            };
            let name = name.trim().to_owned();
            if name.is_empty() {
                ctx.info("A branch name is required");
                return Ok(CommandOutcome::default());
            }
            let repo = GitRepo::open(ctx.repo_path)?;
            if !repo.is_local_branch(&name) {
                ctx.info(format!("Local branch does not exist: {name}"));
                return Ok(CommandOutcome::default());
            }
            let current = match repo.branch_description(&name) {
                Ok(value) => value.unwrap_or_default(),
                Err(err) => {
                    report_config_error(ctx, &err);
                    return Ok(CommandOutcome::default());
                }
            };
            let display = if current.is_empty() {
                "unset".to_string()
            } else {
                current.clone()
            };
            let mut prompt = branch_description_prompt(&name);
            prompt.title =
                format!("Description for branch {name} (current: {display}) — type unset to clear");
            prompt.detail = (!current.is_empty()).then_some(current);
            Ok(CommandOutcome {
                prompt: Some((prompt, PromptAction::BranchDescriptionText { name })),
                ..Default::default()
            })
        }
        PromptAction::BranchDescriptionText { name } => {
            let PromptValue::Text(description) = answer else {
                return Err(crate::Error::new("Expected a branch description"));
            };
            let description = description.trim().to_owned();
            if description.eq_ignore_ascii_case("unset") {
                return branch_action(
                    ctx,
                    |repo| repo.clear_branch_description(&name),
                    format!("Cleared description for {name}"),
                );
            }
            branch_action(
                ctx,
                |repo| repo.set_branch_description(&name, &description),
                format!("Set description for {name}"),
            )
        }
        PromptAction::BranchConfigureSetting => {
            let PromptValue::Text(setting) = answer else {
                return Err(crate::Error::new("Expected a branch configuration setting"));
            };
            let setting = setting.trim().to_ascii_lowercase();
            if !matches!(
                setting.as_str(),
                "upstream" | "rebase" | "pushremote" | "pull.rebase" | "push.default"
            ) {
                ctx.info("Choose upstream, rebase, pushRemote, pull.rebase, or push.default");
                return Ok(CommandOutcome::default());
            }
            let repo = GitRepo::open(ctx.repo_path)?;
            let current = repo
                .current_branch()
                .filter(|branch| repo.is_local_branch(branch));
            if matches!(setting.as_str(), "upstream" | "rebase" | "pushremote") {
                Ok(CommandOutcome {
                    prompt: Some((
                        branch_name_prompt(
                            "Configure branch",
                            current.as_deref().unwrap_or(""),
                            "Local branch",
                        ),
                        PromptAction::BranchConfigureBranch { setting },
                    )),
                    ..Default::default()
                })
            } else {
                let value = if setting == "pull.rebase" {
                    rebase_display(repo.pull_rebase_value())
                } else {
                    repo.push_default()?
                        .map(|v| format!("{v:?}").to_ascii_lowercase())
                        .unwrap_or_else(|| "unset".into())
                };
                Ok(CommandOutcome {
                    prompt: Some((
                        branch_name_prompt(
                            &format!("Configuration value (current: {value}; type unset to clear)"),
                            &value,
                            "Value or unset",
                        ),
                        PromptAction::BranchConfigureValue {
                            setting,
                            branch: None,
                        },
                    )),
                    ..Default::default()
                })
            }
        }
        PromptAction::BranchConfigureBranch { setting } => {
            let PromptValue::Text(branch) = answer else {
                return Err(crate::Error::new("Expected a local branch"));
            };
            let branch = branch.trim().to_owned();
            if branch.is_empty() {
                ctx.info("A local branch is required");
                return Ok(CommandOutcome::default());
            }
            let repo = GitRepo::open(ctx.repo_path)?;
            if !repo.is_local_branch(&branch) {
                ctx.info(format!("Local branch does not exist: {branch}"));
                return Ok(CommandOutcome::default());
            }
            let current = match setting.as_str() {
                "upstream" => repo.branch_upstream(&branch),
                "rebase" => repo
                    .branch_rebase_value(&branch)
                    .map(|v| v.map(|v| v.to_string())),
                _ => repo.branch_push_remote(&branch),
            };
            let current = match current {
                Ok(value) => value.unwrap_or_default(),
                Err(err) => {
                    report_config_error(ctx, &err);
                    return Ok(CommandOutcome::default());
                }
            };
            Ok(CommandOutcome {
                prompt: Some((
                    branch_name_prompt(
                        &format!(
                            "{setting} for {branch} (current: {}) — type unset to clear",
                            if current.is_empty() {
                                "unset"
                            } else {
                                &current
                            }
                        ),
                        &current,
                        "Value or unset",
                    ),
                    PromptAction::BranchConfigureValue {
                        setting,
                        branch: Some(branch),
                    },
                )),
                ..Default::default()
            })
        }
        PromptAction::BranchConfigureValue { setting, branch } => {
            let PromptValue::Text(value) = answer else {
                return Err(crate::Error::new("Expected a configuration value"));
            };
            let value = value.trim();
            let clear = value.eq_ignore_ascii_case("unset");
            if value.is_empty() {
                ctx.info("Enter a configuration value or type unset to clear it");
                return Ok(CommandOutcome::default());
            }
            let result = GitRepo::open(ctx.repo_path).and_then(|repo| {
                match (setting.as_str(), branch.as_deref()) {
                    ("upstream", Some(branch)) => repo.set_branch_upstream(
                        branch,
                        (!clear && !value.is_empty()).then_some(value),
                    ),
                    ("rebase", Some(branch)) => parse_rebase_value(value, clear)
                        .and_then(|v| repo.set_branch_rebase_value(branch, v)),
                    ("pushremote", Some(branch)) => {
                        if !clear && !repo.verify_remote(value) {
                            return Err(crate::Error::new(format!(
                                "Remote '{value}' does not exist"
                            )));
                        }
                        repo.set_branch_push_remote(
                            branch,
                            (!clear && !value.is_empty()).then_some(value),
                        )
                    }
                    ("pull.rebase", None) => {
                        parse_rebase_value(value, clear).and_then(|v| repo.set_pull_rebase_value(v))
                    }
                    ("push.default", None) => {
                        let parsed = if clear {
                            Ok(None)
                        } else {
                            match value {
                                "nothing" => Ok(Some(crate::git::PushDefault::Nothing)),
                                "current" => Ok(Some(crate::git::PushDefault::Current)),
                                "upstream" => Ok(Some(crate::git::PushDefault::Upstream)),
                                "simple" => Ok(Some(crate::git::PushDefault::Simple)),
                                "matching" => Ok(Some(crate::git::PushDefault::Matching)),
                                _ => Err(crate::Error::new("Invalid push.default value")),
                            }
                        };
                        parsed.and_then(|v| repo.set_push_default(v))
                    }
                    _ => Err(crate::Error::new("Invalid branch configuration selection")),
                }
            });
            match result {
                Ok(()) => ctx.info(format!(
                    "Configured {setting}{}",
                    branch.map(|b| format!(" for {b}")).unwrap_or_default()
                )),
                Err(err) => report_config_error(ctx, &err),
            }
            Ok(CommandOutcome {
                refresh: true,
                ..Default::default()
            })
        }
        PromptAction::ConfigValue { setting, scope } => {
            let PromptValue::Text(answer) = answer else {
                return Err(crate::Error::new("Expected a configuration value"));
            };
            let value = answer.trim();
            let clear = value.eq_ignore_ascii_case("unset");
            let result = GitRepo::open(ctx.repo_path).and_then(|repo| match setting.as_str() {
                "user.name" | "user.email" => {
                    if !clear && (value.is_empty() || value.contains(['\n', '\r'])) {
                        return Err(crate::Error::new("A single-line value is required"));
                    }
                    repo.config_set_scoped(&scope, &setting, (!clear).then_some(value))
                }
                "pull.rebase" => {
                    let parsed = parse_rebase_value(value, clear)?;
                    repo.config_set_scoped(
                        &scope,
                        &setting,
                        parsed.map(crate::git::RebaseValue::as_str),
                    )
                }
                "push.default" => {
                    let parsed: Option<crate::git::PushDefault> = if clear {
                        None
                    } else {
                        Some(crate::git::PushDefault::parse(value)?)
                    };
                    let canonical = parsed.map(|value| format!("{value:?}").to_ascii_lowercase());
                    repo.config_set_scoped(&scope, &setting, canonical.as_deref())
                }
                _ => Err(crate::Error::new("Invalid configuration selection")),
            });
            match result {
                Ok(()) => ctx.info(format!("Set {setting} ({scope})")),
                Err(err) => report_config_error(ctx, &err),
            }
            Ok(CommandOutcome {
                refresh: true,
                ..Default::default()
            })
        }
        PromptAction::ServerConfigValue { setting } => {
            let PromptValue::Text(answer) = answer else {
                return Err(crate::Error::new("Expected a configuration value"));
            };
            let value = answer.trim();
            let clear = value.eq_ignore_ascii_case("unset");
            let path = ctx
                .config
                .as_ref()
                .and_then(|service| service.resolved_config_path())
                .or_else(|| crate::config::resolve_config_path(None));
            let Some(path) = path else {
                ctx.info("No user configuration file path is available");
                return Ok(CommandOutcome::default());
            };
            match crate::config::write_user_option(&path, &setting, (!clear).then_some(value)) {
                Ok(()) => {
                    if let Some(service) = &ctx.config {
                        let outcome = service.reload(true);
                        if let Some(error) = outcome.errors.first() {
                            ctx.extend(vec![Effect::message(
                                MessageLevel::Error,
                                format!("Configuration reload failed: {error}"),
                            )]);
                            return Ok(CommandOutcome::default());
                        }
                    }
                    ctx.info(format!("Set {setting} (user config)"));
                    open_config(ctx)
                }
                Err(error) => {
                    ctx.extend(vec![Effect::message(
                        MessageLevel::Error,
                        format!("Configuration not written: {error}"),
                    )]);
                    Ok(CommandOutcome::default())
                }
            }
        }
        PromptAction::IgnoreRuleKind { scope, path } => {
            let PromptValue::Choice(answer) = answer else {
                return Err(crate::Error::new("Choose a literal path or custom pattern"));
            };
            let pattern = match answer {
                PromptChoiceAnswer::Id { id } if id == "literal" => false,
                PromptChoiceAnswer::Id { id } if id == "pattern" => true,
                _ => {
                    ctx.info("Choose literal path or custom pattern");
                    return Ok(CommandOutcome::default());
                }
            };
            if pattern {
                let mut prompt =
                    branch_name_prompt("Custom ignore pattern", "", "Git ignore pattern");
                prompt.detail = Some(format!("Destination: {}. Enter a pattern deliberately; the selected path {path} remains pinned and is not reinterpreted.", ignore_scope_label(scope)));
                Ok(CommandOutcome {
                    prompt: Some((
                        prompt,
                        PromptAction::IgnoreRuleValue {
                            scope,
                            path,
                            pattern: true,
                        },
                    )),
                    ..Default::default()
                })
            } else if scope == crate::git::IgnoreScope::User {
                ignore_user_confirmation(path.clone(), path, false)
            } else {
                apply_ignore_rule(ctx, scope, &path, false)
            }
        }
        PromptAction::IgnoreRuleValue {
            scope,
            path,
            pattern,
        } => {
            let PromptValue::Text(value) = answer else {
                return Err(crate::Error::new("Expected an ignore pattern"));
            };
            let value = value.trim();
            if value.is_empty()
                || value.starts_with('#')
                || value.contains('\n')
                || value.contains('\r')
            {
                ctx.info("Enter one non-empty ignore pattern");
                return Ok(CommandOutcome::default());
            }
            if scope == crate::git::IgnoreScope::User {
                ignore_user_confirmation(path, value.to_owned(), pattern)
            } else {
                apply_ignore_rule(ctx, scope, value, pattern)
            }
        }
        PromptAction::IgnoreUserConfirm {
            path: _,
            rule,
            pattern,
        } => {
            if !matches!(answer, PromptValue::Bool(true)) {
                return Ok(CommandOutcome::default());
            }
            apply_ignore_rule(ctx, crate::git::IgnoreScope::User, &rule, pattern)
        }
        PromptAction::IndexFlagPath {
            assume_unchanged,
            enabled,
        } => {
            let PromptValue::Text(value) = answer else {
                return Err(crate::Error::new(
                    "Expected one repository-relative tracked path",
                ));
            };
            if value.trim().is_empty() || value.contains('\n') || value.contains('\r') {
                ctx.info("Enter one exact repository-relative tracked path");
                return Ok(CommandOutcome::default());
            }
            let result = GitRepo::open(ctx.repo_path).and_then(|repo| {
                if assume_unchanged {
                    repo.set_assume_unchanged(&[value.as_str()], enabled)
                } else {
                    repo.set_skip_worktree(&[value.as_str()], enabled)
                }
            });
            let flag = if assume_unchanged {
                "assume-unchanged"
            } else {
                "skip-worktree"
            };
            match result {
                Ok(()) => ctx.info(format!(
                    "{} {flag} for {value}",
                    if enabled { "Set" } else { "Cleared" }
                )),
                // A tracked-path refusal is user input feedback, not routine
                // success chatter, so it must notify rather than stay silent.
                Err(error) => match Effect::from_error(&error) {
                    Some(effect) => ctx.effects.push(effect),
                    None => ctx
                        .effects
                        .push(Effect::message(MessageLevel::Warn, error.to_string())),
                },
            }
            Ok(CommandOutcome {
                refresh: true,
                ..Default::default()
            })
        }
        PromptAction::NotesTarget { operation } => {
            let PromptValue::Text(target) = answer else {
                return Err(crate::Error::new("Expected a commit target"));
            };
            let target = target.trim();
            if target.is_empty() {
                ctx.info("Enter a commit target");
                return Ok(CommandOutcome::default());
            }
            let repo = match GitRepo::open(ctx.repo_path) {
                Ok(repo) => repo,
                Err(error) => {
                    report_config_error(ctx, &error);
                    return Ok(CommandOutcome::default());
                }
            };
            let commit = match repo.resolve_commit(target) {
                Ok(commit) => commit,
                Err(_) => {
                    ctx.info(format!("Invalid commit target: {target}"));
                    return Ok(CommandOutcome::default());
                }
            };
            match operation {
                NotesOperation::Read => match repo.note(&commit) {
                    Ok(Some(note)) => ctx.info(note),
                    Ok(None) => ctx.info(format!("No note for commit {commit}")),
                    Err(error) => report_git_error(ctx, &error),
                },
                NotesOperation::Add | NotesOperation::Edit => {
                    let edit = operation == NotesOperation::Edit;
                    let initial = if edit {
                        match repo.note(&commit) {
                            Ok(Some(note)) => note,
                            Ok(None) => {
                                ctx.info(format!("No note for commit {commit}"));
                                return Ok(CommandOutcome::default());
                            }
                            Err(error) => {
                                report_git_error(ctx, &error);
                                return Ok(CommandOutcome::default());
                            }
                        }
                    } else {
                        String::new()
                    };
                    let mut prompt = branch_name_prompt(
                        if edit { "Edit note" } else { "Add note" },
                        &initial,
                        "Note text",
                    );
                    prompt.detail = Some(format!("Commit {commit}"));
                    return Ok(CommandOutcome {
                        prompt: Some((
                            prompt,
                            PromptAction::NotesContent {
                                commit,
                                replace: edit,
                            },
                        )),
                        ..Default::default()
                    });
                }
                NotesOperation::Remove => match repo.note(&commit) {
                    Ok(Some(_)) => {
                        let mut prompt = branch_name_prompt(
                            &format!("Remove note from {commit}?"),
                            "",
                            "Confirm removal",
                        );
                        prompt.kind = PromptKind::Confirm;
                        prompt.yes_label = Some("Remove".to_string());
                        prompt.no_label = Some("Keep".to_string());
                        prompt.destructive = Some(true);
                        return Ok(CommandOutcome {
                            prompt: Some((prompt, PromptAction::NotesRemove { commit })),
                            ..Default::default()
                        });
                    }
                    Ok(None) => ctx.info(format!("No note for commit {commit}")),
                    Err(error) => report_git_error(ctx, &error),
                },
            }
            Ok(CommandOutcome {
                refresh: true,
                ..Default::default()
            })
        }
        PromptAction::NotesContent { commit, replace } => {
            let PromptValue::Text(note) = answer else {
                return Err(crate::Error::new("Expected note text"));
            };
            if note.trim().is_empty() {
                ctx.info("Note text cannot be empty");
                return Ok(CommandOutcome::default());
            }
            let result = GitRepo::open(ctx.repo_path).and_then(|repo| {
                if replace {
                    repo.replace_note(&commit, &note)
                } else {
                    repo.add_note(&commit, &note)
                }
            });
            match result {
                Ok(()) => ctx.info(if replace {
                    "Note updated"
                } else {
                    "Note added"
                }),
                Err(error) => report_git_error(ctx, &error),
            }
            Ok(CommandOutcome {
                refresh: true,
                ..Default::default()
            })
        }
        PromptAction::NotesRemove { commit } => {
            if !matches!(answer, PromptValue::Bool(true)) {
                return Ok(CommandOutcome::default());
            }
            match GitRepo::open(ctx.repo_path).and_then(|repo| repo.remove_note(&commit)) {
                Ok(()) => ctx.info("Note removed"),
                Err(error) => report_git_error(ctx, &error),
            }
            Ok(CommandOutcome {
                refresh: true,
                ..Default::default()
            })
        }
        PromptAction::TagCreate { annotate, force } => {
            let PromptValue::Text(name) = answer else {
                return Err(crate::Error::new("Expected a tag name"));
            };
            let name = name.trim().to_owned();
            Ok(CommandOutcome {
                prompt: Some((
                    branch_name_prompt("Tag revision", "HEAD", "Revision"),
                    PromptAction::TagCreateRevision {
                        name,
                        annotate,
                        force,
                    },
                )),
                ..Default::default()
            })
        }
        PromptAction::TagCreateRevision {
            name,
            annotate,
            force,
        } => {
            let PromptValue::Text(revision) = answer else {
                return Err(crate::Error::new("Expected a revision"));
            };
            let revision = revision.trim().to_owned();
            if annotate {
                return Ok(CommandOutcome {
                    prompt: Some((
                        branch_name_prompt("Tag message", "", "Tag message"),
                        PromptAction::TagCreateMessage {
                            name,
                            revision,
                            force,
                        },
                    )),
                    ..Default::default()
                });
            }
            branch_action(
                ctx,
                |repo| repo.create_tag_at(&name, &revision, None, force),
                format!("Created tag {name}"),
            )
        }
        PromptAction::TagCreateMessage {
            name,
            revision,
            force,
        } => {
            let PromptValue::Text(message) = answer else {
                return Err(crate::Error::new("Expected a tag message"));
            };
            branch_action(
                ctx,
                |repo| repo.create_tag_at(&name, &revision, Some(&message), force),
                format!("Created tag {name}"),
            )
        }
        PromptAction::TagDelete => {
            let PromptValue::Text(name) = answer else {
                return Err(crate::Error::new("Expected a tag name"));
            };
            let name = name.trim().to_owned();
            branch_action(
                ctx,
                |repo| repo.delete_tag(&name),
                format!("Deleted tag {name}"),
            )
        }
        PromptAction::RemoteAdd => {
            let PromptValue::Text(name) = answer else {
                return Err(crate::Error::new("Expected a remote name"));
            };
            let name = name.trim().to_owned();
            Ok(CommandOutcome {
                prompt: Some((
                    branch_name_prompt(&format!("URL for remote {name}"), "", "Remote URL"),
                    PromptAction::RemoteAddUrl { name },
                )),
                ..Default::default()
            })
        }
        PromptAction::RemoteAddUrl { name } => {
            let PromptValue::Text(url) = answer else {
                return Err(crate::Error::new("Expected a remote URL"));
            };
            let url = url.trim().to_owned();
            branch_action(
                ctx,
                |repo| repo.add_remote(&name, &url),
                format!("Added remote {name}"),
            )
        }
        PromptAction::RemoteRemove => {
            let PromptValue::Text(name) = answer else {
                return Err(crate::Error::new("Expected a remote name"));
            };
            let name = name.trim().to_owned();
            let mut prompt = head_commit_prompt(
                &format!("Remove remote '{name}'?"),
                Some("This permanently removes the remote configuration."),
            );
            prompt.default = Some(Value::Bool(false));
            prompt.yes_label = Some("Remove".into());
            prompt.no_label = Some("Cancel".into());
            Ok(CommandOutcome {
                prompt: Some((prompt, PromptAction::RemoteRemoveConfirm { name })),
                ..Default::default()
            })
        }
        PromptAction::RemoteRemoveConfirm { name } => {
            if !matches!(answer, PromptValue::Bool(true)) {
                return Ok(CommandOutcome::default());
            }
            branch_action(
                ctx,
                |repo| repo.remove_remote(&name),
                format!("Removed remote {name}"),
            )
        }
        PromptAction::RemoteConfigure => {
            let PromptValue::Text(name) = answer else {
                return Err(crate::Error::new("Expected a remote name"));
            };
            Ok(CommandOutcome {
                prompt: Some((
                    branch_name_prompt("Remote fetch URL", "", "Fetch URL"),
                    PromptAction::RemoteConfigureFetch {
                        name: name.trim().to_owned(),
                    },
                )),
                ..Default::default()
            })
        }
        PromptAction::RemoteConfigureFetch { name } => {
            let PromptValue::Text(fetch) = answer else {
                return Err(crate::Error::new("Expected a remote URL"));
            };
            Ok(CommandOutcome {
                prompt: Some((
                    branch_name_prompt("Remote push URL", "", "Push URL"),
                    PromptAction::RemoteConfigurePush {
                        name,
                        fetch: fetch.trim().to_owned(),
                    },
                )),
                ..Default::default()
            })
        }
        PromptAction::RemoteConfigurePush { name, fetch } => {
            let PromptValue::Text(push) = answer else {
                return Err(crate::Error::new("Expected a remote URL"));
            };
            branch_action(
                ctx,
                |repo| repo.remote_configure(&name, &fetch, push.trim()),
                format!("Configured remote {name}"),
            )
        }
        PromptAction::RemoteRename => {
            let PromptValue::Text(source) = answer else {
                return Err(crate::Error::new("Expected a remote name"));
            };
            let source = source.trim().to_owned();
            Ok(CommandOutcome {
                prompt: Some((
                    branch_name_prompt(
                        &format!("Rename remote {source} to"),
                        "",
                        "New remote name",
                    ),
                    PromptAction::RemoteRenameTarget { source },
                )),
                ..Default::default()
            })
        }
        PromptAction::RemoteRenameTarget { source } => {
            let PromptValue::Text(target) = answer else {
                return Err(crate::Error::new("Expected a remote name"));
            };
            let target = target.trim().to_owned();
            branch_action(
                ctx,
                |repo| repo.rename_remote(&source, &target),
                format!("Renamed remote {source} to {target}"),
            )
        }
        PromptAction::RemotePrune => {
            let PromptValue::Text(name) = answer else {
                return Err(crate::Error::new("Expected a remote name"));
            };
            let name = name.trim().to_owned();
            branch_action(
                ctx,
                |repo| repo.prune_remote(&name),
                format!("Pruned remote {name}"),
            )
        }
        PromptAction::PushOther { switches } => push_to_answered_remote(ctx, answer, &switches),
        PromptAction::PushPushremote { switches } => {
            if !matches!(answer, PromptValue::Bool(true)) {
                return Ok(CommandOutcome::default());
            }
            push_to_pushremote_confirmed(ctx, &switches)
        }
        PromptAction::PushUpstream { switches } => {
            if !matches!(answer, PromptValue::Bool(true)) {
                return Ok(CommandOutcome::default());
            }
            push_to_upstream_confirmed(ctx, &switches)
        }
        PromptAction::PullOther { switches } => pull_from_answered_remote(ctx, answer, &switches),
        PromptAction::ResetMixed => reset_answered(ctx, answer, ResetMode::Mixed),
        PromptAction::ResetSoft => reset_answered(ctx, answer, ResetMode::Soft),
        PromptAction::ResetHard => reset_answered(ctx, answer, ResetMode::Hard),
        PromptAction::ResetKeep => reset_answered(ctx, answer, ResetMode::Keep),
        PromptAction::ResetHardConfirm {
            label,
            commit,
            fingerprint,
        } => {
            let PromptValue::Text(answer) = answer else {
                return Err(crate::Error::new("Expected a confirmation"));
            };
            if answer.trim() != "yes" {
                ctx.info(format!("Hard reset to {label} cancelled"));
                return Ok(CommandOutcome::default());
            }
            let repo = GitRepo::open(ctx.repo_path)?;
            if RepositoryFingerprint::capture(&repo)? != fingerprint {
                ctx.info("Repository changed while the prompt was open; try again");
                return Ok(CommandOutcome::default());
            }
            branch_action(
                ctx,
                |repo| repo.reset_hard(&commit),
                format!("Reset to {label} (hard)"),
            )
        }
        PromptAction::SubmoduleAdd { switches } => {
            let Some(path) = prompt_text(answer) else {
                ctx.info("Submodule add cancelled");
                return Ok(CommandOutcome::default());
            };
            Ok(CommandOutcome {
                prompt: Some((
                    branch_name_prompt(&format!("URL for submodule {path}"), "", "URL"),
                    PromptAction::SubmoduleAddUrl { path, switches },
                )),
                ..Default::default()
            })
        }
        PromptAction::SubmoduleAddUrl { path, switches } => {
            let Some(url) = prompt_text(answer) else {
                ctx.info("Submodule add cancelled");
                return Ok(CommandOutcome::default());
            };
            let switches: Vec<&str> = switches.iter().map(String::as_str).collect();
            let outcome = GitRepo::open(ctx.repo_path)?.submodule_add(&url, &path, &switches)?;
            report_merge_outcome(ctx, outcome, format!("Added submodule {path}"))
        }
        PromptAction::SubmoduleRemoveConfirm { path } => {
            if !matches!(answer, PromptValue::Bool(true)) {
                ctx.info(format!("Removal of submodule {path} cancelled"));
                return Ok(CommandOutcome::default());
            }
            let outcome = GitRepo::open(ctx.repo_path)?.submodule_remove(&path)?;
            report_merge_outcome(ctx, outcome, format!("Removed submodule {path}"))
        }
        PromptAction::SubmoduleUnpopulateConfirm { path, force } => {
            if !matches!(answer, PromptValue::Bool(true)) {
                ctx.info(format!("Unpopulating submodule {path} cancelled"));
                return Ok(CommandOutcome::default());
            }
            let outcome = GitRepo::open(ctx.repo_path)?.submodule_unpopulate(&path, force)?;
            report_merge_outcome(ctx, outcome, format!("Unpopulated submodule {path}"))
        }
    }
}

/// Everything a command handler may touch, plus the effects it collected.
pub struct CommandCtx<'a> {
    pub view: &'a mut OpenView,
    pub repo_path: &'a str,
    /// The resolved keymaps, so generated views can show the active keys.
    pub keymaps: &'a BTreeMap<String, Keymap>,
    pub cursor: Option<Cursor>,
    pub selection: Option<Selection>,
    pub args: Option<&'a Value>,
    /// The canonical chord that triggered the command through `view/key`.
    pub key: Option<String>,
    /// The configured unified-diff context for diffs this action re-reads.
    pub diff_context: u32,
    /// Ask the user a question; `NullUi` when no interactive client is attached.
    pub ui: &'a dyn crate::ui::PromptUi,
    /// The session's configuration service, when one is attached, so the config
    /// menu can read effective values and persist server settings.
    pub config: Option<Arc<crate::config::ConfigService>>,
    /// Whether the client negotiated the rich presentation. Rich clients own
    /// editor-level settings such as keymaps, so the config menu greys those
    /// rows out instead of writing them.
    pub rich: bool,
    effects: Vec<Effect>,
}

impl<'a> CommandCtx<'a> {
    /// Build a context for one `view/invoke` or `view/key`.
    pub fn new(
        view: &'a mut OpenView,
        repo_path: &'a str,
        keymaps: &'a BTreeMap<String, Keymap>,
        cursor: Option<Cursor>,
        selection: Option<Selection>,
        args: Option<&'a Value>,
        key: Option<String>,
        diff_context: u32,
        ui: &'a dyn crate::ui::PromptUi,
        rich: bool,
    ) -> Self {
        let config = view.server_config.clone();
        Self {
            view,
            repo_path,
            keymaps,
            cursor,
            selection,
            args,
            key,
            diff_context,
            ui,
            config,
            rich,
            effects: Vec::new(),
        }
    }

    /// Queue an info-level message effect.
    pub fn info(&mut self, text: impl Into<String>) {
        self.effects.push(Effect::message(MessageLevel::Info, text));
    }

    /// Append effects produced by a lower layer.
    pub fn extend(&mut self, effects: Vec<Effect>) {
        self.effects.extend(effects);
    }

    /// The `recursive` argument of a fold command, as sent by `zA`/`zO`/`zC`.
    pub fn recursive(&self) -> bool {
        self.args
            .and_then(|args| args.get("recursive"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// The opaque managed run a confirm/cancel invocation refers to.
    pub fn draft_run_id(&self) -> Option<&str> {
        self.args?.get("runId")?.as_str()
    }

    /// Take the collected effects, consuming the context.
    pub fn into_effects(self) -> Vec<Effect> {
        self.effects
    }
}

/// The registry of every known command, built once.
pub struct Registry {
    commands: Vec<Command>,
}

impl Registry {
    /// Look a command up by id.
    pub fn get(&self, id: &str) -> Option<&Command> {
        self.commands.iter().find(|command| command.id == id)
    }

    /// Return a command's pure registry availability without invoking its handler.
    pub fn availability(&self, id: &str) -> Option<Availability> {
        self.get(id).map(|command| match command.status {
            CommandStatus::Implemented => Availability::Implemented,
            CommandStatus::Planned { roadmap_id } => Availability::Planned(roadmap_id),
        })
    }

    /// Whether a registered command is both in scope and implemented.
    pub fn is_runnable_in(&self, id: &str, view_scope: &str) -> bool {
        self.get(id).is_some_and(|command| {
            command.applies_to(view_scope)
                && self.availability(id) == Some(Availability::Implemented)
        })
    }

    /// Iterate over every command, in registration order.
    pub fn iter(&self) -> impl Iterator<Item = &Command> {
        self.commands.iter()
    }

    /// Iterate over the commands of one scope.
    pub fn by_scope(&self, scope: Scope) -> impl Iterator<Item = &Command> {
        self.commands
            .iter()
            .filter(move |command| command.scope == scope)
    }
}

#[cfg(test)]
mod availability_tests {
    use super::{registry, Availability};

    #[test]
    fn availability_and_scope_are_pure_registry_metadata() {
        let commands = registry();
        assert!(matches!(
            commands.availability("status.reverse"),
            Some(Availability::Planned(_))
        ));
        assert_eq!(
            commands.availability("common.confirm"),
            Some(Availability::Implemented)
        );
        assert!(commands.is_runnable_in("common.confirm", "commit"));
        assert!(commands.is_runnable_in("common.confirm", "status"));
        assert!(!commands.is_runnable_in("status.apply", "commit"));
        assert!(!commands.is_runnable_in("status.reverse", "status"));
        assert!(commands.is_runnable_in("open.commit", "log"));
        assert!(!commands.is_runnable_in("status.stage", "log"));
    }
}

/// The process-wide command registry.
pub fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(build)
}

/// A `Planned` command: does nothing until its roadmap item lands.
const fn planned(
    id: &'static str,
    scope: Scope,
    doc: &'static str,
    roadmap_id: &'static str,
) -> Command {
    command! {
        id: id,
        scope: scope,
        doc: doc,
        status: CommandStatus::Planned { roadmap_id },
        run: planned_run,
        effects: &[],
    }
}

/// An implemented command that opens a menu from the status view.
const fn menu(id: &'static str, doc: &'static str, run: RunFn) -> Command {
    command! {
        id: id,
        scope: Scope::Status,
        doc: doc,
        status: CommandStatus::Implemented,
        run: run,
        effects: &[],
    }
}

/// Handlers never call this; `view/invoke` answers `Planned` before it runs.
fn planned_run(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    Ok(CommandOutcome::default())
}

fn build() -> Registry {
    let mut commands = vec![
        command! {
            id: "common.refresh",
            scope: Scope::Common,
            doc: "Refresh the view",
            status: CommandStatus::Implemented,
            run: refresh,
            effects: &[],
        },
        command! {
            id: "common.toggle-section",
            scope: Scope::Common,
            doc: "Fold or unfold the section at point",
            status: CommandStatus::Implemented,
            run: toggle_section,
            effects: &[],
        },
        command! {
            id: "common.show-section",
            scope: Scope::Common,
            doc: "Unfold the section at point",
            status: CommandStatus::Implemented,
            run: show_section,
            effects: &[],
        },
        command! {
            id: "common.hide-section",
            scope: Scope::Common,
            doc: "Fold the section at point",
            status: CommandStatus::Implemented,
            run: hide_section,
            effects: &[],
        },
        command! {
            id: "common.show-all",
            scope: Scope::Common,
            doc: "Unfold every section",
            status: CommandStatus::Implemented,
            run: show_all,
            effects: &[],
        },
        command! {
            id: "common.hide-all",
            scope: Scope::Common,
            doc: "Fold every section",
            status: CommandStatus::Implemented,
            run: hide_all,
            effects: &[],
        },
        command! {
            id: "common.more-detail",
            scope: Scope::Common,
            doc: "Show one more level of detail",
            status: CommandStatus::Implemented,
            run: more_detail,
            effects: &[],
        },
        command! {
            id: "common.less-detail",
            scope: Scope::Common,
            doc: "Show one less level of detail",
            status: CommandStatus::Implemented,
            run: less_detail,
            effects: &[],
        },
        command! {
            id: "common.detail-level-1",
            scope: Scope::Common,
            doc: "Show section headers only",
            status: CommandStatus::Implemented,
            run: detail_level_1,
            effects: &[],
        },
        command! {
            id: "common.detail-level-2",
            scope: Scope::Common,
            doc: "Show section and file headers",
            status: CommandStatus::Implemented,
            run: detail_level_2,
            effects: &[],
        },
        command! {
            id: "common.detail-level-3",
            scope: Scope::Common,
            doc: "Show hunk headers",
            status: CommandStatus::Implemented,
            run: detail_level_3,
            effects: &[],
        },
        command! {
            id: "common.detail-level-4",
            scope: Scope::Common,
            doc: "Show hunk bodies",
            status: CommandStatus::Implemented,
            run: detail_level_4,
            effects: &[],
        },
        command! {
            id: "common.next-section",
            scope: Scope::Common,
            doc: "Move to the next section",
            status: CommandStatus::Implemented,
            run: next_section,
            effects: &[],
        },
        command! {
            id: "common.prev-section",
            scope: Scope::Common,
            doc: "Move to the previous section",
            status: CommandStatus::Implemented,
            run: prev_section,
            effects: &[],
        },
        command! {
            id: "common.jump",
            scope: Scope::Common,
            doc: "Move to the next or previous visible section, file or hunk",
            status: CommandStatus::Implemented,
            run: jump,
            effects: &[],
        },
        command! {
            id: "status.stage",
            scope: Scope::Status,
            doc: "Stage the change at point",
            status: CommandStatus::Implemented,
            run: stage,
            effects: &[],
        },
        command! { id: "branch.create", scope: Scope::MenuAction, doc: "Create a branch from a starting point", status: CommandStatus::Implemented, run: branch_create, effects: &[] },
        command! { id: "branch.create-and-checkout", scope: Scope::MenuAction, doc: "Create a branch from a starting point and check it out", status: CommandStatus::Implemented, run: branch_create_and_checkout, effects: &[] },
        command! { id: "branch.checkout", scope: Scope::MenuAction, doc: "Check out a branch or revision", status: CommandStatus::Implemented, run: branch_checkout, effects: &[] },
        command! { id: "branch.checkout-local", scope: Scope::MenuAction, doc: "Check out an existing local branch", status: CommandStatus::Implemented, run: branch_checkout_local, effects: &[] },
        command! { id: "branch.checkout-remote", scope: Scope::MenuAction, doc: "Check out a remote-tracking ref as a local tracking branch", status: CommandStatus::Implemented, run: branch_checkout_remote, effects: &[] },
        command! { id: "branch.rename", scope: Scope::MenuAction, doc: "Rename a branch", status: CommandStatus::Implemented, run: branch_rename, effects: &[] },
        command! { id: "branch.delete", scope: Scope::MenuAction, doc: "Delete a branch", status: CommandStatus::Implemented, run: branch_delete, destructive: true, effects: &[] },
        command! { id: "branch.reset", scope: Scope::MenuAction, doc: "Reset a branch to a revision", status: CommandStatus::Implemented, run: branch_reset, effects: &[] },
        command! { id: "branch.configure-description", scope: Scope::MenuAction, doc: "Set the branch description", status: CommandStatus::Implemented, run: branch_configure_description, effects: &[] },
        command! { id: "branch.configure-upstream", scope: Scope::MenuAction, doc: "Set the branch upstream", status: CommandStatus::Implemented, run: branch_configure_upstream, effects: &[] },
        command! { id: "branch.configure-rebase", scope: Scope::MenuAction, doc: "Set the branch rebase policy", status: CommandStatus::Implemented, run: branch_configure_rebase, effects: &[] },
        command! { id: "branch.configure-pushremote", scope: Scope::MenuAction, doc: "Set the branch push remote", status: CommandStatus::Implemented, run: branch_configure_push_remote, effects: &[] },
        command! { id: "branch.configure", scope: Scope::MenuAction, doc: "Configure branch and repository settings", status: CommandStatus::Implemented, run: branch_configure, effects: &[] },
        command! { id: "tag.create", scope: Scope::MenuAction, doc: "Create a lightweight tag at a revision", status: CommandStatus::Implemented, run: tag_create, effects: &[] },
        command! { id: "tag.delete", scope: Scope::MenuAction, doc: "Delete a tag", status: CommandStatus::Implemented, run: tag_delete, destructive: true, effects: &[] },
        command! { id: "remote.add", scope: Scope::MenuAction, doc: "Add a remote", status: CommandStatus::Implemented, run: remote_add, effects: &[] },
        command! { id: "remote.remove", scope: Scope::MenuAction, doc: "Remove a remote", status: CommandStatus::Implemented, run: remote_remove, destructive: true, effects: &[] },
        command! { id: "remote.rename", scope: Scope::MenuAction, doc: "Rename a remote", status: CommandStatus::Implemented, run: remote_rename, effects: &[] },
        command! { id: "remote.configure", scope: Scope::MenuAction, doc: "Configure remote URLs", status: CommandStatus::Implemented, run: remote_configure, effects: &[] },
        command! { id: "remote.prune", scope: Scope::MenuAction, doc: "Prune stale tracking branches of a remote", status: CommandStatus::Implemented, run: remote_prune, effects: &[] },
        command! { id: "reset.mixed", scope: Scope::MenuAction, doc: "Reset HEAD and the index to a revision", status: CommandStatus::Implemented, run: reset_mixed, effects: &[] },
        command! { id: "reset.soft", scope: Scope::MenuAction, doc: "Move HEAD to a revision", status: CommandStatus::Implemented, run: reset_soft, effects: &[] },
        command! { id: "reset.hard", scope: Scope::MenuAction, doc: "Reset HEAD, index and worktree to a revision", status: CommandStatus::Implemented, run: reset_hard, destructive: true, effects: &[] },
        command! { id: "reset.keep", scope: Scope::MenuAction, doc: "Reset HEAD and the index to a revision, keeping local changes", status: CommandStatus::Implemented, run: reset_keep, effects: &[] },
        command! { id: "reset.branch", scope: Scope::MenuAction, doc: "Reset a branch to a revision", status: CommandStatus::Implemented, run: branch_reset, effects: &[] },
        command! { id: "branch.spinoff", scope: Scope::MenuAction, doc: "Create a branch from the current branch's unpushed commits and check it out", status: CommandStatus::Implemented, run: branch_spinoff, effects: &[] },
        command! { id: "branch.spinout", scope: Scope::MenuAction, doc: "Create a branch from the current branch's unpushed commits without switching", status: CommandStatus::Implemented, run: branch_spinout, effects: &[] },
        command! {
            id: "status.unstage",
            scope: Scope::Status,
            doc: "Unstage the change at point",
            status: CommandStatus::Implemented,
            run: unstage,
            effects: &[],
        },
        command! {
            id: "status.stage-all",
            scope: Scope::Status,
            doc: "Stage all unstaged changes",
            status: CommandStatus::Implemented,
            run: stage_all,
            effects: &[],
        },
        command! {
            id: "status.unstage-all",
            scope: Scope::Status,
            doc: "Unstage all staged changes",
            status: CommandStatus::Implemented,
            run: unstage_all,
            effects: &[],
        },
    ];

    commands.extend([
        command! {
            id: "common.cancel",
            scope: Scope::Common,
            doc: "Cancel the current operation",
            status: CommandStatus::Implemented,
            run: cancel,
            effects: &[],
            target: CommandTarget::View,
        },
        command! {
            id: "common.confirm",
            scope: Scope::Common,
            doc: "Confirm the current selection",
            status: CommandStatus::Implemented,
            run: confirm,
            effects: &[],
        },
        command! {
            id: "common.quit",
            scope: Scope::Common,
            doc: "Close all views",
            status: CommandStatus::Implemented,
            run: quit,
            effects: &[],
            target: CommandTarget::View,
        },
        command! {
            id: "common.cycle-visibility",
            scope: Scope::Common,
            doc: "Cycle the visibility of every section",
            status: CommandStatus::Implemented,
            run: cycle_visibility,
            effects: &[],
        },
        command! {
            id: "common.next-sibling",
            scope: Scope::Common,
            doc: "Move to the next sibling",
            status: CommandStatus::Implemented,
            run: next_sibling,
            effects: &[],
        },
        command! {
            id: "common.prev-sibling",
            scope: Scope::Common,
            doc: "Move to the previous sibling",
            status: CommandStatus::Implemented,
            run: prev_sibling,
            effects: &[],
        },
        command! {
            id: "common.parent-section",
            scope: Scope::Common,
            doc: "Move to the parent section",
            status: CommandStatus::Implemented,
            run: parent_section,
            effects: &[],
        },
        command! {
            id: "common.toggle-text-mode",
            scope: Scope::Common,
            doc: "Toggle text mode",
            status: CommandStatus::Implemented,
            run: toggle_text_mode,
            effects: &[],
        },
        command! {
            id: "common.copy-value",
            scope: Scope::Common,
            doc: "Copy the value at point",
            status: CommandStatus::Implemented,
            run: copy_value,
            effects: &[EffectKind::Clipboard],
            target: CommandTarget::View,
        },
        command! {
            id: "common.visit",
            scope: Scope::Common,
            doc: "Visit the thing at point",
            status: CommandStatus::Implemented,
            run: visit,
            effects: &[EffectKind::VisitFile],
        },
        command! {
            id: "status.discard",
            scope: Scope::Status,
            doc: "Discard the change at point",
            status: CommandStatus::Implemented,
            run: discard,
            destructive: true,
            effects: &[],
        },
        planned(
            "status.reverse",
            Scope::Status,
            "Reverse-apply the change at point",
            "R-3.6",
        ),
        planned(
            "status.apply",
            Scope::Status,
            "Apply the change at point",
            "R-8.2",
        ),
        command! {
            id: "patch.apply-plain",
            scope: Scope::MenuAction,
            doc: "Apply a plain patch file",
            status: CommandStatus::Implemented,
            run: patch_apply_plain,
            effects: &[],
        },
        command! {
            id: "open.dispatch",
            scope: Scope::Common,
            doc: "Show the dispatch menu",
            status: CommandStatus::Implemented,
            run: open_dispatch,
            effects: &[],
            target: CommandTarget::View,
        },
        command! {
            id: "open.commit",
            scope: Scope::Status,
            doc: "Open the commit menu",
            status: CommandStatus::Implemented,
            run: open_commit,
            effects: &[],
        },
        command! {
            id: "commit.create",
            scope: Scope::MenuAction,
            doc: "Commit",
            status: CommandStatus::Implemented,
            run: commit_create,
            effects: &[EffectKind::EditDocument],
        },
        command! { id: "merge.plain", scope: Scope::MenuAction, doc: "Merge a branch or revision", status: CommandStatus::Implemented, run: merge_plain, effects: &[] },
        command! { id: "merge.abort", scope: Scope::MenuAction, doc: "Abort the merge in progress", status: CommandStatus::Implemented, run: merge_abort, effects: &[] },
        command! { id: "merge.mergetool", scope: Scope::MenuAction, doc: "Open the native merge tool for unresolved conflicts", status: CommandStatus::Implemented, run: merge_tool, effects: &[EffectKind::OpenMergeTool] },
        command! { id: "rebase.continue", scope: Scope::MenuAction, doc: "Continue rebase", status: CommandStatus::Implemented, run: rebase_continue, effects: &[] },
        command! { id: "rebase.skip", scope: Scope::MenuAction, doc: "Skip rebase commit", status: CommandStatus::Implemented, run: rebase_skip, effects: &[] },
        command! { id: "rebase.abort", scope: Scope::MenuAction, doc: "Abort rebase", status: CommandStatus::Implemented, run: rebase_abort, effects: &[] },
        command! { id: "rebase.edit-todo", scope: Scope::MenuAction, doc: "Edit paused rebase todo", status: CommandStatus::Implemented, run: rebase_edit_todo, effects: &[] },
        command! { id: "rebase.interactive", scope: Scope::MenuAction, doc: "Select base and edit initial rebase plan", status: CommandStatus::Implemented, run: rebase_initial, effects: &[] },
        command! { id: "rebase.todo-set-action", scope: Scope::RebaseTodo, doc: "Change todo action", status: CommandStatus::Implemented, run: rebase_todo_set_action, effects: &[] },
        command! { id: "rebase.todo-move-before", scope: Scope::RebaseTodo, doc: "Move todo commit", status: CommandStatus::Implemented, run: rebase_todo_move_before, effects: &[] },
        command! { id: "rebase.todo-submit", scope: Scope::RebaseTodo, doc: "Submit rebase todo", status: CommandStatus::Implemented, run: rebase_todo_submit, effects: &[] },
        command! { id: "rebase.todo-pick", scope: Scope::RebaseTodo, doc: "Mark todo commit pick", status: CommandStatus::Implemented, run: rebase_todo_pick, effects: &[] },
        command! { id: "rebase.todo-reword", scope: Scope::RebaseTodo, doc: "Mark todo commit reword", status: CommandStatus::Implemented, run: rebase_todo_reword, effects: &[] },
        command! { id: "rebase.todo-edit", scope: Scope::RebaseTodo, doc: "Mark todo commit edit", status: CommandStatus::Implemented, run: rebase_todo_edit, effects: &[] },
        command! { id: "rebase.todo-squash", scope: Scope::RebaseTodo, doc: "Mark todo commit squash", status: CommandStatus::Implemented, run: rebase_todo_squash, effects: &[] },
        command! { id: "rebase.todo-fixup", scope: Scope::RebaseTodo, doc: "Mark todo commit fixup", status: CommandStatus::Implemented, run: rebase_todo_fixup, effects: &[] },
        command! { id: "rebase.todo-drop", scope: Scope::RebaseTodo, doc: "Mark todo commit drop", status: CommandStatus::Implemented, run: rebase_todo_drop, effects: &[] },
        command! { id: "rebase.todo-up", scope: Scope::RebaseTodo, doc: "Move todo commit up", status: CommandStatus::Implemented, run: rebase_todo_up, effects: &[] },
        command! { id: "rebase.todo-down", scope: Scope::RebaseTodo, doc: "Move todo commit down", status: CommandStatus::Implemented, run: rebase_todo_down, effects: &[] },
        command! {
            id: "commit.amend",
            scope: Scope::MenuAction,
            doc: "Amend HEAD",
            status: CommandStatus::Implemented,
            run: commit_amend,
            effects: &[EffectKind::EditDocument],
        },
        command! {
            id: "commit.extend",
            scope: Scope::MenuAction,
            doc: "Extend HEAD without editing its message",
            status: CommandStatus::Implemented,
            run: commit_extend,
            destructive: true,
            effects: &[EffectKind::EditDocument],
        },
        command! {
            id: "commit.reword",
            scope: Scope::MenuAction,
            doc: "Reword HEAD",
            status: CommandStatus::Implemented,
            run: commit_reword,
            effects: &[EffectKind::EditDocument],
        },
        command! {
            id: "commit.fixup",
            scope: Scope::MenuAction,
            doc: "Create a fixup commit",
            status: CommandStatus::Implemented,
            run: commit_fixup,
            effects: &[],
        },
        command! {
            id: "commit.squash",
            scope: Scope::MenuAction,
            doc: "Create a squash commit",
            status: CommandStatus::Implemented,
            run: commit_squash,
            effects: &[],
        },
        command! {
            id: "commit.absorb",
            scope: Scope::MenuAction,
            doc: "Absorb staged changes with git-absorb",
            status: CommandStatus::Implemented,
            run: commit_absorb,
            effects: &[],
        },
        command! {
            id: "commit.absorb-and-rebase",
            scope: Scope::Status,
            doc: "Absorb staged changes with git-absorb and rebase",
            status: CommandStatus::Implemented,
            run: commit_absorb_and_rebase,
            effects: &[],
        },
        command! {
            id: "commit.instant-fixup",
            scope: Scope::MenuAction,
            doc: "Instantly fix up a selected commit",
            status: CommandStatus::Implemented,
            run: commit_instant_fixup,
            effects: &[],
        },
        command! {
            id: "commit.instant-squash",
            scope: Scope::MenuAction,
            doc: "Instantly squash into a selected commit",
            status: CommandStatus::Implemented,
            run: commit_instant_squash,
            effects: &[],
        },
        command! {
            id: "commit.reword-past",
            scope: Scope::MenuAction,
            doc: "Reword a selected past commit",
            status: CommandStatus::Implemented,
            run: commit_reword_past,
            effects: &[],
        },
        menu("open.branch", "Open the branch menu", open_branch),
        menu("open.config", "Open the config menu", open_config),
        command! { id: "config.set-user-name", scope: Scope::MenuAction, doc: "Set the user.name configuration value", status: CommandStatus::Implemented, run: config_set_user_name, effects: &[] },
        command! { id: "config.set-user-email", scope: Scope::MenuAction, doc: "Set the user.email configuration value", status: CommandStatus::Implemented, run: config_set_user_email, effects: &[] },
        command! { id: "config.set-pull-rebase", scope: Scope::MenuAction, doc: "Set the pull.rebase configuration value", status: CommandStatus::Implemented, run: config_set_pull_rebase, effects: &[] },
        command! { id: "config.set-push-default", scope: Scope::MenuAction, doc: "Set the push.default configuration value", status: CommandStatus::Implemented, run: config_set_push_default, effects: &[] },
        command! { id: "config.set-server-profile", scope: Scope::MenuAction, doc: "Set the profile in the user config", status: CommandStatus::Implemented, run: config_set_server_profile, effects: &[] },
        command! { id: "config.set-server-diff-context", scope: Scope::MenuAction, doc: "Set diff.context in the user config", status: CommandStatus::Implemented, run: config_set_server_diff_context, effects: &[] },
        command! { id: "config.set-server-section-visibility", scope: Scope::MenuAction, doc: "Set sections.default_visibility in the user config", status: CommandStatus::Implemented, run: config_set_server_section_visibility, effects: &[] },
        command! { id: "config.set-server-key-hints", scope: Scope::MenuAction, doc: "Set status.key_hints in the user config", status: CommandStatus::Implemented, run: config_set_server_key_hints, effects: &[] },
        command! { id: "config.set-server-plain-max-lines", scope: Scope::MenuAction, doc: "Set plain.max_section_lines in the user config", status: CommandStatus::Implemented, run: config_set_server_plain_max_lines, effects: &[] },
        command! { id: "config.set-server-title-style", scope: Scope::MenuAction, doc: "Set actions.title_style in the user config", status: CommandStatus::Implemented, run: config_set_server_title_style, effects: &[] },
        command! { id: "config.set-server-pick-max-items", scope: Scope::MenuAction, doc: "Set pick.max_items in the user config", status: CommandStatus::Implemented, run: config_set_server_pick_max_items, effects: &[] },
        menu("open.log", "Open the log menu", open_log),
        command! {
            id: "log.current",
            scope: Scope::MenuAction,
            doc: "Show the current log",
            status: CommandStatus::Implemented,
            run: open_current_log,
            effects: &[],
        },
        command! { id: "log.local-branches", scope: Scope::MenuAction, doc: "Show commits reachable from local branches", status: CommandStatus::Implemented, run: open_local_branch_log, effects: &[] },
        command! { id: "log.all-branches", scope: Scope::MenuAction, doc: "Show commits reachable from branches", status: CommandStatus::Implemented, run: open_all_branch_log, effects: &[] },
        command! { id: "log.all-references", scope: Scope::MenuAction, doc: "Show commits reachable from all refs", status: CommandStatus::Implemented, run: open_all_reference_log, effects: &[] },
        command! {
            id: "log.reflog-current",
            scope: Scope::MenuAction,
            doc: "Show the current branch's reflog",
            status: CommandStatus::Implemented,
            run: open_reflog,
            effects: &[],
        },
        command! {
            id: "log.load-more",
            scope: Scope::Log,
            doc: "Load more commits",
            status: CommandStatus::Implemented,
            run: log_load_more,
            effects: &[],
        },
        command! {
            id: "log.select-and-copy",
            scope: Scope::MenuAction,
            doc: "Select commits and copy their object IDs",
            status: CommandStatus::Implemented,
            run: select_and_copy,
            effects: &[EffectKind::Clipboard],
        },
        menu("open.diff", "Open the diff menu", open_diff),
        menu("open.fetch", "Open the fetch menu", open_fetch),
        command! { id: "fetch.from-pushremote", scope: Scope::MenuAction, doc: "Fetch from the current branch's push remote", status: CommandStatus::Implemented, run: fetch_from_pushremote, effects: &[] },
        command! { id: "fetch.from-upstream", scope: Scope::MenuAction, doc: "Fetch from the current branch's upstream remote", status: CommandStatus::Implemented, run: fetch_from_upstream, effects: &[] },
        command! { id: "fetch.all", scope: Scope::MenuAction, doc: "Fetch every configured remote", status: CommandStatus::Implemented, run: fetch_all, effects: &[] },
        command! { id: "pull.fetch-remotes", scope: Scope::MenuAction, doc: "Fetch every configured remote", status: CommandStatus::Implemented, run: pull_fetch_remotes, effects: &[] },
        command! { id: "pull.fetch-remotes-prune", scope: Scope::MenuAction, doc: "Fetch every configured remote and prune stale refs", status: CommandStatus::Implemented, run: pull_fetch_remotes_prune, effects: &[] },
        command! { id: "pull.from-pushremote", scope: Scope::MenuAction, doc: "Pull the current branch from its push remote", status: CommandStatus::Implemented, run: pull_from_pushremote, effects: &[] },
        command! { id: "pull.from-upstream", scope: Scope::MenuAction, doc: "Pull the current branch from its upstream branch", status: CommandStatus::Implemented, run: pull_from_upstream, effects: &[] },
        command! { id: "pull.other", scope: Scope::MenuAction, doc: "Pull the current branch from another remote", status: CommandStatus::Implemented, run: pull_other, effects: &[] },
        command! { id: "push.to-pushremote", scope: Scope::MenuAction, doc: "Push the current branch to its push remote", status: CommandStatus::Implemented, run: push_to_pushremote, destructive: true, effects: &[] },
        command! { id: "push.to-upstream", scope: Scope::MenuAction, doc: "Push the current branch to its upstream branch", status: CommandStatus::Implemented, run: push_to_upstream, destructive: true, effects: &[] },
        command! { id: "push.other", scope: Scope::MenuAction, doc: "Push the current branch to another remote", status: CommandStatus::Implemented, run: push_other, destructive: true, effects: &[] },
        menu("open.pull", "Open the pull menu", open_pull),
        menu("open.push", "Open the push menu", open_push),
        menu("open.merge", "Open the merge menu", open_merge),
        menu("open.rebase", "Open the rebase menu", open_rebase),
        menu("open.stash", "Open the stash menu", open_stash),
        command! { id: "stash.list", scope: Scope::MenuAction, doc: "List stashes", status: CommandStatus::Implemented, run: stash_list, effects: &[] },
        command! { id: "stash.show", scope: Scope::MenuAction, doc: "Show the stash at point", status: CommandStatus::Implemented, run: stash_show, effects: &[] },
        command! { id: "stash.apply", scope: Scope::MenuAction, doc: "Apply the stash at point", status: CommandStatus::Implemented, run: stash_apply, effects: &[] },
        command! { id: "stash.pop", scope: Scope::MenuAction, doc: "Pop the stash at point", status: CommandStatus::Implemented, run: stash_pop, effects: &[] },
        command! { id: "stash.drop", scope: Scope::MenuAction, doc: "Drop the stash at point", status: CommandStatus::Implemented, run: stash_drop, destructive: true, effects: &[] },
        command! { id: "stash.branch", scope: Scope::MenuAction, doc: "Create a branch from the stash at point", status: CommandStatus::Implemented, run: stash_branch, effects: &[] },
        menu("open.tag", "Open the tag menu", open_tag),
        menu("open.reset", "Open the reset menu", open_reset),
        menu("open.revert", "Open the revert menu", open_revert),
        menu(
            "open.cherry-pick",
            "Open the cherry-pick menu",
            open_cherry_pick,
        ),
        menu("open.bisect", "Open the bisect menu", open_bisect),
        menu("open.remote", "Open the remote menu", open_remote),
        menu("open.submodule", "Open the submodule menu", open_submodule),
        command! { id: "submodule.list", scope: Scope::MenuAction, doc: "List modules", status: CommandStatus::Implemented, run: submodule_list, effects: &[] },
        command! { id: "submodule.populate", scope: Scope::MenuAction, doc: "Initialize a submodule", status: CommandStatus::Implemented, run: submodule_populate, effects: &[] },
        command! { id: "submodule.update", scope: Scope::MenuAction, doc: "Update a submodule to its recorded commit", status: CommandStatus::Implemented, run: submodule_update, effects: &[] },
        command! { id: "submodule.synchronize", scope: Scope::MenuAction, doc: "Synchronize a submodule's URL", status: CommandStatus::Implemented, run: submodule_synchronize, effects: &[] },
        command! { id: "submodule.fetch", scope: Scope::MenuAction, doc: "Fetch every populated submodule", status: CommandStatus::Implemented, run: submodule_fetch, effects: &[] },
        command! { id: "submodule.add", scope: Scope::MenuAction, doc: "Add a submodule", status: CommandStatus::Implemented, run: submodule_add, effects: &[] },
        command! { id: "submodule.register", scope: Scope::MenuAction, doc: "Register a configured submodule", status: CommandStatus::Implemented, run: submodule_register, effects: &[] },
        command! { id: "submodule.unpopulate", scope: Scope::MenuAction, doc: "Deinitialize a submodule", status: CommandStatus::Implemented, run: submodule_unpopulate, effects: &[] },
        command! { id: "submodule.remove", scope: Scope::MenuAction, doc: "Remove a submodule", status: CommandStatus::Implemented, run: submodule_remove, effects: &[] },
        menu("open.worktree", "Open the worktree menu", open_worktree),
        menu("open.ignore", "Open the ignore menu", open_ignore),
        menu("open.notes", "Open the Notes menu", open_notes),
        command! { id: "notes.read", scope: Scope::MenuAction, doc: "Read a note on an explicit commit", status: CommandStatus::Implemented, run: notes_read, effects: &[] },
        command! { id: "notes.add", scope: Scope::MenuAction, doc: "Add a note to an explicit commit", status: CommandStatus::Implemented, run: notes_add, effects: &[] },
        command! { id: "notes.edit", scope: Scope::MenuAction, doc: "Edit a note on an explicit commit", status: CommandStatus::Implemented, run: notes_edit, effects: &[] },
        command! { id: "notes.remove", scope: Scope::MenuAction, doc: "Remove a note from an explicit commit", status: CommandStatus::Implemented, run: notes_remove, destructive: true, effects: &[] },
        command! { id: "ignore.topdir", scope: Scope::MenuAction, doc: "Ignore the selected file in the root .gitignore", status: CommandStatus::Implemented, run: ignore_topdir, effects: &[] },
        command! { id: "ignore.subdir", scope: Scope::MenuAction, doc: "Ignore the selected file in its parent .gitignore", status: CommandStatus::Implemented, run: ignore_subdir, effects: &[] },
        command! { id: "ignore.gitdir", scope: Scope::MenuAction, doc: "Ignore the selected file in repository info/exclude", status: CommandStatus::Implemented, run: ignore_gitdir, effects: &[] },
        command! { id: "ignore.system", scope: Scope::MenuAction, doc: "Ignore the selected file in the user excludes file", status: CommandStatus::Implemented, run: ignore_system, effects: &[] },
        command! { id: "ignore.skip-worktree", scope: Scope::MenuAction, doc: "Set skip-worktree on one explicit tracked path", status: CommandStatus::Implemented, run: ignore_skip_worktree, effects: &[] },
        command! { id: "ignore.no-skip-worktree", scope: Scope::MenuAction, doc: "Clear skip-worktree on one explicit tracked path", status: CommandStatus::Implemented, run: ignore_no_skip_worktree, effects: &[] },
        command! { id: "ignore.assume-unchanged", scope: Scope::MenuAction, doc: "Set assume-unchanged on one explicit tracked path", status: CommandStatus::Implemented, run: ignore_assume_unchanged, effects: &[] },
        command! { id: "ignore.no-assume-unchanged", scope: Scope::MenuAction, doc: "Clear assume-unchanged on one explicit tracked path", status: CommandStatus::Implemented, run: ignore_no_assume_unchanged, effects: &[] },
        menu(
            "open.patch-apply",
            "Open the apply-patches menu",
            open_patch_apply,
        ),
        menu(
            "open.patch-create",
            "Open the format-patches menu",
            open_patch_create,
        ),
        planned("open.refs", Scope::Status, "Open the refs view", "R-5.3"),
        command! {
            id: "open.cherries",
            scope: Scope::Status,
            doc: "Open the cherry view",
            status: CommandStatus::Implemented,
            run: open_cherries,
            effects: &[],
        },
        command! {
            id: "open.run",
            scope: Scope::Status,
            doc: "Run a Git command",
            status: CommandStatus::Implemented,
            run: open_run,
            effects: &[],
        },
        command! {
            id: "open.process-log",
            scope: Scope::Status,
            doc: "Open the process log",
            status: CommandStatus::Implemented,
            run: open_process_log,
            effects: &[],
        },
        command! {
            id: "process-log.clear",
            scope: Scope::ProcessLog,
            doc: "Clear the process log",
            status: CommandStatus::Implemented,
            run: clear_process_log,
            effects: &[],
        },
        command! {
            id: "select.toggle-mark",
            scope: Scope::Select,
            doc: "Toggle the mark on the commit at point",
            status: CommandStatus::Implemented,
            run: toggle_commit_mark,
            effects: &[],
        },
        command! {
            id: "select.enter-rev",
            scope: Scope::Select,
            doc: "Enter a revision by hand",
            status: CommandStatus::Implemented,
            run: enter_revision,
            effects: &[],
        },
        command! {
            id: "select.inspect",
            scope: Scope::Select,
            doc: "Open the commit at point in a revision view, keeping the selection",
            status: CommandStatus::Implemented,
            run: inspect_commit,
            effects: &[],
        },
        command! {
            id: "menu.save-args",
            scope: Scope::Menu,
            doc: "Save the menu arguments",
            status: CommandStatus::Implemented,
            run: save_menu_args,
            effects: &[],
            target: CommandTarget::View,
        },
        command! {
            id: "menu.reset-args",
            scope: Scope::Menu,
            doc: "Reset the menu arguments",
            status: CommandStatus::Implemented,
            run: reset_menu_args,
            effects: &[],
            target: CommandTarget::View,
        },
        planned(
            "commit-message.history-prev",
            Scope::CommitMessage,
            "Recall the previous commit message",
            "R-EDIT-HISTORY",
        ),
        planned(
            "commit-message.history-next",
            Scope::CommitMessage,
            "Recall the next commit message",
            "R-EDIT-HISTORY",
        ),
        command! {
            id: "commit-message.add-signoff",
            scope: Scope::CommitMessage,
            doc: "Add a Signed-off-by trailer",
            status: CommandStatus::Implemented,
            run: add_signoff,
            effects: &[],
        },
    ]);

    // Every menu action is a registry command too: the menu item carries the
    // label and status for rendering, the registry entry is what a future
    // implementation will run. Actions that are already registered (the
    // `open.*` openers) are not duplicated.
    for def in crate::menus::all() {
        for group in &def.groups {
            for item in &group.items {
                let crate::menus::ItemDef::Action {
                    command,
                    label,
                    roadmap,
                    ..
                } = item
                else {
                    continue;
                };
                if roadmap.is_empty() || commands.iter().any(|existing| existing.id == *command) {
                    continue;
                }
                commands.push(planned(command, Scope::MenuAction, label, roadmap));
                if let Some(registered) = commands.last_mut() {
                    registered.destructive = matches!(
                        *command,
                        "reset.hard"
                            | "branch.delete"
                            | "tag.delete"
                            | "worktree.delete"
                            | "stash.drop"
                    ) || command.starts_with("push.");
                }
            }
        }
    }

    Registry { commands }
}

fn refresh(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    Ok(CommandOutcome {
        refresh: true,
        ..Default::default()
    })
}

fn rebase_continue(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    rebase_action(ctx, |repo| repo.rebase_continue())
}

fn rebase_skip(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    rebase_action(ctx, |repo| repo.rebase_skip())
}

fn rebase_abort(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    rebase_action(ctx, |repo| repo.rebase_abort())
}

fn rebase_edit_todo(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    Ok(CommandOutcome {
        open_view: Some((ViewKind::RebaseTodo, Placement::Main)),
        ..Default::default()
    })
}

fn rebase_initial(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(switches) = rebase_switches(ctx)? else {
        return Ok(CommandOutcome::default());
    };
    Ok(CommandOutcome {
        open_selection: Some(SelectionRequest {
            options: crate::git::GitLogOptions::default(),
            settings: CommitSelection {
                purpose: "initial rebase base".to_string(),
                prompt: "Select the exclusive rebase base".to_string(),
                multi: false,
                allow_free_text: false,
            },
            operation: SelectionOperation::InitialRebase(switches),
        }),
        ..Default::default()
    })
}

fn rebase_todo_set_action(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let oid = ctx
        .cursor
        .and_then(|cursor| {
            ctx.view
                .command_source_tree()
                .unwrap_or_else(|| ctx.view.tree())
                .navigation_node(cursor.line)
        })
        .and_then(|node| node.commit.clone());
    let action = ctx
        .args
        .and_then(|args| args.get("action"))
        .and_then(serde_json::Value::as_str)
        .unwrap_or("");
    let action = match action {
        "pick" => crate::rebase_todo::TodoAction::Pick,
        "reword" => crate::rebase_todo::TodoAction::Reword,
        "edit" => crate::rebase_todo::TodoAction::Edit,
        "squash" => crate::rebase_todo::TodoAction::Squash,
        "fixup" => crate::rebase_todo::TodoAction::Fixup,
        "drop" => crate::rebase_todo::TodoAction::Drop,
        _ => {
            ctx.effects.push(Effect::message(
                MessageLevel::Warn,
                "Invalid rebase todo action",
            ));
            return Ok(CommandOutcome::default());
        }
    };
    let Some(oid) = oid else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            "Select a todo commit first",
        ));
        return Ok(CommandOutcome::default());
    };
    match ctx
        .view
        .rebase_todo_mut()
        .ok_or_else(|| crate::Error::new("rebase todo view unavailable"))?
        .set_action(&oid, action)
    {
        Ok(()) => Ok(CommandOutcome {
            refresh: true,
            ..Default::default()
        }),
        Err(error) => {
            ctx.effects
                .push(Effect::message(MessageLevel::Warn, error.to_string()));
            Ok(CommandOutcome::default())
        }
    }
}

fn rebase_todo_move_before(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let oid = ctx
        .cursor
        .and_then(|cursor| {
            ctx.view
                .command_source_tree()
                .unwrap_or_else(|| ctx.view.tree())
                .navigation_node(cursor.line)
        })
        .and_then(|node| node.commit.clone());
    let before = ctx
        .args
        .and_then(|args| args.get("before"))
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned);
    let Some(oid) = oid else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            "Select a todo commit first",
        ));
        return Ok(CommandOutcome::default());
    };
    match ctx
        .view
        .rebase_todo_mut()
        .ok_or_else(|| crate::Error::new("rebase todo view unavailable"))?
        .move_before(&oid, before.as_deref())
    {
        Ok(()) => Ok(CommandOutcome {
            refresh: true,
            ..Default::default()
        }),
        Err(error) => {
            ctx.effects
                .push(Effect::message(MessageLevel::Warn, error.to_string()));
            Ok(CommandOutcome::default())
        }
    }
}

fn rebase_todo_submit(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let view = ctx
        .view
        .rebase_todo_mut()
        .ok_or_else(|| crate::Error::new("rebase todo view unavailable"))?;
    if let Some(plan) = view.prepared_plan() {
        return Ok(CommandOutcome {
            pop: true,
            commit: Some(crate::git::RepositoryOperation::PreparedRebase(Box::new(
                plan,
            ))),
            ..Default::default()
        });
    }
    match view.submit(&[]) {
        Ok(crate::rebase_todo_view::SubmitOutcome::Saved) => Ok(CommandOutcome {
            pop: true,
            ..Default::default()
        }),
        Ok(crate::rebase_todo_view::SubmitOutcome::Started(Ok(()))) => Ok(CommandOutcome {
            pop: true,
            refresh: true,
            ..Default::default()
        }),
        Ok(crate::rebase_todo_view::SubmitOutcome::Started(Err(error))) => {
            ctx.effects
                .push(Effect::message(MessageLevel::Warn, error.to_string()));
            Ok(CommandOutcome {
                pop: true,
                refresh: true,
                ..Default::default()
            })
        }
        Err(error) => {
            ctx.effects
                .push(Effect::message(MessageLevel::Warn, error.to_string()));
            Ok(CommandOutcome {
                refresh: true,
                ..Default::default()
            })
        }
    }
}

fn rebase_todo_pick(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    rebase_todo_action_key(ctx, crate::rebase_todo::TodoAction::Pick)
}
fn rebase_todo_reword(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    rebase_todo_action_key(ctx, crate::rebase_todo::TodoAction::Reword)
}
fn rebase_todo_edit(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    rebase_todo_action_key(ctx, crate::rebase_todo::TodoAction::Edit)
}
fn rebase_todo_squash(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    rebase_todo_action_key(ctx, crate::rebase_todo::TodoAction::Squash)
}
fn rebase_todo_fixup(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    rebase_todo_action_key(ctx, crate::rebase_todo::TodoAction::Fixup)
}
fn rebase_todo_drop(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    rebase_todo_action_key(ctx, crate::rebase_todo::TodoAction::Drop)
}

fn rebase_todo_action_key(
    ctx: &mut CommandCtx<'_>,
    action: crate::rebase_todo::TodoAction,
) -> Result<CommandOutcome> {
    let oid = ctx
        .cursor
        .and_then(|cursor| {
            ctx.view
                .command_source_tree()
                .unwrap_or_else(|| ctx.view.tree())
                .navigation_node(cursor.line)
        })
        .and_then(|node| node.commit.clone());
    let Some(oid) = oid else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            "Select a todo commit first",
        ));
        return Ok(CommandOutcome::default());
    };
    match ctx
        .view
        .rebase_todo_mut()
        .ok_or_else(|| crate::Error::new("rebase todo view unavailable"))?
        .set_action(&oid, action)
    {
        Ok(()) => Ok(CommandOutcome {
            refresh: true,
            ..Default::default()
        }),
        Err(error) => {
            ctx.effects
                .push(Effect::message(MessageLevel::Warn, error.to_string()));
            Ok(CommandOutcome::default())
        }
    }
}

fn rebase_todo_up(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    rebase_todo_move_key(ctx, true)
}
fn rebase_todo_down(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    rebase_todo_move_key(ctx, false)
}
fn rebase_todo_move_key(ctx: &mut CommandCtx<'_>, up: bool) -> Result<CommandOutcome> {
    let tree = ctx
        .view
        .command_source_tree()
        .unwrap_or_else(|| ctx.view.tree());
    let selected = ctx
        .cursor
        .and_then(|cursor| tree.navigation_node(cursor.line))
        .and_then(|node| node.commit.clone());
    let Some(selected) = selected else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            "Select a todo commit first",
        ));
        return Ok(CommandOutcome::default());
    };
    let view = ctx
        .view
        .rebase_todo_mut()
        .ok_or_else(|| crate::Error::new("rebase todo view unavailable"))?;
    match view.move_relative(&selected, up) {
        Ok(()) => Ok(CommandOutcome {
            refresh: true,
            ..Default::default()
        }),
        Err(error) => {
            ctx.effects
                .push(Effect::message(MessageLevel::Warn, error.to_string()));
            Ok(CommandOutcome::default())
        }
    }
}

fn rebase_action(
    ctx: &mut CommandCtx<'_>,
    action: impl FnOnce(&GitRepo) -> Result<()>,
) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    if let Err(err) = action(&repo) {
        ctx.effects.push(Effect::Message {
            level: MessageLevel::Warn,
            text: err.to_string(),
            hint: None,
            detail: None,
        });
    }
    Ok(CommandOutcome {
        refresh: true,
        ..Default::default()
    })
}

/// Ask for the branch or revision to merge into the current branch.
fn merge_plain(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Merge branch or revision", "", "Branch or revision"),
            PromptAction::MergePlain,
        )),
        ..Default::default()
    })
}

/// Merge the answered target and report the classified outcome.
fn merge_plain_answered(ctx: &mut CommandCtx<'_>, answer: PromptValue) -> Result<CommandOutcome> {
    let Some(target) = prompt_text(answer) else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            "Enter a branch or revision to merge",
        ));
        return Ok(CommandOutcome::default());
    };
    let repo = GitRepo::open(ctx.repo_path)?;
    let outcome = repo
        .merge_operation("Check the branch or revision name, then try again.", || {
            repo.merge(&target)
        })?;
    report_merge_outcome(ctx, outcome, format!("Merged {target}"))
}

/// Apply the plain patch file named at the prompt.
fn patch_apply_plain(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Apply plain patch", "", "Patch file"),
            PromptAction::PatchApplyPlain,
        )),
        ..Default::default()
    })
}

/// Resolve a prompt-supplied patch path to a readable file inside the repository.
///
/// Option-like and out-of-repo paths are refused here, before Git sees them.
/// The returned path is relative to the repository root: Git runs with the
/// root as its working directory, and an absolute canonical path is not
/// portable there (notably the Windows canonical `\\?\` prefix).
fn resolve_patch_path(root: &Path, input: &str) -> std::result::Result<PathBuf, &'static str> {
    if input.starts_with('-') {
        return Err("the path must not start with '-'");
    }
    let candidate = if Path::new(input).is_absolute() {
        PathBuf::from(input)
    } else {
        root.join(input)
    };
    let canonical = crate::path::canonical_existing(&candidate)
        .map_err(|_| "the patch file is missing or unreadable")?;
    let root =
        crate::path::canonical_existing(root).map_err(|_| "the repository root is unreadable")?;
    if !canonical.starts_with(&root) {
        return Err("the patch file is outside the repository");
    }
    if !canonical.is_file() {
        return Err("the patch path is not a file");
    }
    std::fs::File::open(&canonical).map_err(|_| "the patch file is unreadable")?;
    canonical
        .strip_prefix(&root)
        .map(Path::to_path_buf)
        .map_err(|_| "the patch file is outside the repository")
}

/// Build the warning for a patch Git refused.
fn patch_refusal(patch: &str, err: &crate::Error) -> Effect {
    match err.user_error() {
        Some(user) => Effect::Message {
            level: MessageLevel::Warn,
            text: format!("Cannot apply patch {patch}: {}", user.summary),
            hint: user.hint,
            detail: user.detail,
        },
        None => Effect::Message {
            level: MessageLevel::Warn,
            text: format!("Cannot apply patch {patch}: {err}"),
            hint: None,
            detail: None,
        },
    }
}

/// `--check` the patch, then apply it; a refusal never mutates the worktree.
fn apply_plain_patch(
    ctx: &mut CommandCtx<'_>,
    repo: &GitRepo,
    input: &str,
) -> Result<CommandOutcome> {
    let path = match resolve_patch_path(repo.root(), input) {
        Ok(path) => path,
        Err(reason) => {
            ctx.effects.push(Effect::Message {
                level: MessageLevel::Warn,
                text: format!("Cannot apply patch {input}: {reason}"),
                hint: None,
                detail: None,
            });
            return Ok(CommandOutcome {
                refresh: true,
                ..Default::default()
            });
        }
    };
    let display = path.display().to_string();
    let file = path.to_string_lossy();
    if let Err(err) = repo.run_command(&["apply", "--check", "--", file.as_ref()]) {
        if err.git.is_none() {
            return Err(err);
        }
        ctx.effects.push(patch_refusal(&display, &err));
        return Ok(CommandOutcome {
            refresh: true,
            ..Default::default()
        });
    }
    match repo.run_command(&["apply", "--", file.as_ref()]) {
        Ok(_) => ctx.info(format!("Applied patch {display}")),
        Err(err) if err.git.is_some() && repo.has_unmerged_paths().unwrap_or(false) => {
            ctx.effects.push(Effect::Message {
                level: MessageLevel::Warn,
                text: errors::CONFLICT_SUMMARY.to_string(),
                hint: Some(errors::CONFLICT_HINT.to_string()),
                detail: None,
            });
        }
        Err(err) if err.git.is_some() => ctx.effects.push(patch_refusal(&display, &err)),
        Err(err) => return Err(err),
    }
    Ok(CommandOutcome {
        refresh: true,
        ..Default::default()
    })
}

#[cfg(test)]
mod patch_path_tests {
    use super::resolve_patch_path;

    fn repo_with_patch(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
        let patch = dir.join(name);
        if let Some(parent) = patch.parent() {
            std::fs::create_dir_all(parent).expect("create patch parent");
        }
        std::fs::write(&patch, "patch\n").expect("write patch");
        patch
    }

    #[test]
    fn git_facing_patch_path_is_repository_relative() {
        let dir = tempfile::tempdir().expect("temp repo root");
        let root = dir.path();
        repo_with_patch(root, "change.patch");
        let nested = repo_with_patch(root, "nested dir/change.patch");

        for input in [
            "change.patch".to_string(),
            root.join("change.patch").to_string_lossy().into_owned(),
            "nested dir/change.patch".to_string(),
            nested.to_string_lossy().into_owned(),
        ] {
            let resolved = resolve_patch_path(root, &input).expect("in-repo patch resolves");
            assert!(
                resolved.is_relative(),
                "Git-facing path must be repository-relative, got {resolved:?} for {input:?}"
            );
        }
        assert_eq!(
            resolve_patch_path(root, "change.patch").expect("relative resolves"),
            std::path::Path::new("change.patch")
        );
        assert_eq!(
            resolve_patch_path(root, "nested dir/change.patch").expect("nested resolves"),
            std::path::Path::new("nested dir/change.patch")
        );
        assert!(resolve_patch_path(root, "-oops.patch").is_err());
        assert!(resolve_patch_path(root, "missing.patch").is_err());
    }

    #[test]
    fn patch_path_refusals_keep_their_strings_and_precedence() {
        let dir = tempfile::tempdir().expect("temp repo root");
        let root = dir.path();
        repo_with_patch(root, "change.patch");
        std::fs::create_dir(root.join("a-dir")).expect("create dir");
        let outside_dir = tempfile::tempdir().expect("outside dir");
        let outside_patch = outside_dir.path().join("outside.patch");
        std::fs::write(&outside_patch, "patch\n").expect("write outside patch");

        assert_eq!(
            resolve_patch_path(root, "-oops.patch").unwrap_err(),
            "the path must not start with '-'"
        );
        assert_eq!(
            resolve_patch_path(root, "missing.patch").unwrap_err(),
            "the patch file is missing or unreadable"
        );
        // A missing path outside the repository still reports the candidate
        // error: candidate resolution runs before root resolution.
        assert_eq!(
            resolve_patch_path(
                root,
                &outside_dir.path().join("nope.patch").to_string_lossy()
            )
            .unwrap_err(),
            "the patch file is missing or unreadable"
        );
        assert_eq!(
            resolve_patch_path(root, &outside_patch.to_string_lossy()).unwrap_err(),
            "the patch file is outside the repository"
        );
        assert_eq!(
            resolve_patch_path(root, "a-dir").unwrap_err(),
            "the patch path is not a file"
        );

        // The candidate exists (absolute), but the root does not: the root
        // branch reports an unreadable repository root.
        let existing_absolute = root.join("change.patch").to_string_lossy().into_owned();
        assert_eq!(
            resolve_patch_path(&root.join("no-such-root"), &existing_absolute).unwrap_err(),
            "the repository root is unreadable"
        );
        // Candidate resolution precedes root resolution: both missing reports
        // the candidate error, not the root error.
        assert_eq!(
            resolve_patch_path(&root.join("no-such-root"), "missing.patch").unwrap_err(),
            "the patch file is missing or unreadable"
        );
    }

    #[cfg(unix)]
    #[test]
    fn patch_path_symlinks_resolve_through_the_filesystem() {
        let dir = tempfile::tempdir().expect("temp repo root");
        let root = dir.path();
        repo_with_patch(root, "change.patch");
        let outside_dir = tempfile::tempdir().expect("outside dir");
        let outside_patch = outside_dir.path().join("outside.patch");
        std::fs::write(&outside_patch, "patch\n").expect("write outside patch");

        // A dangling symlink cannot be resolved, so it stays a missing path.
        std::os::unix::fs::symlink(root.join("nope.patch"), root.join("dangling.patch"))
            .expect("symlink");
        assert_eq!(
            resolve_patch_path(root, "dangling.patch").unwrap_err(),
            "the patch file is missing or unreadable"
        );
        // An in-root symlink to an outside file escapes containment.
        std::os::unix::fs::symlink(&outside_patch, root.join("escape.patch")).expect("symlink");
        assert_eq!(
            resolve_patch_path(root, "escape.patch").unwrap_err(),
            "the patch file is outside the repository"
        );
    }
}

/// Abort the merge in progress, refusing when no merge owns the worktree.
fn merge_abort(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    if repo.merge_state()?.is_none() {
        ctx.effects.push(Effect::Message {
            level: MessageLevel::Warn,
            text: "No merge is in progress.".to_string(),
            hint: Some("Start a merge from the merge menu, then abort it.".to_string()),
            detail: None,
        });
        return Ok(CommandOutcome::default());
    }
    let outcome = repo.merge_operation("Check for local changes, then try again.", || {
        repo.merge_abort()
    })?;
    report_merge_outcome(ctx, outcome, "Aborted merge".to_string())
}

/// Open the native merge tool for the unresolved paths of the merge in progress.
///
/// Refuses without a merge and when the merge has no unresolved conflicts,
/// leaving `MERGE_HEAD` and the index untouched.
fn merge_tool(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    let Some(state) = repo.merge_state()? else {
        ctx.effects.push(Effect::Message {
            level: MessageLevel::Warn,
            text: "No merge is in progress.".to_string(),
            hint: Some("Start a merge from the merge menu, then open the merge tool.".to_string()),
            detail: None,
        });
        return Ok(CommandOutcome::default());
    };
    if !state.conflicted {
        ctx.effects.push(Effect::Message {
            level: MessageLevel::Warn,
            text: "The merge has no unresolved conflicts.".to_string(),
            hint: Some("Continue or abort the merge from the merge menu.".to_string()),
            detail: None,
        });
        return Ok(CommandOutcome::default());
    }
    let status = repo.status()?;
    let mut paths: Vec<String> = status
        .unstaged
        .iter()
        .filter(|file| file.status == "U")
        .map(|file| file.path.clone())
        .collect();
    paths.sort();
    paths.dedup();
    ctx.effects.push(Effect::OpenMergeTool { paths });
    Ok(CommandOutcome::default())
}

/// Report a merge outcome: success refreshes, a refusal keeps its hint, and a
/// conflicted result points at resolving the conflicts or aborting the merge.
fn report_merge_outcome(
    ctx: &mut CommandCtx<'_>,
    outcome: NetworkOutcome,
    success: String,
) -> Result<CommandOutcome> {
    match outcome {
        NetworkOutcome::Clean => ctx.info(success),
        NetworkOutcome::Refused(user) => ctx.effects.push(Effect::Message {
            level: MessageLevel::Warn,
            text: user.summary,
            hint: user.hint,
            detail: user.detail,
        }),
        NetworkOutcome::Conflicted(_) => ctx.effects.push(Effect::Message {
            level: MessageLevel::Warn,
            text: crate::errors::CONFLICT_SUMMARY.to_string(),
            hint: Some(crate::errors::CONFLICT_HINT.to_string()),
            detail: None,
        }),
    }
    Ok(CommandOutcome {
        refresh: true,
        ..Default::default()
    })
}

/// The trimmed text of a prompt answer, unless it is empty or not text.
fn prompt_text(answer: PromptValue) -> Option<String> {
    let PromptValue::Text(text) = answer else {
        return None;
    };
    let text = text.trim().to_owned();
    (!text.is_empty()).then_some(text)
}

/// Run a branch operation, reporting the Git result as a readable message.
fn branch_action(
    ctx: &mut CommandCtx<'_>,
    action: impl FnOnce(&GitRepo) -> Result<()>,
    success: String,
) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    let result = action(&repo);
    report_git_result(ctx, result, success)
}

/// Report a completed Git operation, or its failure, as a readable message.
fn report_git_result(
    ctx: &mut CommandCtx<'_>,
    result: Result<()>,
    success: String,
) -> Result<CommandOutcome> {
    match result {
        Ok(()) => ctx.info(success),
        Err(err) => ctx.effects.push(Effect::Message {
            level: MessageLevel::Warn,
            text: err.to_string(),
            hint: None,
            detail: None,
        }),
    }
    Ok(CommandOutcome {
        refresh: true,
        ..Default::default()
    })
}

/// Report a stash mutation, reusing the Git failure mapping so a refusal keeps
/// its hint and a conflicted apply or pop uses the shared conflict advice. The
/// view always refreshes: entries renumber on push/pop/drop and a conflict
/// leaves markers in the worktree.
fn report_stash_result(
    ctx: &mut CommandCtx<'_>,
    repo: &GitRepo,
    result: Result<()>,
    success: String,
) -> Result<CommandOutcome> {
    match result {
        Ok(()) => ctx.info(success),
        Err(err) if err.git.is_some() && repo.has_unmerged_paths().unwrap_or(false) => {
            ctx.effects.push(Effect::Message {
                level: MessageLevel::Warn,
                text: crate::errors::CONFLICT_SUMMARY.to_string(),
                hint: Some(crate::errors::CONFLICT_HINT.to_string()),
                detail: None,
            });
        }
        Err(err) => match err.user_error() {
            Some(user) => ctx.effects.push(Effect::Message {
                level: MessageLevel::Warn,
                text: user.summary,
                hint: user.hint,
                detail: user.detail,
            }),
            None => ctx.effects.push(Effect::Message {
                level: MessageLevel::Warn,
                text: err.to_string(),
                hint: None,
                detail: None,
            }),
        },
    }
    Ok(CommandOutcome {
        refresh: true,
        ..Default::default()
    })
}

/// Fetch from the current branch's upstream remote.
fn fetch_from_upstream(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    let Some(branch) = repo.current_branch() else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            "Fetching from upstream needs a checked-out branch",
        ));
        return Ok(CommandOutcome::default());
    };
    let Some(remote) = repo.branch_remote(&branch)? else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            format!("No upstream remote is configured for {branch}"),
        ));
        return Ok(CommandOutcome::default());
    };
    fetch_named_remote(ctx, &repo, &remote)
}

/// Fetch from the current branch's effective push remote.
fn fetch_from_pushremote(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    let Some(branch) = repo.current_branch() else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            "Fetching from the push remote needs a checked-out branch",
        ));
        return Ok(CommandOutcome::default());
    };
    let Some(remote) = repo.effective_push_remote(&branch)? else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            format!("No push remote is configured for {branch}"),
        ));
        return Ok(CommandOutcome::default());
    };
    fetch_named_remote(ctx, &repo, &remote)
}

/// Fetch one named remote through the network seam.
fn fetch_named_remote(
    ctx: &mut CommandCtx<'_>,
    repo: &GitRepo,
    remote: &str,
) -> Result<CommandOutcome> {
    let Some(switches) = fetch_switches(ctx)? else {
        return Ok(CommandOutcome::default());
    };
    let outcome = repo.network_operation(remote, || repo.fetch(remote, &switches))?;
    report_network_outcome(ctx, outcome, format!("Fetched from {remote}"))
}

/// Fetch every configured remote, reporting the first refusal after all
/// remotes have been attempted.
fn fetch_all(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(switches) = fetch_switches(ctx)? else {
        return Ok(CommandOutcome::default());
    };
    fetch_all_remotes(ctx, &switches)
}

/// Fetch every configured remote with `switches`, reporting the first refusal
/// after all remotes have been attempted.
fn fetch_all_remotes(ctx: &mut CommandCtx<'_>, switches: &[&str]) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    let remotes = repo.remote_names()?;
    if remotes.is_empty() {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            "No remotes are configured",
        ));
        return Ok(CommandOutcome::default());
    }
    let mut refused = None;
    for remote in &remotes {
        match repo.network_operation(remote, || repo.fetch(remote, switches))? {
            NetworkOutcome::Clean => {}
            NetworkOutcome::Refused(user) => {
                refused.get_or_insert(user);
            }
            NetworkOutcome::Conflicted(state) => {
                return report_network_outcome(
                    ctx,
                    NetworkOutcome::Conflicted(state),
                    String::new(),
                );
            }
        }
    }
    match refused {
        Some(user) => report_network_outcome(ctx, NetworkOutcome::Refused(user), String::new()),
        None => report_network_outcome(ctx, NetworkOutcome::Clean, "Fetched all remotes".into()),
    }
}

/// Fetch every configured remote without pruning, from the pull menu.
fn pull_fetch_remotes(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    fetch_all_remotes(ctx, &[])
}

/// Fetch every configured remote and prune stale tracking refs, from the pull
/// menu.
fn pull_fetch_remotes_prune(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    fetch_all_remotes(ctx, &["--prune"])
}

/// Read the fetch menu's switches as Git arguments, warning instead of silently
/// dropping one this action cannot honour.
fn fetch_switches(ctx: &mut CommandCtx<'_>) -> Result<Option<Vec<&'static str>>> {
    let args: crate::menu::Args = match ctx.args.filter(|value| !value.is_null()) {
        Some(value) => serde_json::from_value(value.clone()).map_err(|error| {
            crate::Error::new(format!(
                "Expected fetch switches and option values: {error}"
            ))
        })?,
        None => crate::menu::Args::default(),
    };
    let mut switches = Vec::new();
    for key in args.switches {
        let switch = match key.as_str() {
            "-p" => "--prune",
            "-t" => "--tags",
            "-u" => "--unshallow",
            "-F" => "--force",
            other => {
                ctx.effects.push(Effect::message(
                    MessageLevel::Warn,
                    format!("fetch does not support the selected argument: {other}"),
                ));
                return Ok(None);
            }
        };
        switches.push(switch);
    }
    if !args.options.is_empty() {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            format!(
                "fetch does not support option values: {}",
                args.options.keys().cloned().collect::<Vec<_>>().join(", ")
            ),
        ));
        return Ok(None);
    }
    Ok(Some(switches))
}

/// Report a network outcome as a readable message: success refreshes quietly, a
/// refusal keeps the seam's summary and hint, and a conflicted result points at
/// the existing rebase continue/abort commands.
fn report_network_outcome(
    ctx: &mut CommandCtx<'_>,
    outcome: NetworkOutcome,
    success: String,
) -> Result<CommandOutcome> {
    match outcome {
        NetworkOutcome::Clean => ctx.info(success),
        NetworkOutcome::Refused(user) => ctx.effects.push(Effect::Message {
            level: MessageLevel::Warn,
            text: user.summary,
            hint: user.hint,
            detail: user.detail,
        }),
        NetworkOutcome::Conflicted(_) => ctx.effects.push(Effect::Message {
            level: MessageLevel::Warn,
            text: "Git stopped with conflicts.".to_string(),
            hint: Some(
                "Resolve them, then continue with rebase.continue or stop with rebase.abort."
                    .to_string(),
            ),
            detail: None,
        }),
    }
    Ok(CommandOutcome {
        refresh: true,
        ..Default::default()
    })
}

/// Parse the transient arguments of the menu that invoked `command`.
fn menu_args(ctx: &CommandCtx<'_>, command: &str) -> Result<crate::menu::Args> {
    match ctx.args.filter(|value| !value.is_null()) {
        Some(value) => serde_json::from_value(value.clone()).map_err(|error| {
            crate::Error::new(format!(
                "Expected {command} switches and option values: {error}"
            ))
        }),
        None => Ok(crate::menu::Args::default()),
    }
}

/// Read the push menu's switches as Git arguments, warning instead of silently
/// dropping one this action cannot honour.
fn push_switches(ctx: &mut CommandCtx<'_>) -> Result<Option<Vec<String>>> {
    let args = menu_args(ctx, "push")?;
    let mut switches = Vec::new();
    for key in args.switches {
        let switch = match key.as_str() {
            "-f" => "--force-with-lease",
            "-F" => "--force",
            "-h" => "--no-verify",
            "-n" => "--dry-run",
            "-u" => "--set-upstream",
            "-T" => "--tags",
            "-t" => "--follow-tags",
            other => {
                ctx.effects.push(Effect::message(
                    MessageLevel::Warn,
                    format!("push does not support the selected argument: {other}"),
                ));
                return Ok(None);
            }
        };
        switches.push(switch.to_owned());
    }
    for (key, value) in args.options {
        match key.as_str() {
            "=o" if !value.is_empty()
                && !value.starts_with('-')
                && !value.contains(['\n', '\r', '\0']) =>
            {
                switches.push(format!("--push-option={value}"));
            }
            "=o" => {
                ctx.effects.push(Effect::message(
                    MessageLevel::Warn,
                    "Enter a push option value without a leading dash or line breaks",
                ));
                return Ok(None);
            }
            other => {
                ctx.effects.push(Effect::message(
                    MessageLevel::Warn,
                    format!("push does not support option values: {other}"),
                ));
                return Ok(None);
            }
        }
    }
    Ok(Some(switches))
}

/// Read the pull menu's switches as Git arguments, warning instead of silently
/// dropping one this action cannot honour.
fn pull_switches(ctx: &mut CommandCtx<'_>) -> Result<Option<Vec<String>>> {
    let args = menu_args(ctx, "pull")?;
    let mut switches = Vec::new();
    for key in args.switches {
        let switch = match key.as_str() {
            "-f" => "--ff-only",
            "-A" => "--autostash",
            "-F" => "--force",
            other => {
                ctx.effects.push(Effect::message(
                    MessageLevel::Warn,
                    format!("pull does not support the selected argument: {other}"),
                ));
                return Ok(None);
            }
        };
        switches.push(switch.to_owned());
    }
    for (key, value) in args.options {
        match key.as_str() {
            "=r" if matches!(value.as_str(), "true" | "false" | "merges" | "interactive") => {
                switches.push(format!("--rebase={value}"));
            }
            "=r" => {
                ctx.effects.push(Effect::message(
                    MessageLevel::Warn,
                    "Choose true, false, merges or interactive for --rebase",
                ));
                return Ok(None);
            }
            other => {
                ctx.effects.push(Effect::message(
                    MessageLevel::Warn,
                    format!("pull does not support option values: {other}"),
                ));
                return Ok(None);
            }
        }
    }
    Ok(Some(switches))
}

/// Read the rebase menu's switches as `git rebase` arguments, warning instead
/// of silently dropping one the prepared interactive path cannot honour.
fn rebase_switches(ctx: &mut CommandCtx<'_>) -> Result<Option<Vec<String>>> {
    let args = menu_args(ctx, "rebase")?;
    let mut switches = Vec::new();
    for key in args.switches {
        // Preserve-merges was removed upstream, and autosquash and interactive
        // contradict the prepared plan.
        if let Some(long) = match key.as_str() {
            "-p" => Some("--preserve-merges"),
            "-A" => Some("--autosquash"),
            "-i" => Some("--interactive"),
            _ => None,
        } {
            ctx.effects.push(Effect::message(
                MessageLevel::Warn,
                format!("rebase does not support the selected argument: {key} ({long})"),
            ));
            return Ok(None);
        }
        let switch = match key.as_str() {
            "-k" => "--keep-empty",
            "-r" => "--rebase-merges",
            "-u" => "--update-refs",
            "-f" => "--force-rebase",
            "-d" => "--committer-date-is-author-date",
            "-t" => "--ignore-date",
            "-S" => "--autostash",
            "-h" => "--no-verify",
            "-s" => "--signoff",
            "-g" => "--gpg-sign",
            other => {
                ctx.effects.push(Effect::message(
                    MessageLevel::Warn,
                    format!("rebase does not support the selected argument: {other}"),
                ));
                return Ok(None);
            }
        };
        switches.push(switch.to_owned());
    }
    for (key, value) in args.options {
        let flag = match key.as_str() {
            "=s" => "--strategy",
            "=X" => "--strategy-option",
            "=a" => "--diff-algorithm",
            "=x" => {
                ctx.effects.push(Effect::message(
                    MessageLevel::Warn,
                    "rebase does not support the selected argument: =x (--exec)",
                ));
                return Ok(None);
            }
            other => {
                ctx.effects.push(Effect::message(
                    MessageLevel::Warn,
                    format!("rebase does not support option values: {other}"),
                ));
                return Ok(None);
            }
        };
        if value.is_empty() || value.starts_with('-') || value.contains(['\n', '\r', '\0']) {
            ctx.effects.push(Effect::message(
                MessageLevel::Warn,
                format!("Enter a {flag} value without a leading dash or line breaks"),
            ));
            return Ok(None);
        }
        switches.push(format!("{flag}={value}"));
    }
    Ok(Some(switches))
}

/// The current branch, its configured upstream remote and the upstream branch
/// name, or a warning when the action has no destination. The action never
/// invents a branch or remote.
fn upstream_destination(
    ctx: &mut CommandCtx<'_>,
    repo: &GitRepo,
    action: &str,
) -> Result<Option<(String, String, String)>> {
    let Some(branch) = repo.current_branch() else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            format!("{action} needs a checked-out branch"),
        ));
        return Ok(None);
    };
    let Some(upstream) = repo.branch_upstream(&branch)? else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            format!("No upstream branch is configured for {branch}"),
        ));
        return Ok(None);
    };
    let Some(remote) = repo.branch_remote(&branch)? else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            format!("No upstream remote is configured for {branch}"),
        ));
        return Ok(None);
    };
    let target = upstream
        .strip_prefix(&format!("{remote}/"))
        .unwrap_or(&upstream)
        .to_owned();
    Ok(Some((branch, remote, target)))
}

/// The branch a push-remote action targets: the configured upstream branch
/// when `push.default = upstream`, otherwise the current branch's own name.
fn push_remote_target(repo: &GitRepo, branch: &str) -> Result<String> {
    if !matches!(repo.push_default()?, Some(PushDefault::Upstream)) {
        return Ok(branch.to_owned());
    }
    Ok(repo
        .branch_upstream(branch)?
        .and_then(|upstream| upstream.rsplit_once('/').map(|(_, name)| name.to_owned()))
        .unwrap_or_else(|| branch.to_owned()))
}

/// Push `branch` to `remote` as `target` through the network seam.
fn push_current(
    ctx: &mut CommandCtx<'_>,
    repo: &GitRepo,
    branch: &str,
    remote: &str,
    target: &str,
    switches: &[String],
) -> Result<CommandOutcome> {
    let refspec = format!("{branch}:{target}");
    let switches: Vec<&str> = switches.iter().map(String::as_str).collect();
    let outcome =
        repo.network_operation(remote, || repo.push(remote, &[refspec.as_str()], &switches))?;
    report_network_outcome(
        ctx,
        outcome,
        format!("Pushed {branch} to {remote}/{target}"),
    )
}

/// Pull `target` from `remote` into `branch` through the network seam.
fn pull_current(
    ctx: &mut CommandCtx<'_>,
    repo: &GitRepo,
    branch: &str,
    remote: &str,
    target: &str,
    switches: &[String],
) -> Result<CommandOutcome> {
    let switches: Vec<&str> = switches.iter().map(String::as_str).collect();
    let outcome = repo.network_operation(remote, || repo.pull(remote, target, &switches))?;
    report_network_outcome(
        ctx,
        outcome,
        format!("Pulled {remote}/{target} into {branch}"),
    )
}

/// Push the current branch to its configured upstream branch.
fn push_to_upstream(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(switches) = push_switches(ctx)? else {
        return Ok(CommandOutcome::default());
    };
    Ok(CommandOutcome {
        prompt: Some((
            push_confirm_prompt("Push current branch to its upstream?"),
            PromptAction::PushUpstream { switches },
        )),
        ..Default::default()
    })
}

/// Resolve the upstream destination and push after its confirmation.
fn push_to_upstream_confirmed(
    ctx: &mut CommandCtx<'_>,
    switches: &[String],
) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    let Some((branch, remote, target)) = upstream_destination(ctx, &repo, "Pushing")? else {
        return Ok(CommandOutcome::default());
    };
    push_current(ctx, &repo, &branch, &remote, &target, switches)
}

/// Push the current branch to its effective push remote.
fn push_to_pushremote(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(switches) = push_switches(ctx)? else {
        return Ok(CommandOutcome::default());
    };
    Ok(CommandOutcome {
        prompt: Some((
            push_confirm_prompt("Push current branch to its push remote?"),
            PromptAction::PushPushremote { switches },
        )),
        ..Default::default()
    })
}

/// Resolve the push-remote destination and push after its confirmation.
fn push_to_pushremote_confirmed(
    ctx: &mut CommandCtx<'_>,
    switches: &[String],
) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    let Some(branch) = repo.current_branch() else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            "Pushing needs a checked-out branch",
        ));
        return Ok(CommandOutcome::default());
    };
    let Some(remote) = repo.effective_push_remote(&branch)? else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            format!("No push remote is configured for {branch}"),
        ));
        return Ok(CommandOutcome::default());
    };
    let target = push_remote_target(&repo, &branch)?;
    push_current(ctx, &repo, &branch, &remote, &target, switches)
}

/// Prompt for a remote to push the current branch to.
fn push_other(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(switches) = push_switches(ctx)? else {
        return Ok(CommandOutcome::default());
    };
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Push to remote", "", "Remote name"),
            PromptAction::PushOther { switches },
        )),
        ..Default::default()
    })
}

/// Push the current branch to the remote answered at the prompt.
fn push_to_answered_remote(
    ctx: &mut CommandCtx<'_>,
    answer: PromptValue,
    switches: &[String],
) -> Result<CommandOutcome> {
    let Some(remote) = answered_remote(ctx, answer) else {
        return Ok(CommandOutcome::default());
    };
    let repo = GitRepo::open(ctx.repo_path)?;
    let Some(branch) = repo.current_branch() else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            "Pushing needs a checked-out branch",
        ));
        return Ok(CommandOutcome::default());
    };
    push_current(ctx, &repo, &branch, &remote, &branch, switches)
}

/// Pull the current branch from its configured upstream branch.
fn pull_from_upstream(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    let Some((branch, remote, target)) = upstream_destination(ctx, &repo, "Pulling")? else {
        return Ok(CommandOutcome::default());
    };
    let Some(switches) = pull_switches(ctx)? else {
        return Ok(CommandOutcome::default());
    };
    pull_current(ctx, &repo, &branch, &remote, &target, &switches)
}

/// Pull the current branch from its effective push remote.
fn pull_from_pushremote(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    let Some(branch) = repo.current_branch() else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            "Pulling needs a checked-out branch",
        ));
        return Ok(CommandOutcome::default());
    };
    let Some(remote) = repo.effective_push_remote(&branch)? else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            format!("No push remote is configured for {branch}"),
        ));
        return Ok(CommandOutcome::default());
    };
    let target = push_remote_target(&repo, &branch)?;
    let Some(switches) = pull_switches(ctx)? else {
        return Ok(CommandOutcome::default());
    };
    pull_current(ctx, &repo, &branch, &remote, &target, &switches)
}

/// Prompt for a remote to pull the current branch from.
fn pull_other(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(switches) = pull_switches(ctx)? else {
        return Ok(CommandOutcome::default());
    };
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Pull from remote", "", "Remote name"),
            PromptAction::PullOther { switches },
        )),
        ..Default::default()
    })
}

/// Pull the current branch from the remote answered at the prompt.
fn pull_from_answered_remote(
    ctx: &mut CommandCtx<'_>,
    answer: PromptValue,
    switches: &[String],
) -> Result<CommandOutcome> {
    let Some(remote) = answered_remote(ctx, answer) else {
        return Ok(CommandOutcome::default());
    };
    let repo = GitRepo::open(ctx.repo_path)?;
    let Some(branch) = repo.current_branch() else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            "Pulling needs a checked-out branch",
        ));
        return Ok(CommandOutcome::default());
    };
    pull_current(ctx, &repo, &branch, &remote, &branch, switches)
}

/// The remote answered at a push/pull prompt, or a warning for an empty answer.
fn answered_remote(ctx: &mut CommandCtx<'_>, answer: PromptValue) -> Option<String> {
    let PromptValue::Text(remote) = answer else {
        return None;
    };
    let remote = remote.trim().to_owned();
    if remote.is_empty() {
        ctx.effects
            .push(Effect::message(MessageLevel::Warn, "Enter a remote name"));
        return None;
    }
    Some(remote)
}

/// Which `git reset` mode an answered revision applies with.
enum ResetMode {
    /// Reset HEAD and the index.
    Mixed,
    /// Move HEAD only.
    Soft,
    /// Reset HEAD, index and worktree.
    Hard,
    /// Reset HEAD and the index, keeping non-conflicting local changes.
    Keep,
}

/// Reset to the revision answered at the prompt in `mode`, warning instead of
/// acting when the answer is empty.
///
/// Hard mode asks for a second confirmation while the worktree is dirty, so a
/// reset that discards uncommitted work is never silent.
fn reset_answered(
    ctx: &mut CommandCtx<'_>,
    answer: PromptValue,
    mode: ResetMode,
) -> Result<CommandOutcome> {
    let Some(revision) = reset_revision(answer) else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            "Enter a revision to reset to",
        ));
        return Ok(CommandOutcome::default());
    };
    if matches!(mode, ResetMode::Hard) {
        let repo = GitRepo::open(ctx.repo_path)?;
        match repo.is_dirty() {
            Ok(true) => {
                let commit = match repo.resolve_commit(&revision) {
                    Ok(commit) => commit,
                    Err(err) => {
                        ctx.effects
                            .push(Effect::message(MessageLevel::Warn, err.to_string()));
                        return Ok(CommandOutcome::default());
                    }
                };
                let fingerprint = RepositoryFingerprint::capture(&repo)?;
                return Ok(CommandOutcome {
                    prompt: Some((
                        hard_reset_confirm_prompt(&revision),
                        PromptAction::ResetHardConfirm {
                            label: revision,
                            commit,
                            fingerprint,
                        },
                    )),
                    ..Default::default()
                });
            }
            Ok(false) => {}
            Err(err) => {
                ctx.effects
                    .push(Effect::message(MessageLevel::Warn, err.to_string()));
                return Ok(CommandOutcome::default());
            }
        }
    }
    let (success, action): (String, fn(&GitRepo, &str) -> Result<()>) = match mode {
        ResetMode::Mixed => (format!("Reset to {revision} (mixed)"), GitRepo::reset_mixed),
        ResetMode::Soft => (format!("Reset to {revision} (soft)"), GitRepo::reset_soft),
        ResetMode::Hard => (format!("Reset to {revision} (hard)"), GitRepo::reset_hard),
        ResetMode::Keep => (format!("Reset to {revision} (keep)"), GitRepo::reset_keep),
    };
    branch_action(ctx, |repo| action(repo, &revision), success)
}

/// The trimmed revision text of a prompt answer, unless it is empty or not text.
fn reset_revision(answer: PromptValue) -> Option<String> {
    let PromptValue::Text(revision) = answer else {
        return None;
    };
    let revision = revision.trim().to_owned();
    (!revision.is_empty()).then_some(revision)
}

/// Build the single-line prompt asking for the revision to reset to.
fn reset_revision_prompt() -> ViewPromptParams {
    branch_name_prompt("Reset to", "", "Revision")
}

/// Build the confirmation prompt shown before a hard reset discards changes.
fn hard_reset_confirm_prompt(revision: &str) -> ViewPromptParams {
    branch_name_prompt(
        &format!(
            "Working tree has changes; hard reset to {revision} discards them. Type yes to proceed"
        ),
        "",
        "yes",
    )
}

/// Build the confirmation prompt shown before a push starts.
fn push_confirm_prompt(title: &str) -> ViewPromptParams {
    let mut prompt = branch_name_prompt(title, "", "Confirm push");
    prompt.kind = PromptKind::Confirm;
    prompt.yes_label = Some("Push".to_string());
    prompt.no_label = Some("Cancel".to_string());
    prompt.destructive = Some(true);
    prompt
}

/// Build a single-line text prompt for a branch name.
fn branch_name_prompt(title: &str, default: &str, placeholder: &str) -> ViewPromptParams {
    ViewPromptParams {
        prompt_id: String::new(),
        kind: PromptKind::Text,
        title: title.to_string(),
        detail: None,
        yes_label: None,
        no_label: None,
        destructive: None,
        default: (!default.is_empty()).then(|| Value::String(default.to_string())),
        placeholder: Some(placeholder.to_string()),
        secret: None,
        items: None,
        allow_custom: None,
        preselected: None,
        min: None,
        max: None,
    }
}

/// Build a single-line text prompt for a branch description.
fn branch_description_prompt(name: &str) -> ViewPromptParams {
    ViewPromptParams {
        prompt_id: String::new(),
        kind: PromptKind::Text,
        title: format!("Description for branch {name}"),
        detail: None,
        yes_label: None,
        no_label: None,
        destructive: None,
        default: None,
        placeholder: Some("Branch description".to_string()),
        secret: None,
        items: None,
        allow_custom: None,
        preselected: None,
        min: None,
        max: None,
    }
}

/// Prompt for a branch, tag or revision to check out.
fn branch_checkout(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    let branches = repo.local_branch_names()?;
    let tags = repo.tag_names()?;
    let mut prompt = branch_name_prompt("Check out branch or revision", "", "Branch or revision");
    if branches.is_empty() && tags.is_empty() {
        return Ok(CommandOutcome {
            prompt: Some((prompt, PromptAction::BranchCheckout)),
            ..Default::default()
        });
    }
    // Tag ids are qualified refs so a tag sharing a branch's name stays
    // distinguishable: the bare name keeps checking out the branch.
    prompt.kind = PromptKind::Choice;
    prompt.items = Some(
        branches
            .into_iter()
            .map(|name| PromptItem {
                id: name.clone(),
                label: name,
                description: None,
                detail: None,
            })
            .chain(tags.into_iter().map(|name| PromptItem {
                id: format!("refs/tags/{name}"),
                label: name,
                description: Some("tag".into()),
                detail: None,
            }))
            .collect(),
    );
    prompt.allow_custom = Some(true);
    Ok(CommandOutcome {
        prompt: Some((prompt, PromptAction::BranchCheckout)),
        ..Default::default()
    })
}

/// Prompt with only existing local branches, never remote-tracking refs.
fn branch_checkout_local(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    let branches = repo.local_branch_names()?;
    if branches.is_empty() {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            "No local branches to check out",
        ));
        return Ok(CommandOutcome::default());
    }
    let mut prompt = branch_name_prompt("Check out local branch", "", "Local branch");
    prompt.kind = PromptKind::Choice;
    prompt.items = Some(
        branches
            .into_iter()
            .map(|name| PromptItem {
                id: name.clone(),
                label: name,
                description: None,
                detail: None,
            })
            .collect(),
    );
    prompt.allow_custom = Some(false);
    Ok(CommandOutcome {
        prompt: Some((prompt, PromptAction::BranchCheckoutLocal)),
        ..Default::default()
    })
}

/// Prompt for a remote-tracking ref to check out as a local tracking branch.
fn branch_checkout_remote(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt(
                "Check out remote ref",
                "",
                "Remote-tracking ref such as origin/main",
            ),
            PromptAction::BranchCheckoutRemote,
        )),
        ..Default::default()
    })
}

/// Prompt for the starting point of a new branch.
fn branch_create(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Starting point", "", "Branch or revision"),
            PromptAction::BranchCreateStart,
        )),
        ..Default::default()
    })
}

/// Prompt for the starting point of a branch that is created and checked out.
fn branch_create_and_checkout(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Starting point", "", "Branch or revision"),
            PromptAction::BranchCreateAndCheckoutStart,
        )),
        ..Default::default()
    })
}

/// Prompt for the name of a branch spun off from the current branch.
fn branch_spinoff(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Spin off", "", "New branch name"),
            PromptAction::BranchSpinoff,
        )),
        ..Default::default()
    })
}

/// Prompt for the name of a branch spun out of the current branch.
fn branch_spinout(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Spin out", "", "New branch name"),
            PromptAction::BranchSpinout,
        )),
        ..Default::default()
    })
}

/// Which spin variant an answered branch name applies with.
enum SpinMode {
    /// Check out the new branch before moving the source off its commits.
    Spinoff,
    /// Stay on the source branch and mixed-reset it to the merge base.
    Spinout,
}

/// Create a branch from the answered name and spin the current branch's
/// unpushed commits onto it, warning instead of acting on an empty answer.
fn spin_answered(
    ctx: &mut CommandCtx<'_>,
    answer: PromptValue,
    mode: SpinMode,
) -> Result<CommandOutcome> {
    let PromptValue::Text(name) = answer else {
        return Err(crate::Error::new("Expected a branch name"));
    };
    let name = name.trim().to_owned();
    if name.is_empty() {
        ctx.info("A branch name is required");
        return Ok(CommandOutcome::default());
    }
    let repo = match GitRepo::open(ctx.repo_path) {
        Ok(repo) => repo,
        Err(err) => {
            ctx.effects
                .push(Effect::message(MessageLevel::Warn, err.to_string()));
            return Ok(CommandOutcome::default());
        }
    };
    let Some(source) = repo.current_branch() else {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            "Spin requires a checked-out branch",
        ));
        return Ok(CommandOutcome::default());
    };
    let (checkout, note) = match mode {
        SpinMode::Spinoff => (true, None),
        SpinMode::Spinout => match repo.is_dirty() {
            Ok(false) => (false, None),
            Ok(true) => (
                true,
                Some(
                    "the working tree had changes, so HEAD moved to the new branch like a spin-off",
                ),
            ),
            Err(err) => {
                ctx.effects
                    .push(Effect::message(MessageLevel::Warn, err.to_string()));
                return Ok(CommandOutcome::default());
            }
        },
    };
    match spin_branch(&repo, &name, &source, checkout, note) {
        Ok(message) => ctx.info(message),
        Err(err) => ctx
            .effects
            .push(Effect::message(MessageLevel::Warn, err.to_string())),
    }
    Ok(CommandOutcome {
        refresh: true,
        ..Default::default()
    })
}

/// Create `new` at `source` tracking it, then move `source` off its unpushed
/// commits to the merge base with its upstream.
///
/// With nothing to spin off (no upstream, or no unpushed commits) the new
/// branch is still created and the source is left untouched. `note` is appended
/// to the message, describing a spin-out falling back to a spin-off.
fn spin_branch(
    repo: &GitRepo,
    new: &str,
    source: &str,
    checkout: bool,
    note: Option<&str>,
) -> Result<String> {
    let upstream = repo.upstream_ref(source);
    let merge_base = upstream
        .as_deref()
        .map(|upstream| (upstream, repo.merge_base(source, upstream)));
    repo.create_tracking_branch(new, source)?;
    let mut message = format!("Created branch {new} tracking {source}");
    if let Some(note) = note {
        message.push_str(&format!("; {note}"));
    }
    let merge_base = match merge_base {
        None => {
            message.push_str(&format!(
                "; {source} has no upstream, so it was left untouched"
            ));
            return Ok(message);
        }
        Some((upstream, None)) => {
            message.push_str(&format!(
                "; {source} has no merge base with {upstream}, so it was left untouched"
            ));
            return Ok(message);
        }
        Some((_, Some(merge_base))) => merge_base,
    };
    if merge_base == repo.resolve_commit(source)? {
        message.push_str(&format!(
            "; {source} has no unpushed commits, so it was left untouched"
        ));
        return Ok(message);
    }
    if checkout {
        repo.checkout_branch(new)?;
        repo.reset_branch(source, &merge_base)?;
    } else {
        repo.reset_mixed(&merge_base)?;
    }
    message.push_str(&format!("; moved {source} to {merge_base}"));
    Ok(message)
}

/// Prompt for the branch to reset, then for the revision to reset it to.
fn branch_reset(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Reset branch", "", "Branch to reset"),
            PromptAction::BranchReset,
        )),
        ..Default::default()
    })
}

/// Refuse menu arguments `command` cannot honour, naming the selected keys.
///
/// Returns `true` after queuing a warning when any switch or option value was
/// selected, so the caller can return without prompting or mutating.
fn refuse_unsupported_args(ctx: &mut CommandCtx<'_>, command: &str) -> Result<bool> {
    let args: crate::menu::Args = match ctx.args.filter(|value| !value.is_null()) {
        Some(value) => serde_json::from_value(value.clone()).map_err(|error| {
            crate::Error::new(format!(
                "Expected {command} switches and option values: {error}"
            ))
        })?,
        None => crate::menu::Args::default(),
    };
    let mut selected = args.switches;
    selected.extend(args.options.into_keys());
    if selected.is_empty() {
        return Ok(false);
    }
    ctx.effects.push(Effect::message(
        MessageLevel::Warn,
        format!(
            "{command} does not support the selected arguments: {}",
            selected.join(", ")
        ),
    ));
    Ok(true)
}

/// Prompt for the tag name, then its target revision.
///
/// `-a`/`--annotate` continues to a message prompt; `-f`/`--force` replaces an
/// existing tag. Signing switches are refused without prompting or mutating,
/// because this command never invokes GPG.
fn tag_create(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let args: crate::menu::Args = match ctx.args.filter(|value| !value.is_null()) {
        Some(value) => serde_json::from_value(value.clone()).map_err(|error| {
            crate::Error::new(format!(
                "Expected tag.create switches and option values: {error}"
            ))
        })?,
        None => crate::menu::Args::default(),
    };
    let mut annotate = false;
    let mut force = false;
    let mut refused = Vec::new();
    for key in args.switches {
        match key.as_str() {
            "-a" | "--annotate" => annotate = true,
            "-f" | "--force" => force = true,
            _ => refused.push(key),
        }
    }
    refused.extend(args.options.into_keys());
    if !refused.is_empty() {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            format!(
                "tag.create does not support the selected arguments: {}",
                refused.join(", ")
            ),
        ));
        return Ok(CommandOutcome::default());
    }
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Create tag", "", "New tag name"),
            PromptAction::TagCreate { annotate, force },
        )),
        ..Default::default()
    })
}

fn notes_action(ctx: &mut CommandCtx<'_>, operation: NotesOperation) -> Result<CommandOutcome> {
    if refuse_unsupported_args(ctx, "notes")? {
        return Ok(CommandOutcome::default());
    }
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Notes commit", "HEAD", "Commit or revision"),
            PromptAction::NotesTarget { operation },
        )),
        ..Default::default()
    })
}

fn ignore_action(
    ctx: &mut CommandCtx<'_>,
    scope: crate::git::IgnoreScope,
) -> Result<CommandOutcome> {
    let tree = ctx
        .view
        .command_source_tree()
        .unwrap_or_else(|| ctx.view.tree());
    let path = ctx
        .cursor
        .and_then(|cursor| tree.navigation_node(cursor.line))
        .filter(|node| node.kind == NodeKind::File)
        .and_then(|node| node.path.clone());
    let Some(path) = path else {
        ctx.info("Select a file in the status view before adding an ignore rule");
        return Ok(CommandOutcome::default());
    };
    let mut prompt = ViewPromptParams {
        prompt_id: String::new(), kind: PromptKind::Choice,
        title: format!("Ignore in {}", ignore_scope_label(scope)),
        detail: Some(format!("Selected file: {path}. Choose literal path to ignore only this file, or custom pattern to enter a Git pattern.")),
        yes_label: None, no_label: None, destructive: None, default: Some(Value::String("literal".into())),
        placeholder: None, secret: None,
        items: Some(vec![
            PromptItem { id: "literal".into(), label: "Literal selected path".into(), description: Some(path.clone()), detail: None },
            PromptItem { id: "pattern".into(), label: "Enter custom pattern…".into(), description: Some("Treat the next input as an ignore pattern".into()), detail: None },
        ]), allow_custom: Some(false), preselected: None, min: None, max: None,
    };
    prompt.prompt_id = "ignore-rule-kind".into();
    Ok(CommandOutcome {
        prompt: Some((prompt, PromptAction::IgnoreRuleKind { scope, path })),
        ..Default::default()
    })
}

fn ignore_scope_label(scope: crate::git::IgnoreScope) -> &'static str {
    match scope {
        crate::git::IgnoreScope::Root => "the repository root .gitignore",
        crate::git::IgnoreScope::Directory => "the selected file's parent .gitignore",
        crate::git::IgnoreScope::Repository => "repository info/exclude",
        crate::git::IgnoreScope::User => "the user-wide excludes file",
    }
}

fn ignore_user_confirmation(path: String, rule: String, pattern: bool) -> Result<CommandOutcome> {
    let mut prompt = branch_name_prompt("Write user-wide ignore rule?", "", "Confirm");
    prompt.kind = PromptKind::Confirm;
    prompt.yes_label = Some("Write user excludes".into());
    prompt.no_label = Some("Cancel".into());
    prompt.detail = Some(format!(
        "Add rule {rule} to the user-wide excludes file (selected path: {path})."
    ));
    Ok(CommandOutcome {
        prompt: Some((
            prompt,
            PromptAction::IgnoreUserConfirm {
                path,
                rule,
                pattern,
            },
        )),
        ..Default::default()
    })
}

fn apply_ignore_rule(
    ctx: &mut CommandCtx<'_>,
    scope: crate::git::IgnoreScope,
    rule: &str,
    pattern: bool,
) -> Result<CommandOutcome> {
    let result = GitRepo::open(ctx.repo_path).and_then(|repo| {
        if pattern {
            repo.add_ignore_rule(scope, crate::git::IgnoreRule::Pattern(rule))
        } else {
            repo.add_ignore_rule(
                scope,
                crate::git::IgnoreRule::LiteralPath(std::path::Path::new(rule)),
            )
        }
    });
    match result {
        Ok(()) => ctx.info(format!(
            "Added ignore rule to {}",
            ignore_scope_label(scope)
        )),
        Err(error) => report_git_error(ctx, &error),
    }
    Ok(CommandOutcome {
        refresh: true,
        ..Default::default()
    })
}

fn ignore_topdir(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    ignore_action(ctx, crate::git::IgnoreScope::Root)
}
fn ignore_subdir(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    ignore_action(ctx, crate::git::IgnoreScope::Directory)
}
fn ignore_gitdir(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    ignore_action(ctx, crate::git::IgnoreScope::Repository)
}
fn ignore_system(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    ignore_action(ctx, crate::git::IgnoreScope::User)
}

/// Open the single explicit-path prompt for a skip-worktree index-flag action.
///
/// The structured source file supplies the default when a file row is selected;
/// an empty default lets the user clear a bit on a file hidden from status.
fn index_flag_action(
    ctx: &mut CommandCtx<'_>,
    assume_unchanged: bool,
    enabled: bool,
) -> Result<CommandOutcome> {
    let tree = ctx
        .view
        .command_source_tree()
        .unwrap_or_else(|| ctx.view.tree());
    let path = ctx
        .cursor
        .and_then(|cursor| tree.navigation_node(cursor.line))
        .filter(|node| node.kind == NodeKind::File)
        .and_then(|node| node.path.clone());
    let mut prompt = branch_name_prompt(
        if assume_unchanged && enabled {
            "Assume unchanged"
        } else if assume_unchanged {
            "Do not assume unchanged"
        } else if enabled {
            "Skip worktree"
        } else {
            "Do not skip worktree"
        },
        path.as_deref().unwrap_or(""),
        "Exact repository-relative tracked path",
    );
    prompt.prompt_id = "index-flag-path".into();
    prompt.detail = Some(
        if assume_unchanged {
            "Enter the exact repository-relative path of one tracked file. Whitespace and wildcards are literal, not a list or pattern. Assume-unchanged is a performance promise, not an ignore rule or untrack operation."
        } else {
            "Enter the exact repository-relative path of one tracked file. Whitespace and wildcards are literal, not a list or pattern. Skip-worktree is not an ignore rule: the file stays tracked and indexed."
        }
            .to_string(),
    );
    Ok(CommandOutcome {
        prompt: Some((
            prompt,
            PromptAction::IndexFlagPath {
                assume_unchanged,
                enabled,
            },
        )),
        ..Default::default()
    })
}

/// Set the skip-worktree bit on one explicitly entered tracked path.
fn ignore_skip_worktree(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    index_flag_action(ctx, false, true)
}

/// Clear the skip-worktree bit on one explicitly entered tracked path.
fn ignore_no_skip_worktree(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    index_flag_action(ctx, false, false)
}

fn ignore_assume_unchanged(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    index_flag_action(ctx, true, true)
}
fn ignore_no_assume_unchanged(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    index_flag_action(ctx, true, false)
}

fn notes_read(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    notes_action(ctx, NotesOperation::Read)
}

fn notes_add(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    notes_action(ctx, NotesOperation::Add)
}

fn notes_edit(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    notes_action(ctx, NotesOperation::Edit)
}

fn notes_remove(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    notes_action(ctx, NotesOperation::Remove)
}

/// Prompt for the name of a new remote, then for its URL.
fn remote_add(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    if refuse_unsupported_args(ctx, "remote.add")? {
        return Ok(CommandOutcome::default());
    }
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Add remote", "", "Remote name"),
            PromptAction::RemoteAdd,
        )),
        ..Default::default()
    })
}

/// Prompt for the remote to remove, then require destructive confirmation.
fn remote_remove(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    if refuse_unsupported_args(ctx, "remote.remove")? {
        return Ok(CommandOutcome::default());
    }
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Remove remote", "", "Remote to remove"),
            PromptAction::RemoteRemove,
        )),
        ..Default::default()
    })
}

/// Prompt for a remote name and both URLs before changing configuration.
fn remote_configure(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    if refuse_unsupported_args(ctx, "remote.configure")? {
        return Ok(CommandOutcome::default());
    }
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Configure remote", "", "Remote name"),
            PromptAction::RemoteConfigure,
        )),
        ..Default::default()
    })
}

/// Prompt for the remote to rename, then for its new name.
fn remote_rename(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    if refuse_unsupported_args(ctx, "remote.rename")? {
        return Ok(CommandOutcome::default());
    }
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Rename remote", "", "Remote to rename"),
            PromptAction::RemoteRename,
        )),
        ..Default::default()
    })
}

/// Prompt for the remote whose stale tracking branches should be pruned.
fn remote_prune(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    if refuse_unsupported_args(ctx, "remote.prune")? {
        return Ok(CommandOutcome::default());
    }
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Prune remote", "", "Remote to prune"),
            PromptAction::RemotePrune,
        )),
        ..Default::default()
    })
}

/// Prompt for the revision to reset to, mixed mode.
fn reset_mixed(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    Ok(CommandOutcome {
        prompt: Some((reset_revision_prompt(), PromptAction::ResetMixed)),
        ..Default::default()
    })
}

/// Prompt for the revision HEAD should move to, soft mode.
fn reset_soft(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    Ok(CommandOutcome {
        prompt: Some((reset_revision_prompt(), PromptAction::ResetSoft)),
        ..Default::default()
    })
}

/// Prompt for the revision reset hard should discard changes back to.
fn reset_hard(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    Ok(CommandOutcome {
        prompt: Some((reset_revision_prompt(), PromptAction::ResetHard)),
        ..Default::default()
    })
}

/// Prompt for the revision reset keep should apply.
fn reset_keep(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    Ok(CommandOutcome {
        prompt: Some((reset_revision_prompt(), PromptAction::ResetKeep)),
        ..Default::default()
    })
}

/// Prompt for the tag to delete.
fn tag_delete(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    if refuse_unsupported_args(ctx, "tag.delete")? {
        return Ok(CommandOutcome::default());
    }
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Delete tag", "", "Tag to delete"),
            PromptAction::TagDelete,
        )),
        ..Default::default()
    })
}

/// Prompt for the branch to rename, then for its new name.
fn branch_rename(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let current = GitRepo::open(ctx.repo_path)?
        .current_branch()
        .unwrap_or_default();
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Rename branch", &current, "Branch to rename"),
            PromptAction::BranchRename,
        )),
        ..Default::default()
    })
}

/// Prompt for the branch to delete.
fn branch_delete(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let current = GitRepo::open(ctx.repo_path)?
        .current_branch()
        .unwrap_or_default();
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Delete branch", &current, "Branch to delete"),
            PromptAction::BranchDelete,
        )),
        ..Default::default()
    })
}

/// Prompt for the branch whose description to set, then for its text.
/// The text prompt previews the stored description (or `unset`); answering
/// `unset` clears it. A read failure ends the flow with an error instead of
/// displaying the value as `unset`.
fn branch_configure_description(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let current = GitRepo::open(ctx.repo_path)?
        .current_branch()
        .unwrap_or_default();
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Set branch description", &current, "Branch to describe"),
            PromptAction::BranchDescription,
        )),
        ..Default::default()
    })
}

/// Start the value prompt for one branch setting, preshowing the current
/// branch as the default. The branch is still asked explicitly so detached
/// and unborn states write nothing on their own.
fn branch_configure_setting(ctx: &mut CommandCtx<'_>, setting: &str) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    let current = repo
        .current_branch()
        .filter(|branch| repo.is_local_branch(branch));
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt(
                "Configure branch",
                current.as_deref().unwrap_or(""),
                "Local branch",
            ),
            PromptAction::BranchConfigureBranch {
                setting: setting.to_string(),
            },
        )),
        ..Default::default()
    })
}

/// Prompt for the branch whose upstream to set, then for its value.
fn branch_configure_upstream(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    branch_configure_setting(ctx, "upstream")
}

/// Prompt for the branch whose rebase policy to set, then for its value.
///
/// With a current local branch this cycles the closed choice set instead:
/// repeated `R` activation steps through true, false, merges, interactive
/// and back to unset (inherit), persisting each step to local Git config.
/// With no current local branch (detached or unborn) it asks for a branch
/// explicitly and writes nothing on its own.
///
/// Cycling audit (UI-CONFIG-CYCLE Part 1): only this row cycles.
/// `pull.rebase` shares the same closed value set and `push.default` is a
/// five-value closed set (`nothing|current|upstream|simple|matching`), so
/// both qualify for cycling in Part 2; `upstream` (an arbitrary ref),
/// `pushRemote` (a remote name or URL) and `description` (free prose) are
/// open-ended and keep text set/clear prompts.
fn branch_configure_rebase(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    if let Some(branch) = repo
        .current_branch()
        .filter(|branch| repo.is_local_branch(branch))
    {
        return cycle_branch_rebase(ctx, &repo, &branch);
    }
    branch_configure_setting(ctx, "rebase")
}

/// Advance one local branch's rebase policy one step through the closed
/// choice set and persist it. An unreadable stored value ends the flow with
/// a message and no write, mirroring the value prompt's guard.
fn cycle_branch_rebase(
    ctx: &mut CommandCtx<'_>,
    repo: &GitRepo,
    branch: &str,
) -> Result<CommandOutcome> {
    let current = match repo.branch_rebase_value(branch) {
        Ok(value) => value,
        Err(err) => {
            report_config_error(ctx, &err);
            return Ok(CommandOutcome {
                refresh: true,
                ..Default::default()
            });
        }
    };
    let next = RebaseValue::next_after(current);
    if let Err(err) = repo.set_branch_rebase_value(branch, next) {
        report_config_error(ctx, &err);
        return Ok(CommandOutcome {
            refresh: true,
            ..Default::default()
        });
    }
    ctx.info(match next {
        Some(value) => format!("Set rebase for {branch} to {value}"),
        None => format!("Cleared rebase for {branch} (now inherits pull.rebase)"),
    });
    Ok(CommandOutcome {
        refresh: true,
        ..Default::default()
    })
}

/// Prompt for the branch whose push remote to set, then for its value.
fn branch_configure_push_remote(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    branch_configure_setting(ctx, "pushremote")
}

/// Prompt for a supported configuration key and show current values.
fn branch_configure(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    let mut rows = Vec::new();
    match repo
        .current_branch()
        .filter(|branch| repo.is_local_branch(branch))
    {
        Some(branch) => rows.push(format!("{branch}: upstream={}, rebase={}, pushRemote={}", repo.branch_upstream(&branch)?.unwrap_or_else(|| "unset".into()), rebase_display(repo.branch_rebase_value(&branch)), repo.branch_push_remote(&branch)?.unwrap_or_else(|| "unset".into()))),
        None => rows.push("No current local branch (detached or unborn); choose a branch setting and name a local branch explicitly".into()),
    }
    rows.push(format!(
        "Repository: pull.rebase={}, push.default={}",
        rebase_display(repo.pull_rebase_value()),
        repo.push_default()?
            .map(|v| format!("{v:?}").to_ascii_lowercase())
            .unwrap_or_else(|| "unset".into())
    ));
    let mut prompt = branch_name_prompt(
        "Configure setting: upstream, rebase, pushRemote, pull.rebase, push.default",
        "",
        "Setting name",
    );
    prompt.detail = Some(rows.join("\n"));
    Ok(CommandOutcome {
        prompt: Some((prompt, PromptAction::BranchConfigureSetting)),
        ..Default::default()
    })
}

/// Show one validated rebase value, `unset` when absent, or `unreadable`
/// when Git stored something outside the documented set (or failed to
/// answer); invalid values are never rendered as `unset`.
fn rebase_display(explicit: Result<Option<RebaseValue>>) -> String {
    match explicit {
        Ok(Some(value)) => value.to_string(),
        Ok(None) => "unset".to_string(),
        Err(_) => "unreadable".to_string(),
    }
}

/// Report a failed Git read or write with its user-facing Git text.
fn report_git_error(ctx: &mut CommandCtx<'_>, err: &crate::Error) {
    match Effect::from_error(err) {
        Some(effect) => ctx.effects.push(effect),
        None => ctx.info(err.to_string()),
    }
}

/// Report a failed configuration read or write with its user-facing Git text.
fn report_config_error(ctx: &mut CommandCtx<'_>, err: &crate::Error) {
    report_git_error(ctx, err);
}

/// Parse a rebase configuration value over the full Git value set, or clear
/// it with `unset`.
fn parse_rebase_value(value: &str, clear: bool) -> Result<Option<RebaseValue>> {
    if clear {
        return Ok(None);
    }
    RebaseValue::parse(value).map_or_else(
        || {
            Err(crate::Error::new(
                "Expected true, false, merges, interactive, or unset",
            ))
        },
        |parsed| Ok(Some(parsed)),
    )
}

fn log_load_more(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    if let Err(err) = ctx.view.load_more() {
        if let Some(effect) = Effect::from_error(&err) {
            ctx.extend(vec![effect]);
        } else {
            return Err(err);
        }
    }
    Ok(CommandOutcome::default())
}

/// Open a menu by name; the session creates the view and pushes it.
fn open_menu(ctx: &mut CommandCtx<'_>, name: &str) -> Result<CommandOutcome> {
    let menu = crate::menus::by_name(name, ctx.keymaps)
        .ok_or_else(|| crate::Error::new(format!("The `{name}` menu is not implemented yet.")))?;
    Ok(CommandOutcome {
        open_menu: Some(menu),
        ..Default::default()
    })
}

/// Open the commit menu; the session creates the view and pushes it.
fn open_commit(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    open_menu(ctx, "commit")
}

/// Commit asks the server to launch `git commit` on a detached worker.
///
/// The pre-flight runs before progress: a clean tree requires allow-empty,
/// and an unstaged-only tree asks before staging unless all is selected.
/// Options are validated before mutation
/// and captured with the operation across the staging prompt.
fn commit_create(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    commit_operation(ctx, crate::git::CommitKind::Create)
}

fn commit_amend(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    commit_operation(ctx, crate::git::CommitKind::Amend)
}
fn commit_extend(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    commit_operation(ctx, crate::git::CommitKind::Extend)
}
fn commit_reword(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    commit_operation(ctx, crate::git::CommitKind::Reword)
}

fn commit_fixup(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    if repo.status_listing()?.head.is_none() {
        ctx.info("Cannot create a fixup commit in a repository with no commits");
        return Ok(CommandOutcome::default());
    }
    Ok(CommandOutcome {
        open_selection: Some(SelectionRequest {
            options: crate::session::log_options_from_args(None)?,
            settings: CommitSelection {
                purpose: "fixup commit".into(),
                prompt: "Select commit to fix up".into(),
                multi: false,
                allow_free_text: false,
            },
            operation: SelectionOperation::FixupCommit,
        }),
        ..Default::default()
    })
}

fn commit_squash(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    if repo.status_listing()?.head.is_none() {
        ctx.info("Cannot create a squash commit in a repository with no commits");
        return Ok(CommandOutcome::default());
    }
    Ok(CommandOutcome {
        open_selection: Some(SelectionRequest {
            options: crate::session::log_options_from_args(None)?,
            settings: CommitSelection {
                purpose: "squash commit".into(),
                prompt: "Select commit to squash".into(),
                multi: false,
                allow_free_text: false,
            },
            operation: SelectionOperation::SquashCommit,
        }),
        ..Default::default()
    })
}

fn commit_instant_fixup(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    commit_instant_autosquash(crate::instant_rebase::InstantAutosquashKind::Fixup)
}

/// Absorb staged changes into their commits with the external git-absorb.
fn commit_absorb(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    absorb_action(ctx, false)
}

/// Absorb staged changes and autosquash them via the external git-absorb.
fn commit_absorb_and_rebase(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    absorb_action(ctx, true)
}

/// Run one git-absorb absorption, reporting failures as a readable message.
fn absorb_action(ctx: &mut CommandCtx<'_>, and_rebase: bool) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    match repo.absorb(and_rebase) {
        Ok(()) => ctx.info(if and_rebase {
            "Absorbed staged changes and rebased"
        } else {
            "Absorbed staged changes"
        }),
        // Git failures keep their stderr through the shared error effect; the
        // missing-dependency error is a plain message, never a spawn error.
        Err(err) => ctx.effects.push(
            Effect::from_error(&err)
                .unwrap_or_else(|| Effect::message(MessageLevel::Warn, err.to_string())),
        ),
    }
    Ok(CommandOutcome {
        refresh: true,
        ..Default::default()
    })
}

fn commit_instant_squash(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    commit_instant_autosquash(crate::instant_rebase::InstantAutosquashKind::Squash)
}

/// Reword a selected past commit through the managed commit-message draft.
fn commit_reword_past(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    if repo.status_listing()?.head.is_none() {
        ctx.info("Cannot reword a past commit in a repository with no commits");
        return Ok(CommandOutcome::default());
    }
    commit_instant_autosquash(crate::instant_rebase::InstantAutosquashKind::Reword)
}

fn commit_instant_autosquash(
    kind: crate::instant_rebase::InstantAutosquashKind,
) -> Result<CommandOutcome> {
    let purpose = match kind {
        crate::instant_rebase::InstantAutosquashKind::Fixup => "instant fixup",
        crate::instant_rebase::InstantAutosquashKind::Squash => "instant squash",
        crate::instant_rebase::InstantAutosquashKind::Reword => "instant reword",
    };
    Ok(CommandOutcome {
        open_selection: Some(SelectionRequest {
            options: crate::session::log_options_from_args(None)?,
            settings: CommitSelection {
                purpose: purpose.into(),
                prompt: format!("Select commit for {purpose}"),
                // A reword's managed message draft needs exactly one target, but
                // the picker permits marks so the session can refuse multiples.
                multi: kind == crate::instant_rebase::InstantAutosquashKind::Reword,
                allow_free_text: false,
            },
            operation: SelectionOperation::InstantAutosquash(kind),
        }),
        ..Default::default()
    })
}

fn commit_operation(
    ctx: &mut CommandCtx<'_>,
    kind: crate::git::CommitKind,
) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    let options = match commit_options(ctx.args, &repo, kind) {
        Ok(options) => options,
        Err(error) => {
            ctx.info(format!("Invalid commit arguments: {error}"));
            return Ok(CommandOutcome::default());
        }
    };
    if kind != crate::git::CommitKind::Create
        && (options.reuse_message.is_some() || options.reedit_message.is_some())
    {
        ctx.info("Message reuse and reedit options conflict with HEAD edit actions");
        return Ok(CommandOutcome::default());
    }
    if kind == crate::git::CommitKind::Reword && options.all {
        ctx.info("Reword uses --only and cannot be combined with --all");
        return Ok(CommandOutcome::default());
    }
    if defer_commit_preflight() {
        // Only argument validation has run: the detached setup worker reads
        // status and resolves the clean-tree/stage-confirm branches, so the
        // key response never waits on a slow filesystem.
        let operation = match kind {
            crate::git::CommitKind::Amend => crate::git::CommitOperation::Amend(options),
            crate::git::CommitKind::Extend => crate::git::CommitOperation::Extend(options),
            crate::git::CommitKind::Reword => crate::git::CommitOperation::Reword(options),
            crate::git::CommitKind::Create => crate::git::CommitOperation::Create(options),
        };
        return Ok(CommandOutcome {
            commit: Some(crate::git::RepositoryOperation::Commit(operation)),
            ..Default::default()
        });
    }
    let status = repo.status_listing()?;
    if kind != crate::git::CommitKind::Create && status.head.is_none() {
        ctx.info("Cannot edit HEAD: this repository has no commit yet");
        return Ok(CommandOutcome::default());
    }
    if kind == crate::git::CommitKind::Extend
        && status.staged.is_empty()
        && !(options.all && !status.unstaged.is_empty())
        && !(options.allow_empty
            || options.reset_author
            || options.signoff
            || options.author.is_some()
            || options.date.is_some())
    {
        if status.unstaged.is_empty() {
            ctx.info("Nothing staged (or unstaged) to extend");
            return Ok(CommandOutcome::default());
        }
        return Ok(CommandOutcome {
            prompt: Some((
                head_commit_prompt(
                    "Nothing staged. Commit all tracked changes and extend HEAD?",
                    None,
                ),
                PromptAction::ExtendAll {
                    fingerprint: RepositoryFingerprint::capture(&repo)?,
                    options,
                },
            )),
            ..Default::default()
        });
    }
    let ready = options.allow_empty || (options.all && !status.unstaged.is_empty());
    let operation = match kind {
        crate::git::CommitKind::Amend => crate::git::CommitOperation::Amend(options),
        crate::git::CommitKind::Extend => crate::git::CommitOperation::Extend(options),
        crate::git::CommitKind::Reword => crate::git::CommitOperation::Reword(options),
        crate::git::CommitKind::Create => crate::git::CommitOperation::Create(options),
    };
    if kind != crate::git::CommitKind::Create {
        return prepare_head_commit(ctx, &repo, operation);
    }
    if status.staged.is_empty() && !ready {
        if status.unstaged.is_empty() && status.untracked.is_empty() {
            ctx.effects.push(Effect::Message {
                level: MessageLevel::Info,
                text: "Nothing to commit (working tree clean)".to_string(),
                hint: Some("Use `git commit --allow-empty` to record an empty commit.".to_string()),
                detail: None,
            });
            return Ok(CommandOutcome::default());
        }
        let prompt = stage_all_commit_prompt();
        return Ok(CommandOutcome {
            prompt: Some((
                prompt,
                PromptAction::Commit {
                    fingerprint: RepositoryFingerprint::capture(&repo)?,
                    untracked: !status.untracked.is_empty(),
                    operation,
                },
            )),
            ..Default::default()
        });
    }
    ctx.info("Committing…");
    Ok(CommandOutcome {
        commit: Some(crate::git::RepositoryOperation::Commit(operation)),
        ..Default::default()
    })
}

/// Confirm staging every unstaged change before creating a commit.
pub(crate) fn stage_all_commit_prompt() -> ViewPromptParams {
    ViewPromptParams {
        prompt_id: String::new(),
        kind: PromptKind::Confirm,
        title: "Nothing staged. Stage all changes and commit?".to_string(),
        detail: None,
        yes_label: None,
        no_label: None,
        destructive: None,
        default: None,
        placeholder: None,
        secret: None,
        items: None,
        allow_custom: None,
        preselected: None,
        min: None,
        max: None,
    }
}

pub(crate) fn head_commit_prompt(title: &str, detail: Option<&str>) -> ViewPromptParams {
    ViewPromptParams {
        prompt_id: String::new(),
        kind: PromptKind::Confirm,
        title: title.into(),
        detail: detail.map(str::to_string),
        yes_label: None,
        no_label: None,
        destructive: Some(true),
        default: None,
        placeholder: None,
        secret: None,
        items: None,
        allow_custom: None,
        preselected: None,
        min: None,
        max: None,
    }
}

fn prepare_head_commit(
    ctx: &mut CommandCtx<'_>,
    repo: &GitRepo,
    operation: crate::git::CommitOperation,
) -> Result<CommandOutcome> {
    if repo.head_is_published()? {
        let prompt = head_commit_prompt("Rewrite published HEAD?", Some(
            "HEAD is reachable from a remote-tracking branch. Rewriting it may require a force push.",
        ));
        return Ok(CommandOutcome {
            prompt: Some((
                prompt,
                PromptAction::PublishedCommit {
                    fingerprint: RepositoryFingerprint::capture(repo)?,
                    operation,
                },
            )),
            ..Default::default()
        });
    }
    ctx.info("Committing…");
    Ok(CommandOutcome {
        commit: Some(crate::git::RepositoryOperation::Commit(operation)),
        ..Default::default()
    })
}

/// Validate structured commit-menu input once, before staging or launching Git.
fn commit_options(
    args: Option<&Value>,
    repo: &GitRepo,
    kind: crate::git::CommitKind,
) -> Result<crate::git::CommitOptions> {
    let args: crate::menu::Args = match args.filter(|value| !value.is_null()) {
        Some(value) => serde_json::from_value(value.clone()).map_err(|error| {
            crate::Error::new(format!(
                "Expected commit switches and option values: {error}"
            ))
        })?,
        None => crate::menu::Args::default(),
    };
    let mut options = crate::git::CommitOptions::default();
    let mut seen = std::collections::HashSet::new();
    for key in args.switches {
        if !seen.insert(key.clone()) {
            return Err(crate::Error::new(format!("Duplicate commit switch {key}")));
        }
        match key.as_str() {
            "-a" => options.all = true,
            "-e" => options.allow_empty = true,
            "-v" => options.verbose = true,
            "-n" => options.no_verify = true,
            "-R" => options.reset_author = true,
            "-s" => options.signoff = true,
            _ => {
                return Err(crate::Error::new(format!(
                    "Unsupported commit switch {key}"
                )))
            }
        }
    }
    for (key, value) in args.options {
        if value.contains('\0') || (value.trim().is_empty() && key != "=S") {
            return Err(crate::Error::new(format!(
                "Missing or invalid value for {key}"
            )));
        }
        match key.as_str() {
            "=A" => {
                let valid = value.rsplit_once('<').is_some_and(|(name, email)| {
                    !name.trim().is_empty() && email.ends_with('>') && email.len() > 2
                });
                if !valid || value.contains(['\n', '\r']) {
                    return Err(crate::Error::new("Author must be Name <email>"));
                }
                options.author = Some(value);
            }
            "=D" => options.date = Some(value),
            "=S" => options.signing_key = Some(value),
            "=C" => options.reuse_message = Some(value),
            "=c" => options.reedit_message = Some(value),
            _ => {
                return Err(crate::Error::new(format!(
                    "Unsupported commit option {key}"
                )))
            }
        }
    }
    if options.reuse_message.is_some() && options.reedit_message.is_some() {
        return Err(crate::Error::new(
            "Reuse and reedit message options conflict",
        ));
    }
    if options.reset_author && options.author.is_some() {
        return Err(crate::Error::new(
            "Reset author cannot be combined with author",
        ));
    }
    if options.reset_author
        && kind == crate::git::CommitKind::Create
        && options.reuse_message.is_none()
        && options.reedit_message.is_none()
    {
        return Err(crate::Error::new(
            "Reset author requires reuse/reedit when creating a commit",
        ));
    }
    for revision in [&mut options.reuse_message, &mut options.reedit_message]
        .into_iter()
        .flatten()
    {
        *revision = repo.resolve_commit(revision)?;
    }
    if let Some(date) = &options.date {
        repo.validate_author_date(date)?;
    }
    Ok(options)
}

/// Open the dispatch menu, including from inside another menu.
fn open_dispatch(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    open_menu(ctx, "dispatch")
}

/// Open the process log view; the session creates and pushes it.
fn open_process_log(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    Ok(CommandOutcome {
        open_view: Some((ViewKind::ProcessLog, Placement::Main)),
        ..Default::default()
    })
}

/// Prompt for whitespace-separated git arguments to run in the repository root.
fn open_run(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    if refuse_unsupported_args(ctx, "open.run")? {
        return Ok(CommandOutcome::default());
    }
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Run a Git command", "", "git arguments"),
            PromptAction::RunCommand,
        )),
        ..Default::default()
    })
}

/// Open the `git cherry` view between refs.
///
/// The optional `upstream` and `head` arguments select the compared refs; Git
/// defaults to the current branch's upstream and `HEAD`. The read is validated
/// here so a failure (for example an unknown upstream) is a readable message
/// with no view pushed, instead of a request error.
fn open_cherries(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let args = ctx.args.and_then(Value::as_object);
    let arg = |name: &str| args.and_then(|args| args.get(name)).and_then(Value::as_str);
    if let Err(err) = GitRepo::open(ctx.repo_path)?.cherry(arg("upstream"), arg("head")) {
        let effect = Effect::from_error(&err)
            .unwrap_or_else(|| Effect::message(MessageLevel::Error, err.to_string()));
        ctx.effects.push(effect);
        return Ok(CommandOutcome::default());
    }
    Ok(CommandOutcome {
        open_view: Some((ViewKind::Other("cherries".to_string()), Placement::Main)),
        open_args: ctx.args.cloned(),
        ..Default::default()
    })
}

/// Open the current repository's server-rendered commit log.
fn open_current_log(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    // The menu arguments are interpreted by the log view using its typed
    // options contract.
    Ok(CommandOutcome {
        open_view: Some((ViewKind::Log, Placement::Main)),
        open_args: ctx.args.cloned(),
        ..Default::default()
    })
}

/// Open the server-rendered reflog view for the current branch.
///
/// Detached or unborn HEAD has no current branch, so it yields a readable
/// warning with no view rather than silently showing HEAD's own reflog.
fn open_reflog(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let repo = GitRepo::open(ctx.repo_path)?;
    let reference = match repo.head_identity() {
        Ok((_commit, Some(reference))) => reference,
        Ok((_commit, None)) => {
            ctx.effects.push(Effect::message(
                MessageLevel::Warn,
                "HEAD is detached; no current branch reflog to show",
            ));
            return Ok(CommandOutcome::default());
        }
        Err(_) => {
            ctx.effects.push(Effect::message(
                MessageLevel::Warn,
                "HEAD is unborn; no current branch reflog to show",
            ));
            return Ok(CommandOutcome::default());
        }
    };
    Ok(CommandOutcome {
        open_view: Some((ViewKind::Other("reflog".to_string()), Placement::Main)),
        open_args: Some(serde_json::json!({ "ref": reference })),
        ..Default::default()
    })
}

fn open_local_branch_log(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    open_log_with_refs(ctx, "local")
}

fn open_all_branch_log(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    open_log_with_refs(ctx, "branches")
}

fn open_all_reference_log(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    open_log_with_refs(ctx, "all")
}

fn open_log_with_refs(ctx: &mut CommandCtx<'_>, refs: &str) -> Result<CommandOutcome> {
    let mut args = crate::session::log_options_from_args(ctx.args)?;
    args.ref_selection = Some(refs.into());
    Ok(CommandOutcome {
        open_view: Some((ViewKind::Log, Placement::Main)),
        open_args: Some(serde_json::to_value(args)?),
        ..Default::default()
    })
}

/// Push a commit-selection log used to copy one or more commit IDs.
fn select_and_copy(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let args = ctx.args.and_then(Value::as_object);
    let string_arg = |name: &str, default: &str| {
        args.and_then(|args| args.get(name))
            .and_then(Value::as_str)
            .unwrap_or(default)
            .to_string()
    };
    let bool_arg = |name: &str, default: bool| {
        args.and_then(|args| args.get(name))
            .and_then(Value::as_bool)
            .unwrap_or(default)
    };
    Ok(CommandOutcome {
        open_selection: Some(SelectionRequest {
            options: crate::session::log_options_from_args(ctx.args)?,
            settings: CommitSelection {
                purpose: string_arg("purpose", "copy commits"),
                prompt: string_arg("prompt", "Select commit(s) to copy"),
                multi: bool_arg("multi", false),
                allow_free_text: bool_arg("allowFreeText", false),
            },
            operation: SelectionOperation::CopyCommits,
        }),
        ..Default::default()
    })
}

/// Toggle a commit mark using its full identity in the acknowledged tree.
fn toggle_commit_mark(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(tree) = ctx.view.command_source_tree() else {
        ctx.info("Wait for the log view to render before selecting a commit");
        return Ok(CommandOutcome::default());
    };
    let oid = ctx.cursor.and_then(|cursor| {
        tree.line_nodes
            .get(cursor.line)
            .and_then(|line| tree.node(&line.node))
            .filter(|node| node.kind == NodeKind::Commit)
            .and_then(|node| node.commit.clone())
    });
    if oid
        .as_deref()
        .is_some_and(|oid| ctx.view.toggle_commit_mark(oid))
    {
        return Ok(CommandOutcome {
            refresh: false,
            ..Default::default()
        });
    }
    ctx.info("Place the cursor on a selectable commit to mark it");
    Ok(CommandOutcome::default())
}

/// Open the commit at point in a revision view, leaving the selection alone.
///
/// A picker keeps its marks and cursor: inspecting pushes a revision view above
/// it and the existing quit path returns to it unchanged.
fn inspect_commit(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let cursor_commit = ctx.cursor.and_then(|cursor| {
        let source = ctx
            .view
            .command_source_tree()
            .cloned()
            .unwrap_or_else(|| ctx.view.tree().clone());
        source
            .line_nodes
            .get(cursor.line)
            .and_then(|line| source.node(&line.node))
            .filter(|node| node.kind == NodeKind::Commit)
            .and_then(|node| node.commit.clone())
    });
    let Some(oid) = cursor_commit else {
        ctx.info("Place the cursor on a commit to inspect it");
        return Ok(CommandOutcome::default());
    };
    Ok(CommandOutcome {
        open_view: Some((ViewKind::Other("revision".to_string()), Placement::Main)),
        open_args: Some(serde_json::json!({ "oid": oid })),
        ..Default::default()
    })
}

/// Prompt for a revision and return its validated full commit object ID.
fn enter_revision(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    if !ctx
        .view
        .commit_selection()
        .is_some_and(|selection| selection.allow_free_text)
    {
        ctx.info("Free-text revisions are not available for this selection");
        return Ok(CommandOutcome::default());
    }
    let prompt = ViewPromptParams {
        prompt_id: String::new(),
        kind: PromptKind::Text,
        title: "Enter a commit revision".to_string(),
        detail: None,
        yes_label: None,
        no_label: None,
        destructive: None,
        default: None,
        placeholder: Some("Revision".to_string()),
        secret: None,
        items: None,
        allow_custom: None,
        preselected: None,
        min: None,
        max: None,
    };
    Ok(CommandOutcome {
        prompt: Some((prompt, PromptAction::Revision)),
        ..Default::default()
    })
}

/// Drop every record from the process log and re-render the view.
fn clear_process_log(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    crate::runner::global_log().clear();
    Ok(CommandOutcome {
        refresh: true,
        ..Default::default()
    })
}

macro_rules! menu_opener {
    ($name:ident, $menu:literal) => {
        /// Open the menu with this name.
        fn $name(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
            open_menu(ctx, $menu)
        }
    };
}

/// Define a command that saves or restores the open menu's switches/options.
macro_rules! menu_args {
    ($(#[$doc:meta])* $name:ident, $method:ident, $message:literal) => {
        $(#[$doc])*
        fn $name(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
            match ctx.view.menu_mut() {
                Some(menu) => {
                    menu.$method();
                    ctx.info($message);
                }
                None => ctx.info("No menu is open"),
            }
            Ok(CommandOutcome::default())
        }
    };
}

/// Define a command that applies a visibility command to the section at point.
macro_rules! section_visibility {
    ($name:ident, $command:ident) => {
        fn $name(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
            let recursive = ctx.recursive();
            apply_visibility(ctx, VisibilityCommand::$command { recursive })
        }
    };
}

/// Define a command that sets the view's detail level.
macro_rules! detail_level {
    ($name:ident, $level:literal) => {
        fn $name(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
            apply_visibility(ctx, VisibilityCommand::SetDetail($level))
        }
    };
}

/// Open the branch menu with its Configuration rows annotated.
///
/// The static definition carries the base labels; here the current local
/// branch's explicit values (or `unset`, or guidance with no local branch)
/// are rendered into the row labels themselves. Annotation never fails the
/// open: when the repository cannot be read the base labels stand.
fn open_branch(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let mut menu = crate::menus::by_name("branch", ctx.keymaps)
        .ok_or_else(|| crate::Error::new("The `branch` menu is not implemented yet."))?;
    if let Ok(repo) = GitRepo::open(ctx.repo_path) {
        crate::menus::branch::annotate(&mut menu, &repo);
    }
    Ok(CommandOutcome {
        open_menu: Some(menu),
        ..Default::default()
    })
}

/// Resolve the config menu's selected scope, or report a readable message and
/// return `None` when the selection is not exactly one usable scope.
fn config_scope(ctx: &mut CommandCtx<'_>) -> Result<Option<crate::git::ConfigScope>> {
    let args: crate::menu::Args = match ctx.args.filter(|value| !value.is_null()) {
        Some(value) => serde_json::from_value(value.clone()).map_err(|error| {
            crate::Error::new(format!(
                "Expected config switches and option values: {error}"
            ))
        })?,
        None => crate::menu::Args::default(),
    };
    for key in &args.switches {
        if !matches!(key.as_str(), "-l" | "-g" | "-f") {
            ctx.info(format!("Unsupported config switch {key}"));
            return Ok(None);
        }
    }
    for key in args.options.keys() {
        if key != "=f" {
            ctx.info(format!("Unsupported config option {key}"));
            return Ok(None);
        }
    }
    let local = args.switches.iter().any(|key| key == "-l");
    let global = args.switches.iter().any(|key| key == "-g");
    let file = args.switches.iter().any(|key| key == "-f");
    if [local, global, file]
        .iter()
        .filter(|selected| **selected)
        .count()
        != 1
    {
        ctx.info("Select exactly one configuration scope: -l, -g, or -f");
        return Ok(None);
    }
    let path = args
        .options
        .get("=f")
        .map(|value| value.trim())
        .filter(|value| !value.is_empty());
    if !file && path.is_some() {
        ctx.info("A configuration file path requires -f");
        return Ok(None);
    }
    if file {
        let Some(path) = path else {
            ctx.info("A configuration file path is required with -f");
            return Ok(None);
        };
        return Ok(Some(crate::git::ConfigScope::File(
            std::path::PathBuf::from(path),
        )));
    }
    Ok(Some(if global {
        crate::git::ConfigScope::Global
    } else {
        crate::git::ConfigScope::Local
    }))
}

/// Read the explicit value of one config setting in `scope`, or `None` when
/// unset. An unparseable stored closed-set value is an error so the menu can
/// render it as `unreadable` rather than misreport it as `unset`.
fn config_current(
    repo: &GitRepo,
    scope: &crate::git::ConfigScope,
    setting: &str,
) -> Result<Option<String>> {
    match setting {
        "pull.rebase" => repo
            .config_get_scoped(scope, "pull.rebase")?
            .map(|value| {
                crate::git::RebaseValue::parse(&value)
                    .map(|value| value.to_string())
                    .ok_or_else(|| crate::Error::new(format!("Invalid pull.rebase value: {value}")))
            })
            .transpose(),
        "push.default" => repo
            .config_get_scoped(scope, "push.default")?
            .map(|value| {
                crate::git::PushDefault::parse(&value)
                    .map(|value| format!("{value:?}").to_ascii_lowercase())
            })
            .transpose(),
        key => Ok(repo
            .config_get_scoped(scope, key)?
            .map(|value| value.trim().to_owned())),
    }
}

/// Start a config setting write: resolve the menu-selected scope, preview the
/// explicit scoped value, and ask for the new value (or `unset`).
fn config_set(ctx: &mut CommandCtx<'_>, setting: &str) -> Result<CommandOutcome> {
    let Some(scope) = config_scope(ctx)? else {
        return Ok(CommandOutcome::default());
    };
    let repo = GitRepo::open(ctx.repo_path)?;
    let current = match config_current(&repo, &scope, setting) {
        Ok(value) => value,
        Err(err) => {
            report_config_error(ctx, &err);
            return Ok(CommandOutcome::default());
        }
    };
    let (display, default) = match &current {
        Some(value) if !value.is_empty() => (value.clone(), value.clone()),
        _ => ("unset".to_string(), String::new()),
    };
    let mut prompt = branch_name_prompt(
        &format!("Set {setting} ({scope}; current: {display}) — type unset to clear"),
        &default,
        "Value or unset",
    );
    prompt.detail = current;
    Ok(CommandOutcome {
        prompt: Some((
            prompt,
            PromptAction::ConfigValue {
                setting: setting.to_string(),
                scope,
            },
        )),
        ..Default::default()
    })
}

/// Set `user.name` through the config menu.
fn config_set_user_name(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    config_set(ctx, "user.name")
}

/// Set `user.email` through the config menu.
fn config_set_user_email(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    config_set(ctx, "user.email")
}

/// Set `pull.rebase` through the config menu.
fn config_set_pull_rebase(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    config_set(ctx, "pull.rebase")
}

/// Set `push.default` through the config menu.
fn config_set_push_default(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    config_set(ctx, "push.default")
}

/// Start a server-option write: preview the effective value and ask for the new
/// value (or `unset`).
fn config_set_server(ctx: &mut CommandCtx<'_>, setting: &str) -> Result<CommandOutcome> {
    let config = match &ctx.config {
        Some(service) => Some(service.config()),
        None => crate::config::load_config(&crate::config::LoadOptions {
            repo_path: Some(PathBuf::from(ctx.repo_path)),
            ..Default::default()
        })
        .ok()
        .map(Arc::new),
    };
    let Some(config) = config else {
        ctx.info("Server configuration is unavailable");
        return Ok(CommandOutcome::default());
    };
    let Some(current) = crate::config::server_effective_value(&config, setting) else {
        return Err(crate::Error::new("Invalid server configuration selection"));
    };
    let mut prompt = branch_name_prompt(
        &format!("Set {setting} (server; current: {current}) — type unset to clear"),
        &current,
        "Value or unset",
    );
    prompt.detail = Some(current);
    Ok(CommandOutcome {
        prompt: Some((
            prompt,
            PromptAction::ServerConfigValue {
                setting: setting.to_string(),
            },
        )),
        ..Default::default()
    })
}

/// Refuse a setting the editor owns; the row is greyed out for rich clients.
const EDITOR_MANAGED_SETTING: &str = "Managed by your editor, not this menu: keymaps come from the `profile` in your editor's setup (e.g. initialization options). No change was written.";

/// Report that a gated setting is managed by the editor and write nothing.
fn refuse_editor_managed(ctx: &mut CommandCtx<'_>) -> CommandOutcome {
    ctx.info(EDITOR_MANAGED_SETTING);
    CommandOutcome::default()
}

/// Set the profile through the config menu.
fn config_set_server_profile(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    if ctx.rich {
        return Ok(refuse_editor_managed(ctx));
    }
    config_set_server(ctx, "profile")
}

/// Set `diff.context` through the config menu.
fn config_set_server_diff_context(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    config_set_server(ctx, "diff.context")
}

/// Set `sections.default_visibility` through the config menu.
fn config_set_server_section_visibility(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    config_set_server(ctx, "sections.default_visibility")
}

/// Set `status.key_hints` through the config menu.
fn config_set_server_key_hints(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    if ctx.rich {
        return Ok(refuse_editor_managed(ctx));
    }
    config_set_server(ctx, "status.key_hints")
}

/// Set `plain.max_section_lines` through the config menu.
fn config_set_server_plain_max_lines(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    config_set_server(ctx, "plain.max_section_lines")
}

/// Set `actions.title_style` through the config menu.
fn config_set_server_title_style(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    config_set_server(ctx, "actions.title_style")
}

/// Set `pick.max_items` through the config menu.
fn config_set_server_pick_max_items(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    config_set_server(ctx, "pick.max_items")
}

/// Open the config menu with its Git settings and Server rows annotated.
fn open_config(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let mut menu = crate::menus::by_name("config", ctx.keymaps)
        .ok_or_else(|| crate::Error::new("The `config` menu is not implemented yet."))?;
    if let Ok(repo) = GitRepo::open(ctx.repo_path) {
        crate::menus::config::annotate(&mut menu, &repo);
    }
    let config = ctx
        .config
        .as_ref()
        .map(|service| service.config())
        .or_else(|| {
            crate::config::load_config(&crate::config::LoadOptions {
                repo_path: Some(PathBuf::from(ctx.repo_path)),
                ..Default::default()
            })
            .ok()
            .map(Arc::new)
        });
    if let Some(config) = config {
        crate::menus::config::annotate_server(&mut menu, &config, ctx.rich);
    }
    Ok(CommandOutcome {
        open_menu: Some(menu),
        ..Default::default()
    })
}
menu_opener!(open_log, "log");
menu_opener!(open_diff, "diff");
menu_opener!(open_fetch, "fetch");
menu_opener!(open_pull, "pull");
menu_opener!(open_push, "push");
menu_opener!(open_merge, "merge");
menu_opener!(open_rebase, "rebase");
menu_opener!(open_stash, "stash");

/// Open the repository's server-rendered stash list view.
fn stash_list(_ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    Ok(CommandOutcome {
        open_view: Some((ViewKind::Other("stash".to_string()), Placement::Main)),
        ..Default::default()
    })
}

/// Refresh the status view so its structured Modules section lists the modules.
///
/// The read here distinguishes an empty repository, which reports a message
/// instead of refreshing to an unchanged status, from a populated one whose
/// module rows are the structured result.
fn submodule_list(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let modules = GitRepo::open(ctx.repo_path)?.submodule_list()?;
    if modules.is_empty() {
        ctx.info("No submodules");
        return Ok(CommandOutcome::default());
    }
    Ok(CommandOutcome {
        refresh: true,
        cursor_nodes: vec!["section:modules".to_string()],
        ..Default::default()
    })
}

/// Submodule menu switches `git submodule update` accepts, mapped to Git flags.
const SUBMODULE_UPDATE_SWITCHES: &[(&'static str, &'static str)] = &[
    ("-f", "--force"),
    ("-r", "--recursive"),
    ("-N", "--no-fetch"),
    ("-C", "--checkout"),
    ("-R", "--rebase"),
    ("-M", "--merge"),
    ("-U", "--remote"),
];

/// The only submodule menu switch `git submodule sync` and `foreach` accept.
const SUBMODULE_RECURSIVE_SWITCHES: &[(&'static str, &'static str)] = &[("-r", "--recursive")];

/// Submodule menu switches `git submodule add` accepts, mapped to Git flags.
const SUBMODULE_ADD_SWITCHES: &[(&'static str, &'static str)] = &[("-f", "--force")];

/// The destructive submodule actions' `--force` switch.
const SUBMODULE_FORCE_SWITCHES: &[(&'static str, &'static str)] = &[("-f", "--force")];

/// Update the module at point to the commit the superproject records.
fn submodule_update(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(path) = submodule_at_point(ctx) else {
        return Ok(submodule_selection_refusal(ctx));
    };
    let Some(switches) = submodule_switches(ctx, "submodule.update", SUBMODULE_UPDATE_SWITCHES)?
    else {
        return Ok(CommandOutcome::default());
    };
    let outcome = GitRepo::open(ctx.repo_path)?.submodule_update(&path, &switches)?;
    report_merge_outcome(ctx, outcome, format!("Updated submodule {path}"))
}

/// Initialize and update the module at point.
fn submodule_populate(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(path) = submodule_at_point(ctx) else {
        return Ok(submodule_selection_refusal(ctx));
    };
    let Some(switches) = submodule_switches(ctx, "submodule.populate", SUBMODULE_UPDATE_SWITCHES)?
    else {
        return Ok(CommandOutcome::default());
    };
    let outcome = GitRepo::open(ctx.repo_path)?.submodule_populate(&path, &switches)?;
    report_merge_outcome(ctx, outcome, format!("Populated submodule {path}"))
}

/// Synchronize the module at point's configured URL.
fn submodule_synchronize(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(path) = submodule_at_point(ctx) else {
        return Ok(submodule_selection_refusal(ctx));
    };
    let Some(switches) =
        submodule_switches(ctx, "submodule.synchronize", SUBMODULE_RECURSIVE_SWITCHES)?
    else {
        return Ok(CommandOutcome::default());
    };
    let outcome = GitRepo::open(ctx.repo_path)?.submodule_sync(&path, &switches)?;
    report_merge_outcome(ctx, outcome, format!("Synchronized submodule {path}"))
}

/// Fetch in every populated module through `git submodule foreach`.
fn submodule_fetch(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(switches) = submodule_switches(ctx, "submodule.fetch", SUBMODULE_RECURSIVE_SWITCHES)?
    else {
        return Ok(CommandOutcome::default());
    };
    let outcome = GitRepo::open(ctx.repo_path)?.submodule_fetch(&switches)?;
    report_merge_outcome(ctx, outcome, "Fetched modules".to_string())
}

/// Add a new submodule, asking for its path and URL before mutating anything.
fn submodule_add(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(switches) = submodule_switches(ctx, "submodule.add", SUBMODULE_ADD_SWITCHES)? else {
        return Ok(CommandOutcome::default());
    };
    let switches = switches.into_iter().map(str::to_string).collect();
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Submodule path", "", "Path"),
            PromptAction::SubmoduleAdd { switches },
        )),
        ..Default::default()
    })
}

/// Register the configured module at point in `.git/config`.
fn submodule_register(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(path) = submodule_at_point(ctx) else {
        return Ok(submodule_selection_refusal(ctx));
    };
    let Some(_switches) = submodule_switches(ctx, "submodule.register", &[])? else {
        return Ok(CommandOutcome::default());
    };
    let result = GitRepo::open(ctx.repo_path)?.submodule_register(&path);
    report_git_result(ctx, result, format!("Registered submodule {path}"))
}

/// Deinitialize the module at point after confirmation or `--force`.
fn submodule_unpopulate(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(path) = submodule_at_point(ctx) else {
        return Ok(submodule_selection_refusal(ctx));
    };
    let Some(switches) = submodule_switches(ctx, "submodule.unpopulate", SUBMODULE_FORCE_SWITCHES)?
    else {
        return Ok(CommandOutcome::default());
    };
    let force = switches.contains(&"--force");
    if force {
        let outcome = GitRepo::open(ctx.repo_path)?.submodule_unpopulate(&path, true)?;
        return report_merge_outcome(ctx, outcome, format!("Unpopulated submodule {path}"));
    }
    Ok(CommandOutcome {
        prompt: Some((
            head_commit_prompt(
                &format!("Unpopulate submodule '{path}'?"),
                Some("This removes the submodule worktree but keeps its configuration."),
            ),
            PromptAction::SubmoduleUnpopulateConfirm { path, force },
        )),
        ..Default::default()
    })
}

/// Remove the module at point after confirmation or `--force`.
fn submodule_remove(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(path) = submodule_at_point(ctx) else {
        return Ok(submodule_selection_refusal(ctx));
    };
    let Some(switches) = submodule_switches(ctx, "submodule.remove", SUBMODULE_FORCE_SWITCHES)?
    else {
        return Ok(CommandOutcome::default());
    };
    if switches.contains(&"--force") {
        let outcome = GitRepo::open(ctx.repo_path)?.submodule_remove(&path)?;
        return report_merge_outcome(ctx, outcome, format!("Removed submodule {path}"));
    }
    Ok(CommandOutcome {
        prompt: Some((
            head_commit_prompt(
                &format!("Remove submodule '{path}'?"),
                Some("This deletes the submodule worktree, its index entry and its .gitmodules section."),
            ),
            PromptAction::SubmoduleRemoveConfirm { path },
        )),
        ..Default::default()
    })
}

/// The repository-relative path of the module row under the cursor, resolved
/// through the acknowledged tree rather than the rendered text.
fn submodule_at_point(ctx: &CommandCtx<'_>) -> Option<String> {
    let cursor = ctx.cursor?;
    let source = ctx
        .view
        .command_source_tree()
        .unwrap_or_else(|| ctx.view.tree());
    source
        .line_nodes
        .get(cursor.line)
        .filter(|line| line.section.as_deref() == Some("modules"))
        .and_then(|line| line.path.clone())
}

/// Refuse a per-module action when the cursor is not on a Modules row.
fn submodule_selection_refusal(ctx: &mut CommandCtx<'_>) -> CommandOutcome {
    ctx.effects.push(Effect::Message {
        level: MessageLevel::Warn,
        text: "No submodule at point.".to_string(),
        hint: Some("Place the cursor on a row in the Modules section, then try again.".to_string()),
        detail: None,
    });
    CommandOutcome::default()
}

/// Read the submodule menu's switches as Git arguments for `command`.
///
/// Only the switches `allowed` maps are forwarded; one this action cannot honour
/// is a warning instead of being silently dropped.
fn submodule_switches(
    ctx: &mut CommandCtx<'_>,
    command: &str,
    allowed: &[(&'static str, &'static str)],
) -> Result<Option<Vec<&'static str>>> {
    let args: crate::menu::Args = match ctx.args.filter(|value| !value.is_null()) {
        Some(value) => serde_json::from_value(value.clone()).map_err(|error| {
            crate::Error::new(format!(
                "Expected {command} switches and option values: {error}"
            ))
        })?,
        None => crate::menu::Args::default(),
    };
    if !args.options.is_empty() {
        ctx.effects.push(Effect::message(
            MessageLevel::Warn,
            format!(
                "{command} does not support option values: {}",
                args.options.keys().cloned().collect::<Vec<_>>().join(", ")
            ),
        ));
        return Ok(None);
    }
    let mut switches = Vec::new();
    for key in args.switches {
        let Some(switch) = allowed
            .iter()
            .find_map(|(short, long)| (*short == key.as_str()).then_some(*long))
        else {
            ctx.effects.push(Effect::message(
                MessageLevel::Warn,
                format!("{command} does not support the selected argument: {key}"),
            ));
            return Ok(None);
        };
        switches.push(switch);
    }
    Ok(Some(switches))
}

/// The stash commit under the cursor: the row's stable identity.
///
/// Resolution reads the same server tree the row was rendered from, so a
/// command never reconstructs identity from text or a positional `stash@{n}`.
fn stash_commit_at_point(ctx: &CommandCtx<'_>) -> Option<String> {
    let source = ctx
        .view
        .command_source_tree()
        .unwrap_or_else(|| ctx.view.tree());
    let cursor = ctx.cursor?;
    source
        .line_nodes
        .get(cursor.line)
        .and_then(|line| source.node(&line.node))
        .filter(|node| node.kind == NodeKind::Commit)
        .and_then(|node| node.commit.clone())
}

/// Open the stash entry at point in a revision view, leaving the selection alone.
fn stash_show(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(oid) = stash_commit_at_point(ctx) else {
        ctx.info("Place the cursor on a stash entry to show it");
        return Ok(CommandOutcome::default());
    };
    Ok(CommandOutcome {
        open_view: Some((ViewKind::Other("revision".to_string()), Placement::Main)),
        open_args: Some(serde_json::json!({ "oid": oid })),
        ..Default::default()
    })
}

/// Apply the stash entry at point, keeping it in the list.
fn stash_apply(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(commit) = stash_commit_at_point(ctx) else {
        ctx.info("Place the cursor on a stash entry to apply it");
        return Ok(CommandOutcome::default());
    };
    let repo = GitRepo::open(ctx.repo_path)?;
    report_stash_result(
        ctx,
        &repo,
        repo.stash_apply(&commit),
        "Applied stash".to_string(),
    )
}

/// Pop the stash entry at point, removing it only on a clean apply.
fn stash_pop(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(commit) = stash_commit_at_point(ctx) else {
        ctx.info("Place the cursor on a stash entry to pop it");
        return Ok(CommandOutcome::default());
    };
    let repo = GitRepo::open(ctx.repo_path)?;
    report_stash_result(
        ctx,
        &repo,
        repo.stash_pop(&commit),
        "Popped stash".to_string(),
    )
}

/// Drop the stash entry at point after confirming its stable commit.
fn stash_drop(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(commit) = stash_commit_at_point(ctx) else {
        ctx.info("Place the cursor on a stash entry to drop it");
        return Ok(CommandOutcome::default());
    };
    let mut prompt = branch_name_prompt(&format!("Drop stash {commit}?"), "", "Confirm drop");
    prompt.kind = PromptKind::Confirm;
    prompt.yes_label = Some("Drop".to_string());
    prompt.no_label = Some("Keep".to_string());
    prompt.destructive = Some(true);
    Ok(CommandOutcome {
        prompt: Some((prompt, PromptAction::StashDrop { commit })),
        ..Default::default()
    })
}

/// Prompt for a branch name, then create it from the stash entry at point.
fn stash_branch(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(commit) = stash_commit_at_point(ctx) else {
        ctx.info("Place the cursor on a stash entry to branch from it");
        return Ok(CommandOutcome::default());
    };
    Ok(CommandOutcome {
        prompt: Some((
            branch_name_prompt("Stash branch", "", "New branch name"),
            PromptAction::StashBranch { commit },
        )),
        ..Default::default()
    })
}

menu_opener!(open_tag, "tag");
menu_opener!(open_reset, "reset");
menu_opener!(open_revert, "revert");
menu_opener!(open_cherry_pick, "cherry-pick");
menu_opener!(open_bisect, "bisect");
menu_opener!(open_remote, "remote");
menu_opener!(open_submodule, "submodule");
menu_opener!(open_worktree, "worktree");
menu_opener!(open_ignore, "ignore");
menu_opener!(open_notes, "notes");
menu_opener!(open_patch_apply, "patch-apply");
menu_opener!(open_patch_create, "patch-create");

menu_args!(
    /// Remember the current switches/options as this menu's defaults.
    ///
    /// Storage is in memory for now; persisted global/per-repo storage arrives
    /// with the menu configuration work (§3.11, §3.18).
    save_menu_args,
    save_args,
    "Saved menu arguments"
);

menu_args!(
    /// Restore the menu's saved switches/options.
    reset_menu_args,
    reset_args,
    "Reset menu arguments"
);

/// Flip the view between interactive and text mode; the session applies it.
fn toggle_text_mode(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let mode = match ctx.view.mode() {
        ViewMode::Text => ViewMode::Interactive,
        ViewMode::Interactive => ViewMode::Text,
    };
    Ok(CommandOutcome {
        mode: Some(mode),
        ..Default::default()
    })
}

/// Copy the value at point as a clipboard effect, from the request-bound tree.
fn copy_value(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let source = ctx
        .view
        .command_source_tree()
        .cloned()
        .unwrap_or_else(|| ctx.view.tree().clone());
    let selection = ctx
        .selection
        .map(|selection| (selection.start_line, selection.end_line));
    match source.copy_value(ctx.cursor.map(|cursor| cursor.line), selection) {
        Some(text) => ctx.effects.push(Effect::Clipboard { text }),
        None => ctx
            .effects
            .push(Effect::message(MessageLevel::Warn, "Nothing to copy here")),
    }
    Ok(CommandOutcome::default())
}

/// Visit the worktree file at point.
///
/// Resolution is server-owned: the request tree maps the cursor's line to a file
/// and new-side line, and the client only opens the resulting location.
fn visit(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let Some(cursor) = ctx.cursor else {
        ctx.info("Nothing to visit here");
        return Ok(CommandOutcome::default());
    };
    let source = ctx
        .view
        .command_source_tree()
        .cloned()
        .unwrap_or_else(|| ctx.view.tree().clone());
    if let Some(location) = source.definition(
        ctx.repo_path,
        Position::new(cursor.line as u32, cursor.column as u32),
    ) {
        ctx.effects.push(Effect::VisitFile {
            uri: location.uri.as_str().to_string(),
            line: location.range.start.line,
            column: location.range.start.character,
        });
        return Ok(CommandOutcome::default());
    }
    // Commit rows carry structured identity but no worktree path, so Enter on
    // one opens its revision view. The lookup is by line node, so it holds
    // wherever the cursor sits on the row.
    let cursor_commit = source
        .line_nodes
        .get(cursor.line)
        .and_then(|line| source.node(&line.node))
        .filter(|node| node.kind == NodeKind::Commit)
        .and_then(|node| node.commit.clone());
    if let Some(oid) = cursor_commit {
        return Ok(CommandOutcome {
            open_view: Some((ViewKind::Other("revision".to_string()), Placement::Main)),
            open_args: Some(serde_json::json!({ "oid": oid })),
            ..Default::default()
        });
    }
    ctx.info("Nothing to visit here");
    Ok(CommandOutcome::default())
}

/// Confirm a commit selection; managed drafts require versioned save/finish.
fn confirm(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    if ctx.view.commit_selection().is_some() {
        let Some(tree) = ctx.view.command_source_tree() else {
            ctx.info("Wait for the log view to render before selecting a commit");
            return Ok(CommandOutcome::default());
        };
        let cursor_oid = ctx.cursor.and_then(|cursor| {
            tree.line_nodes
                .get(cursor.line)
                .and_then(|line| tree.node(&line.node))
                .filter(|node| node.kind == NodeKind::Commit)
                .and_then(|node| node.commit.as_deref())
        });
        let selected = ctx.view.selected_commits(cursor_oid);
        if selected.is_empty() {
            ctx.info("Place the cursor on a commit to confirm the selection");
            return Ok(CommandOutcome::default());
        }
        return Ok(CommandOutcome {
            selected_commits: Some(selected),
            ..Default::default()
        });
    }
    let cursor_commit = ctx.cursor.and_then(|cursor| {
        let source = ctx
            .view
            .command_source_tree()
            .cloned()
            .unwrap_or_else(|| ctx.view.tree().clone());
        source
            .line_nodes
            .get(cursor.line)
            .and_then(|line| source.node(&line.node))
            .filter(|node| node.kind == NodeKind::Commit)
            .and_then(|node| node.commit.clone())
    });
    if let Some(oid) = cursor_commit {
        return Ok(CommandOutcome {
            open_view: Some((ViewKind::Other("revision".to_string()), Placement::Main)),
            open_args: Some(serde_json::json!({ "oid": oid })),
            ..Default::default()
        });
    }
    if ctx.draft_run_id().is_none() {
        ctx.info("Nothing to confirm");
        return Ok(CommandOutcome::default());
    }
    ctx.info("Use magit.command common.confirm with the exact synchronized commit message version");
    Ok(CommandOutcome::default())
}

/// Add-signoff is delivered by the commit draft lane as a versioned
/// `workspace/applyEdit`; an ordinary view invocation only explains that.
fn add_signoff(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    if ctx.draft_run_id().is_none() {
        ctx.info("Open a commit message draft to add a Signed-off-by trailer");
        return Ok(CommandOutcome::default());
    }
    ctx.info("Use magit.command commit-message.add-signoff with the exact synchronized commit message version");
    Ok(CommandOutcome::default())
}

/// Cancel closes a menu, aborts a pending editor bridge edit, falls through
/// when the user has a visual selection, and is a quiet no-op otherwise.
fn cancel(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    if let Some(edit_id) = ctx.draft_run_id() {
        if editor::registry().resolve(edit_id, Reply::Abort) {
            return Ok(CommandOutcome::default());
        }
    }
    if ctx.view.menu().is_some() {
        return Ok(CommandOutcome {
            pop: true,
            ..Default::default()
        });
    }
    if ctx.view.commit_selection().is_some()
        || *ctx.view.kind() == crate::view::ViewKind::RebaseTodo
    {
        return Ok(CommandOutcome {
            pop: true,
            ..Default::default()
        });
    }
    if ctx.selection.is_some() {
        let key = ctx.key.clone().unwrap_or_else(|| "Escape".to_string());
        ctx.extend(vec![Effect::PassThrough { key }]);
    }
    Ok(CommandOutcome::default())
}

/// Quit the current view, closing the session when it is the root view.
fn quit(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    ctx.extend(vec![Effect::Quit]);
    Ok(CommandOutcome::default())
}

fn apply_visibility(
    ctx: &mut CommandCtx<'_>,
    command: VisibilityCommand,
) -> Result<CommandOutcome> {
    // Positional commands use their bound source; global visibility uses the ack.
    let source = ctx
        .view
        .command_source_tree()
        .cloned()
        .unwrap_or_else(|| ctx.view.tree().clone());
    ctx.view
        .set_visibility(&source, ctx.cursor.map(|cursor| cursor.line), command);
    Ok(CommandOutcome::default())
}

section_visibility!(toggle_section, Toggle);
section_visibility!(show_section, Show);
section_visibility!(hide_section, Hide);

fn show_all(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    apply_visibility(ctx, VisibilityCommand::ShowAll)
}

fn hide_all(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    apply_visibility(ctx, VisibilityCommand::HideAll)
}

fn more_detail(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    apply_visibility(ctx, VisibilityCommand::MoreDetail)
}

fn less_detail(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    apply_visibility(ctx, VisibilityCommand::LessDetail)
}

detail_level!(detail_level_1, 1);
detail_level!(detail_level_2, 2);
detail_level!(detail_level_3, 3);
detail_level!(detail_level_4, 4);

fn next_section(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    section_cursor_command(ctx, true)
}

fn cycle_visibility(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    ctx.view.cycle_visibility();
    Ok(CommandOutcome::default())
}

fn hierarchy_cursor(ctx: &mut CommandCtx<'_>, direction: Option<bool>) -> Result<CommandOutcome> {
    let tree = ctx
        .view
        .command_source_tree()
        .unwrap_or_else(|| ctx.view.tree());
    let target = ctx
        .cursor
        .and_then(|cursor| tree.navigation_node(cursor.line))
        .and_then(|node| match direction {
            Some(forward) => tree.sibling(&node.id, forward).or(Some(node)),
            None => tree.parent(&node.id).or(Some(node)),
        });
    Ok(CommandOutcome {
        cursor_nodes: target.map(|node| node.id.clone()).into_iter().collect(),
        ..Default::default()
    })
}

fn next_sibling(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    hierarchy_cursor(ctx, Some(true))
}

fn prev_sibling(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    hierarchy_cursor(ctx, Some(false))
}

fn parent_section(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    hierarchy_cursor(ctx, None)
}

fn prev_section(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    section_cursor_command(ctx, false)
}

/// Move to a visible structured header of the requested kind.
fn jump(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let args = ctx.args.and_then(Value::as_object);
    let kind = args
        .and_then(|args| args.get("kind"))
        .and_then(Value::as_str);
    let dir = args
        .and_then(|args| args.get("dir"))
        .and_then(Value::as_i64);
    let Some(kind) = kind.filter(|kind| matches!(*kind, "section" | "file" | "hunk")) else {
        ctx.info("Jump kind must be section, file or hunk");
        return Ok(CommandOutcome::default());
    };
    let Some(dir) = dir.filter(|dir| *dir == 1 || *dir == -1) else {
        ctx.info("Jump direction must be 1 or -1");
        return Ok(CommandOutcome::default());
    };
    let wanted = match kind {
        "section" => NodeKind::Section,
        "file" => NodeKind::File,
        _ => NodeKind::Hunk,
    };
    let Some(cursor) = ctx.cursor else {
        return Ok(CommandOutcome::default());
    };
    let source = ctx
        .view
        .command_source_tree()
        .unwrap_or_else(|| ctx.view.tree());
    let lines: Vec<usize> = source
        .line_nodes
        .iter()
        .enumerate()
        .filter_map(|(line, owner)| {
            (owner.kind == wanted
                && source
                    .node(&owner.node)
                    .is_some_and(|node| node.start_line == line))
            .then_some(line)
        })
        .collect();
    let target = if dir > 0 {
        lines.into_iter().find(|line| *line > cursor.line)
    } else {
        lines.into_iter().rev().find(|line| *line < cursor.line)
    };
    Ok(CommandOutcome {
        cursor: target.map(|line| Cursor { line, column: 0 }),
        ..Default::default()
    })
}

fn stage(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    stage_or_unstage(ctx, dispatch::Command::Stage)
}

fn unstage(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    stage_or_unstage(ctx, dispatch::Command::Unstage)
}

fn discard(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    stage_or_unstage(ctx, dispatch::Command::Discard)
}

fn stage_or_unstage(
    ctx: &mut CommandCtx<'_>,
    command: dispatch::Command,
) -> Result<CommandOutcome> {
    let selection = ctx.selection.map(|selection| dispatch::LineRange {
        start: selection.start_line as u32,
        end: selection.end_line as u32,
    });
    let source = ctx
        .view
        .command_source_tree()
        .unwrap_or_else(|| ctx.view.tree());
    // A stage request originating in the displayed staged section is never
    // retargeted to an unstaged hunk after a refresh. Visual selections retain
    // precedence and are resolved by their original section below.
    if command == dispatch::Command::Stage
        && selection.is_none()
        && ctx
            .cursor
            .and_then(|cursor| source.navigation_node(cursor.line))
            .is_some_and(|node| {
                node.kind == NodeKind::Hunk && node.section.as_deref() == Some("staged")
            })
    {
        return Ok(CommandOutcome::default());
    }
    let destinations = if command == dispatch::Command::Stage && ctx.selection.is_none() {
        ctx.cursor
            .and_then(|cursor| source.navigation_node(cursor.line))
            .filter(|node| {
                node.kind == NodeKind::Hunk && node.section.as_deref() == Some("unstaged")
            })
            .map(|node| {
                // Capture the successor and source ancestors before Git mutates the view.
                // Never follow the staged hunk's relocation when no sibling survives.
                let file = source.parent(&node.id);
                source
                    .sibling(&node.id, true)
                    .into_iter()
                    .chain(file)
                    .chain(file.and_then(|file| source.parent(&file.id)))
                    .map(|node| node.id.clone())
                    .collect()
            })
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let (effects, prompt) = stage_or_unstage_at(
        ctx.view,
        ctx.repo_path,
        ctx.diff_context,
        command,
        ctx.cursor,
        selection,
    )?;
    let succeeded = effects.is_empty();
    let move_cursor = succeeded && prompt.is_none();
    ctx.extend(effects);
    Ok(CommandOutcome {
        prompt,
        refresh: true,
        cursor_nodes: if move_cursor {
            destinations
        } else {
            Vec::new()
        },
        ..Default::default()
    })
}

fn stage_all(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let effects = run_resolution(ctx.repo_path, dispatch::Resolution::StageAllUnstaged)?;
    ctx.extend(effects);
    Ok(CommandOutcome {
        refresh: true,
        ..Default::default()
    })
}

fn unstage_all(ctx: &mut CommandCtx<'_>) -> Result<CommandOutcome> {
    let effects = run_resolution(ctx.repo_path, dispatch::Resolution::UnstageAllStaged)?;
    ctx.extend(effects);
    Ok(CommandOutcome {
        refresh: true,
        ..Default::default()
    })
}

/// The cursor line of the next or previous section header.
/// Move the cursor to the next (`forward`) or previous section header.
fn section_cursor_command(ctx: &mut CommandCtx<'_>, forward: bool) -> Result<CommandOutcome> {
    Ok(CommandOutcome {
        cursor: section_cursor(ctx.view, ctx.cursor, forward),
        ..Default::default()
    })
}

fn section_cursor(view: &OpenView, cursor: Option<Cursor>, forward: bool) -> Option<Cursor> {
    let cursor = cursor?;
    let source = view.command_source_tree().unwrap_or_else(|| view.tree());
    let sections: Vec<&Node> = source
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Section)
        .collect();
    let current = source
        .line_nodes
        .get(cursor.line)
        .and_then(|line| line.section.as_deref());
    let index = current.and_then(|section| {
        sections
            .iter()
            .position(|node| node.section.as_deref() == Some(section))
    });
    let target = match (index, forward) {
        (Some(index), true) => sections.get(index + 1),
        (Some(index), false) => index.checked_sub(1).and_then(|index| sections.get(index)),
        (None, true) => sections.first(),
        (None, false) => sections.last(),
    }?;
    Some(Cursor {
        line: target.start_line,
        column: 0,
    })
}

fn stage_or_unstage_at(
    view: &OpenView,
    repo_path: &str,
    diff_context: u32,
    command: dispatch::Command,
    cursor: Option<Cursor>,
    selection: Option<dispatch::LineRange>,
) -> Result<(Vec<Effect>, Option<(ViewPromptParams, PromptAction)>)> {
    // Resolve against the exact request tree; actions are addressed by its
    // node identities, never by index in a different retained render.
    let source = view.command_source_tree().unwrap_or_else(|| view.tree());

    let resolution = if let Some(range) = selection {
        // A visual selection wins over the node under the cursor (IMM-2).
        dispatch::resolve(command, dispatch::NodeKind::Other, Some(range))
    } else {
        let Some(cursor) = cursor else {
            return Ok((
                vec![Effect::message(
                    MessageLevel::Info,
                    "Place the cursor on a change to stage or unstage.",
                )],
                None,
            ));
        };
        let Some(node) = source
            .line_nodes
            .get(cursor.line)
            .and_then(|line| source.node(&line.node))
        else {
            return Ok((
                vec![Effect::message(
                    MessageLevel::Info,
                    "No change under the cursor.",
                )],
                None,
            ));
        };

        let current = view.tree();
        let node = if current.node(&node.id).is_some() {
            node
        } else {
            // The node moved or disappeared. Re-resolve by identity (a hunk id
            // is a content hash) before giving up; never use a bare line index.
            match re_resolve(current, node) {
                Some(node) => node,
                None => {
                    return Ok((
                        vec![Effect::message(MessageLevel::Warn, errors::HUNK_CHANGED)],
                        None,
                    ))
                }
            }
        };

        // An untracked file has no index entry to remove.
        if command == dispatch::Command::Unstage && node.section.as_deref() == Some("untracked") {
            return Ok((
                vec![Effect::message(
                    MessageLevel::Info,
                    dispatch::NOTHING_TO_UNSTAGE,
                )],
                None,
            ));
        }

        dispatch::resolve(command, dispatch_target(node), None)
    };

    let repo = GitRepo::open(repo_path)?.with_diff_context(diff_context);
    if let Some(path) = match &resolution {
        dispatch::Resolution::StageFile { path } | dispatch::Resolution::UnstageFile { path } => {
            Some(path.as_str())
        }
        _ => None,
    } {
        let section = if matches!(resolution, dispatch::Resolution::UnstageFile { .. }) {
            "staged"
        } else {
            file_worktree_section(source, path)
        };
        if !displayed_file_is_current(&repo, source, path, section)? {
            return Ok((
                vec![Effect::message(MessageLevel::Warn, errors::HUNK_CHANGED)],
                None,
            ));
        }
    }
    if matches!(
        resolution,
        dispatch::Resolution::DiscardAllUnstaged
            | dispatch::Resolution::DiscardAllUntracked
            | dispatch::Resolution::DiscardFile { .. }
            | dispatch::Resolution::DiscardHunk { .. }
            | dispatch::Resolution::DiscardSelection { .. }
    ) {
        if let dispatch::Resolution::DiscardFile { path } = &resolution {
            let section = file_worktree_section(source, path);
            if !displayed_file_is_current(&repo, source, path, section)? {
                return Ok((
                    vec![Effect::message(MessageLevel::Warn, errors::HUNK_CHANGED)],
                    None,
                ));
            }
        }
        let what = match &resolution {
            dispatch::Resolution::DiscardFile { path } => format!("Discard changes to {path}?"),
            dispatch::Resolution::DiscardHunk { path, .. } => {
                format!("Discard this hunk in {path}?")
            }
            dispatch::Resolution::DiscardSelection { .. } => {
                "Discard the selected changes?".to_string()
            }
            dispatch::Resolution::DiscardAllUntracked => "Delete all untracked files?".to_string(),
            _ => "Discard all unstaged changes?".to_string(),
        };
        let prompt = ViewPromptParams {
            prompt_id: String::new(),
            kind: PromptKind::Confirm,
            title: what,
            detail: None,
            yes_label: None,
            no_label: None,
            destructive: Some(true),
            default: Some(Value::Bool(false)),
            placeholder: None,
            secret: None,
            items: None,
            allow_custom: None,
            preselected: None,
            min: None,
            max: None,
        };
        return Ok((
            Vec::new(),
            Some((
                prompt,
                PromptAction::Discard {
                    fingerprint: RepositoryFingerprint::capture(&repo)?,
                    resolution,
                    tree: source.clone(),
                },
            )),
        ));
    }
    let effects = match &resolution {
        dispatch::Resolution::Selection {
            start,
            end,
            reverse,
        } => execute_displayed_selection(&repo, source, *start, *end, *reverse, false),
        dispatch::Resolution::DiscardSelection { start, end } => {
            execute_displayed_selection(&repo, source, *start, *end, false, true)
        }
        _ => dispatch::execute(&repo, &resolution, &[]),
    }?;
    Ok((effects, None))
}

/// Check the complete file state captured by the originating render.
fn displayed_file_is_current(
    repo: &GitRepo,
    tree: &Tree,
    path: &str,
    section: &str,
) -> Result<bool> {
    let Some(file) = tree.nodes.iter().find(|node| {
        node.kind == NodeKind::File
            && node.path.as_deref() == Some(path)
            && node.section.as_deref() == Some(section)
    }) else {
        return Ok(false);
    };
    let Some(crate::tree::MutationContent::File(captured)) = file.mutation.as_ref() else {
        return Ok(false);
    };
    let current = repo.file_mutation_identity(
        path,
        captured.original.as_ref().map(|(path, _)| path.as_str()),
        section != "staged",
    )?;
    fn matches(
        captured: &crate::git::FileMutationIdentity,
        current: &crate::git::FileMutationIdentity,
        staged: bool,
    ) -> bool {
        captured.head == current.head
            && captured.index == current.index
            && (staged || captured.worktree == current.worktree)
            && match (&captured.original, &current.original) {
                (None, None) => true,
                (Some((a, before)), Some((b, now))) => a == b && matches(before, now, staged),
                _ => false,
            }
    }
    Ok(matches(captured, &current, section == "staged"))
}

fn file_worktree_section<'a>(tree: &'a Tree, path: &str) -> &'a str {
    tree.nodes
        .iter()
        .find(|node| {
            node.kind == NodeKind::File
                && node.path.as_deref() == Some(path)
                && matches!(node.section.as_deref(), Some("unstaged" | "untracked"))
        })
        .and_then(|node| node.section.as_deref())
        .unwrap_or("unstaged")
}

/// Run a whole-section operation against `repo_path`.
fn run_resolution(repo_path: &str, resolution: dispatch::Resolution) -> Result<Vec<Effect>> {
    let repo = GitRepo::open(repo_path)?;
    dispatch::execute(&repo, &resolution, &[])
}

/// Resolve displayed coordinates before reading Git; fresh diffs only supply
/// current patch coordinates for the selected content identities.
fn execute_displayed_selection(
    repo: &GitRepo,
    tree: &Tree,
    start: u32,
    end: u32,
    staged: bool,
    discard: bool,
) -> Result<Vec<Effect>> {
    let (start, end) = (start.min(end) as usize, start.max(end) as usize);
    let section = if staged { "staged" } else { "unstaged" };
    // Preserve the selection's originating-section rule.
    if tree
        .line_nodes
        .get(start)
        .or_else(|| tree.line_nodes.get(end))
        .and_then(|line| line.section.as_deref())
        != Some(section)
    {
        return Ok(vec![Effect::message(
            MessageLevel::Info,
            crate::patch::NO_CHANGED_LINES,
        )]);
    }
    let selected = |node: &Node| start <= node.start_line && node.start_line <= end;
    let mut ops = Vec::new();
    let mut layouts = Vec::new();
    for file in tree
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::File && node.section.as_deref() == Some(section))
    {
        if end < file.start_line || start > file.end_line {
            continue;
        }
        let Some(path) = file.path.as_deref() else {
            continue;
        };
        let hunks: Vec<_> = tree
            .nodes
            .iter()
            .filter(|node| {
                node.kind == NodeKind::Hunk
                    && node.section.as_deref() == Some(section)
                    && node.path.as_deref() == Some(path)
            })
            .collect();
        let first_op = ops.len();
        if selected(file) {
            ops.push(SelectionOp::WholeFile { path: path.into() });
        } else {
            for hunk in &hunks {
                let Some(id) = hunk.hunk_id.as_deref() else {
                    continue;
                };
                if selected(hunk) {
                    ops.push(SelectionOp::WholeHunk {
                        path: path.into(),
                        hunk_id: id.into(),
                    });
                } else {
                    let lines: Vec<_> = tree
                        .nodes
                        .iter()
                        .filter(|node| {
                            node.kind == NodeKind::Line
                                && node.section.as_deref() == Some(section)
                                && node.path.as_deref() == Some(path)
                                && node.hunk_id.as_deref() == Some(id)
                                && selected(node)
                                && matches!(node.marker, Some('+') | Some('-'))
                        })
                        .filter_map(|node| node.line_index)
                        .collect();
                    if !lines.is_empty() {
                        ops.push(SelectionOp::Lines {
                            path: path.into(),
                            hunk_id: id.into(),
                            lines,
                        });
                    }
                }
            }
        }
        if ops.len() == first_op {
            continue;
        }
        let whole_file = ops[first_op..]
            .iter()
            .any(|op| matches!(op, SelectionOp::WholeFile { .. }));
        if whole_file && !displayed_file_is_current(repo, tree, path, section)? {
            return Ok(vec![Effect::message(
                MessageLevel::Warn,
                errors::HUNK_CHANGED,
            )]);
        }
        let diff = if staged {
            repo.diff_staged(path)?
        } else {
            repo.diff_unstaged(path)?
        };
        // Layout rows are deliberately unused: operations already contain the
        // request tree's identities and line_index offsets, not fresh rows.
        let layout = if whole_file {
            FileLayout::from_diff(&diff, 0).unwrap_or_else(|| FileLayout {
                path: path.to_string(),
                header: String::new(),
                header_line: 0,
                hunks: Vec::new(),
            })
        } else if let Some(layout) = FileLayout::from_diff(&diff, 0) {
            layout
        } else {
            return Ok(vec![Effect::message(
                MessageLevel::Warn,
                errors::HUNK_CHANGED,
            )]);
        };
        let unchanged = ops[first_op..].iter().all(|op| match op {
            SelectionOp::WholeFile { .. } => whole_file,
            SelectionOp::WholeHunk { hunk_id, .. } | SelectionOp::Lines { hunk_id, .. } => {
                // Selection execution also consumes the fresh file header.
                // Compare its semantics, not just content IDs or fresh rows.
                let captured = hunks
                    .iter()
                    .find(|node| node.hunk_id.as_ref() == Some(hunk_id))
                    .and_then(|node| node.mutation.as_ref());
                match captured {
                    Some(crate::tree::MutationContent::Hunk { hunk, .. }) => layout
                        .hunks
                        .iter()
                        .any(|h| &h.hunk.id == hunk_id && h.hunk.metadata == hunk.metadata),
                    _ => false,
                }
            }
        });
        if !unchanged {
            return Ok(vec![Effect::message(
                MessageLevel::Warn,
                errors::HUNK_CHANGED,
            )]);
        }
        layouts.push(layout);
    }
    // Validate every selected identity before mutating any file.
    let result = if discard {
        repo.discard_selection_ops(&layouts, &ops)
    } else {
        repo.apply_selection_ops(&layouts, &ops, staged)
    };
    errors::effects_for_result(result)
}

fn dispatch_target(node: &Node) -> dispatch::NodeKind {
    match node.kind {
        NodeKind::Section => match node.section.as_deref() {
            Some("unstaged") => dispatch::NodeKind::SectionUnstaged,
            Some("staged") => dispatch::NodeKind::SectionStaged,
            Some("untracked") => dispatch::NodeKind::SectionUntracked,
            _ => dispatch::NodeKind::Other,
        },
        NodeKind::File => match &node.path {
            Some(path) => dispatch::NodeKind::FileHeader { path: path.clone() },
            None => dispatch::NodeKind::Other,
        },
        NodeKind::Hunk => match (&node.path, &node.hunk_id) {
            (Some(path), Some(hunk_id)) => dispatch::NodeKind::HunkHeader {
                path: path.clone(),
                hunk_id: hunk_id.clone(),
            },
            _ => dispatch::NodeKind::Other,
        },
        NodeKind::Line => match (&node.path, &node.hunk_id) {
            (Some(path), Some(hunk_id)) => dispatch::NodeKind::DiffLine {
                changed: node.marker.is_some_and(|marker| marker != ' '),
                path: path.clone(),
                hunk_id: hunk_id.clone(),
            },
            _ => dispatch::NodeKind::Other,
        },
        _ => dispatch::NodeKind::Other,
    }
}
