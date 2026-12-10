use crate::errors::UserError;
use crate::patch::{self, FileDiff, FileLayout, Hunk, Selection, SelectionOp};
use crate::runner;
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

/// Git's supported `push.default` modes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PushDefault {
    Nothing,
    Current,
    Upstream,
    Simple,
    Matching,
}

/// Destination for an ignore rule.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IgnoreScope {
    /// The repository root `.gitignore`.
    Root,
    /// A `.gitignore` beside the selected repository-relative path.
    Directory,
    /// The repository's shared Git directory `info/exclude`.
    Repository,
    /// The configured (or default) user excludes file.
    User,
}

/// An ignore rule, either a literal repository path or an intentional pattern.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IgnoreRule<'a> {
    /// Ignore exactly this repository-relative path.
    LiteralPath(&'a Path),
    /// Add this explicitly supplied Git ignore pattern.
    Pattern(&'a str),
}

impl PushDefault {
    fn as_str(self) -> &'static str {
        match self {
            Self::Nothing => "nothing",
            Self::Current => "current",
            Self::Upstream => "upstream",
            Self::Simple => "simple",
            Self::Matching => "matching",
        }
    }
    /// Parse one stored or typed `push.default` value.
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "nothing" => Ok(Self::Nothing),
            "current" => Ok(Self::Current),
            "upstream" => Ok(Self::Upstream),
            "simple" => Ok(Self::Simple),
            "matching" => Ok(Self::Matching),
            _ => Err(Error::new(format!("Invalid push.default value: {value}"))),
        }
    }
}

/// The Git configuration file a scoped read or write targets.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConfigScope {
    /// The repository's own `.git/config`.
    Local,
    /// The current user's global configuration.
    Global,
    /// One explicit file, passed to Git with `--file`.
    File(PathBuf),
}

impl ConfigScope {
    /// The file-scope arguments placed before `--get` or the key.
    fn args(&self) -> Vec<String> {
        match self {
            Self::Local => vec!["--local".to_string()],
            Self::Global => vec!["--global".to_string()],
            Self::File(path) => vec!["--file".to_string(), path.to_string_lossy().into_owned()],
        }
    }
}

impl std::fmt::Display for ConfigScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Local => f.write_str("local"),
            Self::Global => f.write_str("global"),
            Self::File(path) => write!(f, "file {}", path.display()),
        }
    }
}

/// A validated `branch.<name>.rebase` / `pull.rebase` value: Git's booleans
/// plus `merges` (or `m`) and `interactive` (or `i`). Absence is `None` at
/// the call site and means unset: the branch inherits `pull.rebase`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RebaseValue {
    True,
    False,
    Merges,
    Interactive,
}

impl RebaseValue {
    /// Parse one stored or typed value, accepting Git's boolean spellings
    /// plus the `merges` / `interactive` shorthands (case-insensitive).
    /// Returns `None` for anything outside the Git-documented set.
    pub fn parse(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "true" | "yes" | "on" | "1" => Some(Self::True),
            "false" | "no" | "off" | "0" => Some(Self::False),
            "merges" | "m" => Some(Self::Merges),
            "interactive" | "i" => Some(Self::Interactive),
            _ => None,
        }
    }
    /// The canonical spelling persisted to Git config.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::True => "true",
            Self::False => "false",
            Self::Merges => "merges",
            Self::Interactive => "interactive",
        }
    }
    /// The next step when cycling: unset, true, false, merges, interactive,
    /// then back to unset (inherit). An unrecognized stored value restarts
    /// the cycle at true rather than silently keeping or clearing it.
    pub fn next_after(current: Option<Self>) -> Option<Self> {
        match current {
            None => Some(Self::True),
            Some(Self::True) => Some(Self::False),
            Some(Self::False) => Some(Self::Merges),
            Some(Self::Merges) => Some(Self::Interactive),
            Some(Self::Interactive) => None,
        }
    }
}

impl std::fmt::Display for RebaseValue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

const RECOMMENDED_GIT_VERSION: &str = include_str!("../RECOMMENDED_GIT_VERSION");

fn validate_repo_path(path: &Path) -> Result<()> {
    if path.as_os_str().is_empty()
        || path.is_absolute()
        || path.components().any(|part| {
            matches!(
                part,
                std::path::Component::ParentDir
                    | std::path::Component::RootDir
                    | std::path::Component::Prefix(_)
            )
        })
    {
        return Err(Error::new(
            "Ignore path must be a non-empty repository-relative path without traversal",
        ));
    }
    Ok(())
}

fn reject_symlink_components(root: &Path, path: &Path) -> Result<()> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| Error::new("Ignore destination escapes repository"))?;
    let mut current = root.to_path_buf();
    for component in relative.components() {
        current.push(component);
        if let Ok(metadata) = std::fs::symlink_metadata(&current) {
            if metadata.file_type().is_symlink() {
                return Err(Error::new("Ignore destination must not traverse symlinks"));
            }
        }
    }
    Ok(())
}

fn reject_symlink_destination(root: &Path, path: &Path) -> Result<()> {
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    let mut current = PathBuf::new();
    for component in path.components() {
        current.push(component);
        if let Ok(metadata) = std::fs::symlink_metadata(&current) {
            if metadata.file_type().is_symlink() {
                return Err(Error::new("Ignore destination must not traverse symlinks"));
            }
        }
    }
    Ok(())
}

fn user_excludes_path(root: &Path) -> Result<PathBuf> {
    // `-C` instead of `Command::current_dir` keeps every production Git spawn
    // on the structurally unconditional posix_spawn path; see `git_command`.
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["config", "--path", "--get", "core.excludesFile"])
        .output()?;
    if output.status.success() {
        return Ok(PathBuf::from(
            String::from_utf8_lossy(&output.stdout).trim(),
        ));
    }
    if output.status.code() != Some(1) {
        return Err(Error::git(GitFailure::from_output(
            &["config", "--path", "--get", "core.excludesFile"],
            output.status,
            &output.stderr,
        )));
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")));
    base.map(|base| base.join("git/ignore")).ok_or_else(|| {
        Error::new("Cannot resolve default user excludes file without HOME or XDG_CONFIG_HOME")
    })
}

/// Canonical hash input for one file's permission bits.
///
/// Two ASCII flag bytes followed by a NUL: `1`/`0` for read-only, then `1`/`0`
/// for any executable bit set (`#[cfg(unix)]` mode `& 0o111`; always `0`
/// elsewhere). Both come from `Permissions::readonly()` and the Unix mode, so
/// the same semantic state hashes identically on every platform; never derive
/// this from `Debug` output, which varies by platform.
fn permission_encoding(permissions: &std::fs::Permissions) -> [u8; 3] {
    let executable = {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        {
            false
        }
    };
    [
        if permissions.readonly() { b'1' } else { b'0' },
        if executable { b'1' } else { b'0' },
        0,
    ]
}

// Hash only this path's subtree. Never follow symlinks (including directory
// links), and include sorted membership so collapsed untracked directories are
// as strongly bound to their render as individual files.
fn worktree_identity(path: &Path) -> Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok("missing".into()),
        Err(error) => return Err(error.into()),
    };
    let mut hash = Sha256::new();
    if metadata.file_type().is_symlink() {
        hash.update(b"link\0");
        hash.update(std::fs::read_link(path)?.as_os_str().as_encoded_bytes());
    } else {
        hash.update(permission_encoding(&metadata.permissions()));
        if metadata.is_file() {
            hash.update(b"file\0");
            let mut file = std::fs::File::open(path)?;
            let mut buffer = [0; 65536];
            loop {
                let count = file.read(&mut buffer)?;
                if count == 0 {
                    break;
                }
                hash.update(&buffer[..count]);
            }
        } else if metadata.is_dir() {
            hash.update(b"directory\0");
            let mut children = std::fs::read_dir(path)?.collect::<std::io::Result<Vec<_>>>()?;
            children.sort_by_key(|child| child.file_name());
            for child in children {
                let name = child.file_name();
                let bytes = name.as_encoded_bytes();
                hash.update((bytes.len() as u64).to_le_bytes());
                hash.update(bytes);
                hash.update(worktree_identity(&child.path())?);
            }
        } else {
            return Err(Error::new(format!(
                "Cannot snapshot special file {}",
                path.display()
            )));
        }
    }
    Ok(format!("{:x}", hash.finalize()))
}

/// A single changed file: its display status char and its diff hunks.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    pub status: String,
    /// Old path for a staged rename or copy.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub orig_path: Option<String>,
    pub hunks: Vec<Hunk>,
    /// Render-time index, HEAD and worktree state used to validate file actions.
    #[serde(skip)]
    pub mutation_identity: Option<FileMutationIdentity>,
}

/// Exact repository state relevant to a rendered file row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileMutationIdentity {
    pub head: String,
    pub index: String,
    pub worktree: String,
    /// Rename/copy source, including the state of that endpoint.
    pub original: Option<(String, Box<FileMutationIdentity>)>,
}

/// Destination path → origin path for the renames and copies on one side.
///
/// Built by one whole-repository scan and scoped to a single status read, so
/// every file body of that render looks its origin up instead of rescanning.
#[derive(Debug, Default)]
pub struct RenameOrigins {
    origins: HashMap<String, String>,
}

impl RenameOrigins {
    /// The old path when `path` is the new side of a rename or copy.
    pub fn origin(&self, path: &str) -> Option<&str> {
        self.origins.get(path).map(String::as_str)
    }
}

/// A single stash entry: its stable commit identity plus display coordinates.
///
/// The identity is the stash commit, never the `stash@{n}` position, so a
/// refresh that adds or drops entries keeps every surviving row stable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StashEntry {
    /// The commit the stash entry points at; the stable node identity.
    pub commit: String,
    /// The positional name Git reports, e.g. `stash@{0}`, for display only.
    pub name: String,
    /// The stash message, e.g. `WIP on main: abc123 subject`.
    pub message: String,
}

/// One display-only commit row in a status commit-list section.
///
/// The identity is the full commit object ID, never the row position, so a
/// refresh that inserts or drops commits keeps every surviving row stable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusCommit {
    /// Full object ID; the stable node identity.
    pub oid: String,
    /// Abbreviated commit hash as displayed.
    pub short: String,
    /// Subject line of the commit.
    pub subject: String,
}

/// Abbreviated-commit summary of one status header ref (`Head:`, `Merge:`,
/// `Push:`): the ref name as displayed, the full commit it resolves to, and
/// the abbreviated hash plus subject Git reports for that commit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RefSummary {
    /// Ref name as displayed, e.g. `main` or `origin/main`.
    pub name: String,
    /// Full commit object ID the ref resolves to.
    pub oid: String,
    /// Abbreviated commit hash as displayed.
    pub short: String,
    /// Subject line of the commit.
    pub subject: String,
}

/// One Git ref with the commit it points at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RefEntry {
    /// Full ref name, e.g. `refs/heads/main`.
    pub full_name: String,
    /// Short display name, e.g. `main` or `origin/main`.
    pub name: String,
    /// Object ID of the commit the ref points at.
    pub oid: String,
}

/// One commit that touched a file's line range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineHistoryEntry {
    /// Object ID of the commit that touched the range.
    pub oid: String,
    /// Subject line of the commit.
    pub subject: String,
}

/// One annotated line from `git blame`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlameLine {
    /// Object ID of the commit blamed for the line.
    pub oid: String,
    /// Author display name.
    pub author: String,
    /// Author date as `YYYY-MM-DD`.
    pub date: String,
    /// Subject line of the blamed commit.
    pub summary: String,
    /// The file line's content, without its trailing newline.
    pub content: String,
}

/// One HEAD reflog entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReflogEntry {
    /// Object ID of the commit the entry records.
    pub oid: String,
    /// Reflog selector, e.g. `HEAD@{0}`; a display label, not an identity.
    pub selector: String,
    /// Subject of the operation the reflog entry records.
    pub subject: String,
}

/// One `git cherry` entry: a commit `head` has that may lack an upstream copy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CherryEntry {
    /// Full object ID of the commit.
    pub oid: String,
    /// Subject line of the commit.
    pub subject: String,
    /// Whether an equivalent patch is already upstream (`-`); `false` is `+`.
    pub patch_equivalent: bool,
}

/// Repository status: branch plus the staged and unstaged file lists.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub repo_path: String,
    pub branch: String,
    /// Commit `HEAD` points at; absent in a repository with no commits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    /// Full ref name the unpushed commits are compared against: the resolved
    /// push destination when it exists, else the upstream; absent when neither
    /// resolves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ahead: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub behind: Option<u32>,
    /// Abbreviated HEAD summary backing the `Head:` line; absent when `head`
    /// is absent or its commit no longer resolves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_summary: Option<RefSummary>,
    /// Abbreviated upstream summary backing the `Merge:` line; absent when
    /// no upstream is configured or it no longer resolves.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub merge: Option<RefSummary>,
    /// Abbreviated push-destination summary backing the `Push:` line; absent
    /// when no push destination resolves to a commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub push: Option<RefSummary>,
    /// Abbreviated tag summary backing the `Tag:` line; absent when no tag
    /// points at `HEAD`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tag: Option<RefSummary>,
    pub staged: Vec<FileEntry>,
    pub unstaged: Vec<FileEntry>,
    /// Files Git does not track yet; they have no hunks.
    pub untracked: Vec<FileEntry>,
    /// Stash entries, oldest last as `git stash list` reports them.
    #[serde(default)]
    pub stashes: Vec<StashEntry>,
    /// Commits `HEAD` has that its `baseline` lacks, newest first; empty when
    /// there is no baseline, no commit or a detached HEAD.
    #[serde(default)]
    pub unpushed: Vec<StatusCommit>,
    /// Commits the push destination (`baseline`) has that the upstream lacks,
    /// newest first; empty when no push destination differs from the upstream.
    #[serde(default)]
    pub pushed: Vec<StatusCommit>,
    /// Commits the upstream has that the push destination (`baseline`) lacks,
    /// newest first; empty when no push destination differs from the upstream.
    #[serde(default)]
    pub unpulled: Vec<StatusCommit>,
    /// A short recent-commit list for `HEAD`, newest first; empty in a
    /// repository with no commits.
    #[serde(default)]
    pub recent: Vec<StatusCommit>,
}

impl Status {
    /// Whether this listing reports an unresolved conflict, derived from the
    /// porcelain `u` records the parser surfaced as `U` entries.
    pub fn has_conflicts(&self) -> bool {
        self.unstaged.iter().any(|file| file.status == "U")
    }
}

/// Git operation state relevant to an in-progress rebase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RebaseState {
    /// Whether Git has stopped for unresolved conflicts.
    pub conflicted: bool,
}

/// Git operation state relevant to an in-progress merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MergeState {
    /// Whether Git has stopped for unresolved conflicts.
    pub conflicted: bool,
}

/// Git operation state relevant to an in-progress cherry-pick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CherryPickState {
    /// Whether Git has stopped for unresolved conflicts.
    pub conflicted: bool,
}

/// Git operation state relevant to an in-progress revert.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RevertState {
    /// Whether Git has stopped for unresolved conflicts.
    pub conflicted: bool,
}

/// Git operation state relevant to an in-progress `git am` apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AmState {
    /// Whether Git has stopped for unresolved conflicts.
    pub conflicted: bool,
}

/// Git workflow state relevant to an active `git bisect`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BisectState {
    /// Whether the worktree has unresolved conflicts.
    pub conflicted: bool,
}

/// The paused Git operation that owns the worktree and its conflict state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictState {
    /// A paused rebase owns the worktree.
    Rebase(RebaseState),
    /// A paused merge owns the worktree.
    Merge(MergeState),
    /// A paused cherry-pick owns the worktree.
    CherryPick(CherryPickState),
    /// A paused revert owns the worktree.
    Revert(RevertState),
    /// A paused `git am` apply owns the worktree.
    Am(AmState),
}

/// Outcome of one Git operation run through the shared conflict seam.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NetworkOutcome {
    /// Git completed without leaving a conflicted result.
    Clean,
    /// Git refused the operation before it changed the worktree. The value
    /// keeps the user-facing summary and hint of the existing error shape.
    Refused(UserError),
    /// Git stopped with conflicts the worktree must resolve; the state comes
    /// from the paused-operation detector for whichever operation owns the worktree.
    Conflicted(ConflictState),
}

/// Explain a refused operation in the same shape as other Git errors.
///
/// A Git command failure keeps [`crate::errors::map_git_failure`]'s summary,
/// detail and command. A boundary refusal is a plain error whose message is
/// the summary. Refusals always gain `hint` because the caller has no other
/// advice to offer. A mapping-level process-log hint is the fallback for
/// unmapped Git failures, so a network refusal replaces it with its own.
fn operation_refusal(error: Error, hint: &str) -> UserError {
    let mut user = match error.user_error() {
        Some(user) => user,
        None => UserError {
            summary: error.message,
            hint: None,
            detail: None,
            command: None,
        },
    };
    if user.hint.is_none()
        || user
            .hint
            .as_deref()
            .is_some_and(|hint| hint.contains("open.process-log"))
    {
        user.hint = Some(hint.to_string());
    }
    user
}

/// Filters and presentation options for a Git log query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
pub struct GitLogOptions {
    /// Maximum commits returned per page.
    pub page_size: usize,
    /// Include Git's graph ordering (the record identities remain full OIDs).
    pub graph: bool,
    /// Include ref decorations.
    pub decorate: bool,
    /// Restrict author name/email.
    pub author: Option<String>,
    /// Restrict commits since this Git date expression.
    pub since: Option<String>,
    /// Restrict commits until this Git date expression.
    pub until: Option<String>,
    /// Include only merge commits.
    pub merges_only: bool,
    /// Exclude merge commits.
    pub no_merges: bool,
    /// Follow only first parents.
    pub first_parent: bool,
    /// Select local branches, local and remote branches, or all refs.
    pub ref_selection: Option<String>,
    /// Restrict commit messages using Git's grep expression.
    pub grep: Option<String>,
    /// Pickaxe string search (-S).
    pub pickaxe: Option<String>,
    /// Pickaxe regex search (-G).
    pub pickaxe_regex: Option<String>,
    /// Restrict changes to these literal paths.
    pub paths: Vec<String>,
    /// Starting revision; defaults to HEAD.
    pub revision: Option<String>,
}

impl Default for GitLogOptions {
    fn default() -> Self {
        Self {
            page_size: 100,
            graph: true,
            decorate: true,
            author: None,
            since: None,
            until: None,
            merges_only: false,
            no_merges: false,
            first_parent: false,
            ref_selection: None,
            grep: None,
            pickaxe: None,
            pickaxe_regex: None,
            paths: Vec::new(),
            revision: None,
        }
    }
}

/// One commit returned by [`GitRepo::log`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitCommit {
    /// Full object ID.
    pub oid: String,
    /// Full parent object IDs.
    pub parents: Vec<String>,
    /// Commit subject.
    pub subject: String,
    /// Author name and email display string.
    pub author: String,
    /// Author date as an ISO-8601 string.
    pub date: String,
    /// Ref decorations, if requested.
    pub decorations: Vec<String>,
    /// Graph connector prefix emitted for this commit, empty when graph mode is off.
    pub graph_prefix: String,
}

/// A page of commits and whether another page exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitLogPage {
    /// Commits in Git's traversal order.
    pub commits: Vec<GitCommit>,
    /// True when at least one further matching commit exists.
    pub has_more: bool,
    /// Connector-only rows emitted by Git in graph mode.
    pub rows: Vec<GitLogRow>,
}

/// Structured detail for one revision.
///
/// The message is the complete commit body, and each file entry is a parsed
/// [`FileDiff`], so views read hunks and lines instead of rendered text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevisionData {
    /// Full commit object ID.
    pub oid: String,
    /// Full parent object IDs, in order.
    pub parents: Vec<String>,
    /// Complete commit message body, not just the subject.
    pub message: String,
    /// Author name and email display string.
    pub author: String,
    /// Author date as an ISO-8601 string.
    pub date: String,
    /// Per-file diffs in Git's order, diffed against the first parent.
    pub files: Vec<FileDiff>,
}

/// A recorded commit, with any diagnostic from cancellation, output or message reading.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitOutcome {
    /// Commit message read back from HEAD, when available.
    pub message: Option<String>,
    /// Non-fatal output or message-read diagnostic.
    pub warning: Option<String>,
}

/// Captured commit operation, independent of menu and prompt lifetime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitOperation {
    /// Create a new commit using validated menu options.
    Create(CommitOptions),
    /// Amend HEAD while editing its message.
    Amend(CommitOptions),
    /// Amend staged changes without editing the message.
    Extend(CommitOptions),
    /// Amend only the message, excluding staged changes from the resulting tree.
    Reword(CommitOptions),
}

/// A captured repository operation ready for deferred execution.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RepositoryOperation {
    /// Run a commit operation through the registered editor bridge.
    Commit(CommitOperation),
    /// Create a typed marker and run Git's autosquash rebase.
    InstantRebase(crate::instant_rebase::InstantRebaseAuthority),
    /// Launch an edited prepared initial rebase through the registered editor bridge.
    PreparedRebase(Box<crate::rebase_plan::PreparedRebase>),
}

/// Result from executing a deferred repository operation.
#[derive(Debug)]
pub enum RepositoryOperationOutcome {
    /// Commit-specific result.
    Commit(CommitOutcome),
    /// Instant autosquash phase result.
    InstantRebase(crate::instant_rebase::InstantRebaseOutcome),
    /// Prepared initial rebase start result; a started Git failure is `Err`.
    PreparedRebase(Result<()>),
}

/// Typed commit action selected from the commit menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitKind {
    /// Create a new commit.
    Create,
    /// Amend HEAD with an editor.
    Amend,
    /// Amend HEAD without an editor.
    Extend,
    /// Edit only HEAD's message.
    Reword,
}

impl CommitOperation {
    /// Render the captured operation as individual Git arguments.
    pub fn argv(&self) -> Vec<String> {
        let (mut args, options) = match self {
            Self::Create(options) => (vec![], options),
            Self::Amend(options) => (vec!["--amend".into()], options),
            Self::Extend(options) => (vec!["--amend".into(), "--no-edit".into()], options),
            Self::Reword(options) => (
                vec!["--amend".into(), "--only".into(), "--allow-empty".into()],
                options,
            ),
        };
        args.extend(options.argv());
        args
    }
}

/// Validated arguments for creating a commit; values are passed as argv entries.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommitOptions {
    /// `git commit --all`.
    pub all: bool,
    /// `git commit --allow-empty`.
    pub allow_empty: bool,
    /// `git commit --verbose`.
    pub verbose: bool,
    /// `git commit --no-verify`.
    pub no_verify: bool,
    /// `git commit --reset-author`.
    pub reset_author: bool,
    /// `git commit --signoff`.
    pub signoff: bool,
    /// Optional explicit author identity.
    pub author: Option<String>,
    /// Optional Git date expression.
    pub date: Option<String>,
    /// Optional signing key (empty means Git's default key).
    pub signing_key: Option<String>,
    /// Optional message to reuse.
    pub reuse_message: Option<String>,
    /// Optional message to re-edit.
    pub reedit_message: Option<String>,
}

impl CommitOptions {
    /// Render trusted values to argv without shell parsing.
    pub fn argv(&self) -> Vec<String> {
        let mut args = Vec::new();
        for (enabled, flag) in [
            (self.all, "--all"),
            (self.allow_empty, "--allow-empty"),
            (self.verbose, "--verbose"),
            (self.no_verify, "--no-verify"),
            (self.reset_author, "--reset-author"),
            (self.signoff, "--signoff"),
        ] {
            if enabled {
                args.push(flag.to_string());
            }
        }
        for (flag, value) in [
            ("--author", self.author.as_deref()),
            ("--date", self.date.as_deref()),
            ("--gpg-sign", self.signing_key.as_deref()),
            ("--reuse-message", self.reuse_message.as_deref()),
            ("--reedit-message", self.reedit_message.as_deref()),
        ] {
            if let Some(value) = value {
                args.push(format!("{flag}={value}"));
            }
        }
        args
    }
}

/// An ordered row in a Git log page's graph output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GitLogRow {
    /// The commit at this row, identified by its full object ID.
    Commit(String),
    /// A connector-only graph row emitted between commits.
    Connector(String),
}

impl Status {
    /// An empty status, used when a path cannot be opened as a repository.
    pub fn empty(repo_path: impl Into<String>) -> Self {
        Self {
            repo_path: repo_path.into(),
            branch: "HEAD".to_string(),
            head: None,
            upstream: None,
            baseline: None,
            ahead: None,
            behind: None,
            head_summary: None,
            merge: None,
            push: None,
            tag: None,
            staged: Vec::new(),
            unstaged: Vec::new(),
            untracked: Vec::new(),
            stashes: Vec::new(),
            unpushed: Vec::new(),
            pushed: Vec::new(),
            unpulled: Vec::new(),
            recent: Vec::new(),
        }
    }
}

/// A failed `git` invocation, kept structured so it can be explained.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitFailure {
    pub exit_code: i32,
    pub stderr: String,
    pub args: Vec<String>,
    pub subcommand: String,
    /// Best-effort compatibility advisory, separate from the original stderr.
    pub warning: Option<String>,
}

impl GitFailure {
    /// Build a failure from a finished Git invocation.
    ///
    /// `exit_code` is negative when the child died without an exit status: it
    /// carries the negated terminating signal, so the failure stays
    /// self-describing instead of collapsing every signal death to `-1`.
    pub fn from_output(args: &[&str], status: std::process::ExitStatus, stderr: &[u8]) -> Self {
        Self {
            exit_code: exit_code_of(status),
            stderr: String::from_utf8_lossy(stderr).trim_end().to_string(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
            subcommand: subcommand_of(args).to_string(),
            warning: None,
        }
    }
}

/// The exit code of a finished child, or the negated signal that killed it.
fn exit_code_of(status: std::process::ExitStatus) -> i32 {
    if let Some(code) = status.code() {
        return code;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(signal) = status.signal() {
            return -signal;
        }
    }
    -1
}

/// The Git subcommand in `args`, skipping global options such as `-c key=value`.
fn subcommand_of<'a>(args: &'a [&'a str]) -> &'a str {
    let mut skip_value = false;
    for arg in args {
        if skip_value {
            skip_value = false;
            continue;
        }
        if *arg == "-c" || *arg == "-C" {
            skip_value = true;
            continue;
        }
        if !arg.starts_with('-') {
            return arg;
        }
    }
    "git"
}

/// The status letter for one side of a porcelain-v2 `XY` pair, if it changed.
fn side_status(flag: Option<u8>) -> Option<String> {
    match flag {
        Some(b'.') | Some(b' ') | None => None,
        Some(flag) => Some((flag as char).to_string()),
    }
}

impl std::fmt::Display for GitFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.stderr.is_empty() {
            // A silent failure would otherwise show nothing after the colon;
            // the exit status is the only clue left. A signal death has no exit
            // status, so name the signal the child died from.
            if self.exit_code < 0 {
                return write!(
                    f,
                    "git {} failed (killed by signal {})",
                    self.args.join(" "),
                    -self.exit_code
                );
            }
            return write!(
                f,
                "git {} failed (exit code {})",
                self.args.join(" "),
                self.exit_code
            );
        }
        write!(f, "git {} failed: {}", self.args.join(" "), self.stderr)
    }
}

/// A Git repository driven through the `git` CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RebaseTodoOwner {
    git_dir: PathBuf,
    metadata: Vec<(String, Vec<u8>)>,
    merge_identity: std::sync::Arc<same_file::Handle>,
}

/// A coherent todo source and owning rebase operation snapshot.
pub(crate) struct RebaseTodoSnapshot {
    pub source: Vec<u8>,
    pub owner: RebaseTodoOwner,
}

/// The unified-diff context size used when configuration does not set one.
pub const DEFAULT_DIFF_CONTEXT: u32 = 3;

/// One entry from `git worktree list --porcelain`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorktreeInfo {
    /// Absolute path of the worktree.
    pub path: PathBuf,
    /// The commit HEAD points at, when the record reports one.
    pub head: Option<String>,
    /// The checked-out branch without its `refs/heads/` prefix, or `None`
    /// when HEAD is detached or the entry is bare.
    pub branch: Option<String>,
    /// Whether this record is a bare repository.
    pub bare: bool,
    /// The lock reason, `Some("")` when locked without one, or `None` when
    /// the worktree is not locked.
    pub locked: Option<String>,
}

/// The working-tree state `git submodule status` reports for one module.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmoduleState {
    /// Checked out at the commit recorded in the superproject.
    Clean,
    /// Checked out at a different commit than the superproject records.
    Modified,
    /// Not checked out; the module directory is empty or absent.
    Uninitialized,
    /// Git reports unresolved merge conflicts in the module.
    Conflicted,
}

impl SubmoduleState {
    /// The stable label the status view and list reader display.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Clean => "clean",
            Self::Modified => "modified",
            Self::Uninitialized => "uninitialized",
            Self::Conflicted => "conflicted",
        }
    }
}

/// One record from `git submodule status`.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct SubmoduleEntry {
    /// Repository-relative path of the module, as Git reports it.
    pub path: String,
    /// Working-tree state of the module.
    pub state: SubmoduleState,
    /// The commit `git submodule status` reports for the module.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
}

/// A Git repository handle, cheap to clone once discovery resolved its identities.
#[derive(Debug, Clone)]
pub struct GitRepo {
    root: PathBuf,
    git_dir: PathBuf,
    common_dir: PathBuf,
    /// Unified-diff context (`-U<n>`) every diff from this handle requests.
    diff_context: u32,
}

/// Exact staged state owned by a prepared instant autosquash operation.
pub(crate) struct InstantRebaseState {
    pub index: String,
    pub staged_patch: String,
}

/// Own and remove one create-new rebase todo lock.
struct RebaseTodoLock {
    path: PathBuf,
    file: std::fs::File,
}

impl Drop for RebaseTodoLock {
    fn drop(&mut self) {
        let _ = &self.file;
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The external executable backing `git absorb`, resolved via `PATH`.
const GIT_ABSORB_EXECUTABLE: &str = "git-absorb";

/// Where to install the optional `git-absorb` dependency from.
pub const GIT_ABSORB_REPOSITORY: &str = "https://github.com/tummychow/git-absorb";

/// The user-facing message when `git-absorb` is not on `PATH`.
pub fn missing_git_absorb_message() -> String {
    format!(
        "This command requires git-absorb, which is not installed or available on PATH. \
         Install it from {GIT_ABSORB_REPOSITORY} and try again."
    )
}

/// Whether `candidate` is an executable regular file (PATH probe only).
fn is_executable(candidate: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        candidate
            .metadata()
            .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
    }
    #[cfg(not(unix))]
    {
        let _ = candidate;
        true
    }
}

impl GitRepo {
    /// Read the note attached to an explicit commit, or `None` when it has no note.
    pub fn note(&self, commit: &str) -> Result<Option<String>> {
        let commit = self.validate_note_target(commit)?;
        let listed = match self.run(&["notes", "list", &commit]) {
            Ok(listed) => listed,
            Err(error)
                if error.git.as_deref().is_some_and(|failure| {
                    failure.args == ["notes", "list", commit.as_str()]
                        && failure.exit_code == 1
                        && failure.stderr == format!("error: no note found for object {commit}.")
                }) =>
            {
                return Ok(None);
            }
            Err(error) => return Err(error),
        };
        if listed.trim().is_empty() {
            return Ok(None);
        }
        self.run(&["notes", "show", &commit]).map(Some)
    }

    /// Add a note to an explicit commit, failing if it already has one.
    pub fn add_note(&self, commit: &str, note: &str) -> Result<()> {
        let commit = self.validate_note_target(commit)?;
        self.command_with_input(&["notes", "add", "-F", "-", &commit], note.as_bytes())?;
        Ok(())
    }

    /// Explicitly replace the note attached to an explicit commit.
    pub fn replace_note(&self, commit: &str, note: &str) -> Result<()> {
        let commit = self.validate_note_target(commit)?;
        self.command_with_input(&["notes", "add", "-f", "-F", "-", &commit], note.as_bytes())?;
        Ok(())
    }

    /// Remove the note attached to an explicit commit.
    pub fn remove_note(&self, commit: &str) -> Result<()> {
        let commit = self.validate_note_target(commit)?;
        self.run(&["notes", "remove", &commit])?;
        Ok(())
    }

    fn validate_note_target(&self, target: &str) -> Result<String> {
        Self::reject_option_like("commit", target)?;
        self.run(&[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{}^{{commit}}", target.trim()),
        ])
        .map(|commit| commit.trim().to_string())
    }

    /// Detect an active merge/apply rebase in this worktree, including conflict state.
    pub fn rebase_state(&self) -> Result<Option<RebaseState>> {
        if !self.rebase_in_progress() {
            return Ok(None);
        }
        let status = self.run(&["status", "--porcelain"])?;
        let conflicted = status.lines().any(|line| {
            matches!(
                line.get(..2),
                Some("UU" | "AA" | "DD" | "AU" | "UA" | "DU" | "UD")
            )
        });
        Ok(Some(RebaseState { conflicted }))
    }

    /// Detect the paused sequencer operation from a render-time status listing.
    ///
    /// The rebase directories are inspected on disk; every owner takes its
    /// conflict state from the parsed porcelain `u` records of `status`, so one
    /// listing serves the whole detector.
    pub fn paused_state_from_status(&self, status: &Status) -> Result<Option<ConflictState>> {
        let conflicted = status.has_conflicts();
        if self.rebase_in_progress() {
            return Ok(Some(ConflictState::Rebase(RebaseState { conflicted })));
        }
        if self.git_dir.join("MERGE_HEAD").exists() {
            return Ok(Some(ConflictState::Merge(MergeState { conflicted })));
        }
        if self.git_dir.join("CHERRY_PICK_HEAD").exists() {
            return Ok(Some(ConflictState::CherryPick(CherryPickState {
                conflicted,
            })));
        }
        if self.git_dir.join("REVERT_HEAD").exists() {
            return Ok(Some(ConflictState::Revert(RevertState { conflicted })));
        }
        if self.am_in_progress() {
            return Ok(Some(ConflictState::Am(AmState { conflicted })));
        }
        Ok(None)
    }

    /// Detect an active merge in this worktree, including conflict state.
    ///
    /// A merge leaves `MERGE_HEAD` in the Git directory until it completes or
    /// is aborted; unresolved index entries are the shared conflict signal.
    pub fn merge_state(&self) -> Result<Option<MergeState>> {
        if !self.git_dir.join("MERGE_HEAD").exists() {
            return Ok(None);
        }
        Ok(Some(MergeState {
            conflicted: self.has_unmerged_paths()?,
        }))
    }

    /// Detect an active cherry-pick in this worktree, including conflict state.
    ///
    /// A paused cherry-pick leaves `CHERRY_PICK_HEAD` in the Git directory
    /// until it completes or is aborted.
    pub fn cherry_pick_state(&self) -> Result<Option<CherryPickState>> {
        if !self.git_dir.join("CHERRY_PICK_HEAD").exists() {
            return Ok(None);
        }
        Ok(Some(CherryPickState {
            conflicted: self.has_unmerged_paths()?,
        }))
    }

    /// Detect an active revert in this worktree, including conflict state.
    ///
    /// A paused revert leaves `REVERT_HEAD` in the Git directory until it
    /// completes or is aborted.
    pub fn revert_state(&self) -> Result<Option<RevertState>> {
        if !self.git_dir.join("REVERT_HEAD").exists() {
            return Ok(None);
        }
        Ok(Some(RevertState {
            conflicted: self.has_unmerged_paths()?,
        }))
    }

    /// Detect an active `git am` apply in this worktree, including conflict state.
    ///
    /// The am backend owns the worktree through `rebase-apply` without the
    /// `rebasing` file that marks an apply-backend rebase.
    pub fn am_state(&self) -> Result<Option<AmState>> {
        if !self.am_in_progress() {
            return Ok(None);
        }
        Ok(Some(AmState {
            conflicted: self.has_unmerged_paths()?,
        }))
    }

    /// Whether a `git am` apply currently owns this worktree.
    fn am_in_progress(&self) -> bool {
        let apply_dir = self.git_dir.join("rebase-apply");
        apply_dir.is_dir() && !apply_dir.join("rebasing").exists()
    }

    /// Detect an active `git bisect` workflow in this worktree.
    ///
    /// Bisect is a persistent workflow mode rather than a paused operation:
    /// it leaves `BISECT_LOG` in the Git directory until `git bisect reset`.
    pub fn bisect_state(&self) -> Result<Option<BisectState>> {
        if !self.bisect_in_progress() {
            return Ok(None);
        }
        Ok(Some(BisectState {
            conflicted: self.has_unmerged_paths()?,
        }))
    }

    /// Detect an active `git bisect` workflow from a render-time status listing.
    ///
    /// The marker is inspected on disk; the conflict flag comes from the parsed
    /// porcelain records so one listing serves the detector.
    pub fn bisect_state_from_status(&self, status: &Status) -> Result<Option<BisectState>> {
        if !self.bisect_in_progress() {
            return Ok(None);
        }
        Ok(Some(BisectState {
            conflicted: status.has_conflicts(),
        }))
    }

    /// Whether a `git bisect` workflow currently owns this worktree.
    fn bisect_in_progress(&self) -> bool {
        self.git_dir.join("BISECT_LOG").exists()
    }

    /// The paused rebase, merge, cherry-pick, revert or `git am` apply that
    /// owns this worktree.
    ///
    /// Git leaves at most one of these markers behind, so the detectors are
    /// tried in a fixed order and the first owner wins.
    pub fn paused_state(&self) -> Result<Option<ConflictState>> {
        if let Some(state) = self.rebase_state()? {
            return Ok(Some(ConflictState::Rebase(state)));
        }
        if let Some(state) = self.merge_state()? {
            return Ok(Some(ConflictState::Merge(state)));
        }
        if let Some(state) = self.cherry_pick_state()? {
            return Ok(Some(ConflictState::CherryPick(state)));
        }
        if let Some(state) = self.revert_state()? {
            return Ok(Some(ConflictState::Revert(state)));
        }
        if let Some(state) = self.am_state()? {
            return Ok(Some(ConflictState::Am(state)));
        }
        Ok(None)
    }

    /// Whether a merge- or apply-backend rebase currently owns this worktree.
    fn rebase_in_progress(&self) -> bool {
        let merge = self.git_dir.join("rebase-merge").is_dir();
        let apply_dir = self.git_dir.join("rebase-apply");
        let apply = apply_dir.is_dir()
            && (apply_dir.join("rebasing").exists() || apply_dir.join("applying").exists())
            && apply_dir.join("rebasing").exists();
        merge || apply
    }

    /// Continue an active rebase without opening an editor for its unchanged message.
    pub fn rebase_continue(&self) -> Result<()> {
        self.rebase_operation("--continue", true)
    }

    /// Skip the current commit in an active rebase.
    pub fn rebase_skip(&self) -> Result<()> {
        self.rebase_operation("--skip", false)
    }

    /// Abort an active rebase.
    pub fn rebase_abort(&self) -> Result<()> {
        self.rebase_operation("--abort", false)
    }

    /// Merge `target` into the current branch without opening an editor.
    ///
    /// The caller runs this through [`Self::merge_operation`], which classifies
    /// a refusal or conflicted result. `target` cannot begin with `-`, so it
    /// never selects a different Git option.
    pub fn merge(&self, target: &str) -> Result<()> {
        Self::reject_option_like("merge target", target)?;
        self.run(&["merge", "--no-edit", target]).map(|_| ())
    }

    /// Abort an active merge, restoring the pre-merge HEAD and worktree.
    pub fn merge_abort(&self) -> Result<()> {
        self.run(&["merge", "--abort"]).map(|_| ())
    }

    /// Run `git absorb` against this repository using the optional external
    /// `git-absorb` executable; `and_rebase` adds `--and-rebase`.
    ///
    /// The `git-absorb` dependency is probed on `PATH` at invoke time only, so
    /// a missing executable never affects startup or unrelated operations.
    pub fn absorb(&self, and_rebase: bool) -> Result<()> {
        if !Self::git_absorb_available() {
            return Err(Error::new(missing_git_absorb_message()));
        }
        if and_rebase {
            self.run(&["absorb", "--and-rebase"])?;
        } else {
            self.run(&["absorb"])?;
        }
        Ok(())
    }

    /// Whether a `git-absorb` executable resolves on `PATH` right now.
    ///
    /// This only probes executability; it never installs, downloads or runs
    /// anything.
    pub fn git_absorb_available() -> bool {
        let Some(path) = std::env::var_os("PATH") else {
            return false;
        };
        std::env::split_paths(&path).any(|dir| {
            let candidate = dir.join(GIT_ABSORB_EXECUTABLE);
            candidate.is_file() && is_executable(&candidate)
        })
    }

    fn rebase_operation(&self, operation: &str, noninteractive: bool) -> Result<()> {
        if self.rebase_state()?.is_none() {
            return Err(Error::new("No rebase operation is in progress."));
        }
        let args = ["rebase", operation];
        if noninteractive {
            Self::command_in_with_env(&self.root, &args, &[("GIT_EDITOR", "true")])?;
        } else {
            self.run(&args)?;
        }
        Ok(())
    }

    /// Validate a branch name at the Git boundary without changing repository state.
    pub fn validate_branch_name(&self, name: &str) -> Result<String> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::new("A branch name is required."));
        }
        self.run(&["check-ref-format", "--branch", name])?;
        Ok(name.to_owned())
    }

    /// Name of the branch HEAD points at, or `None` when HEAD is detached.
    pub fn current_branch(&self) -> Option<String> {
        self.run(&["symbolic-ref", "--short", "--quiet", "HEAD"])
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    }

    /// Whether `name` is an existing local branch.
    pub fn is_local_branch(&self, name: &str) -> bool {
        if Self::reject_option_like("branch name", name).is_err() || name.is_empty() {
            return false;
        }
        self.run(&[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{name}"),
        ])
        .is_ok()
    }

    /// Whether `name` is an existing remote-tracking ref such as `origin/main`.
    pub fn is_remote_ref(&self, name: &str) -> bool {
        let name = name.trim();
        if name.is_empty() || name.starts_with('-') {
            return false;
        }
        self.run(&[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/remotes/{name}"),
        ])
        .is_ok()
    }

    /// Every local branch name, independent of same-named tags: Git's short
    /// refname becomes `heads/<name>` when ambiguous, so the full ref is read
    /// and the fixed prefix stripped instead.
    pub fn local_branch_names(&self) -> Result<Vec<String>> {
        let output = self.run(&["for-each-ref", "--format=%(refname)", "refs/heads"])?;
        Ok(output
            .lines()
            .map(str::trim)
            .filter_map(|line| line.strip_prefix("refs/heads/"))
            .map(str::to_string)
            .collect())
    }

    /// Every tag name, independent of same-named branches: Git's short
    /// refname becomes `tags/<name>` when ambiguous, so the full ref is read
    /// and the fixed prefix stripped instead.
    pub fn tag_names(&self) -> Result<Vec<String>> {
        let output = self.run(&["for-each-ref", "--format=%(refname)", "refs/tags"])?;
        Ok(output
            .lines()
            .map(str::trim)
            .filter_map(|line| line.strip_prefix("refs/tags/"))
            .map(str::to_string)
            .collect())
    }

    /// Every worktree attached to this repository, main worktree first.
    ///
    /// Parses `git worktree list --porcelain`. A path is the rest of the
    /// `worktree` line (Git does not split it on spaces) and a C-quoted path
    /// is unescaped. Bare and detached records legitimately omit `branch`,
    /// and `locked` may have no reason.
    pub fn list_worktrees(&self) -> Result<Vec<WorktreeInfo>> {
        let output = self.run(&["worktree", "list", "--porcelain"])?;
        Ok(parse_worktree_porcelain(&output))
    }

    /// Every configured submodule and its working-tree state.
    ///
    /// Reads `git submodule status` only: it initializes and updates nothing,
    /// and takes no index lock, so a display read cannot mutate the repository.
    pub fn submodule_list(&self) -> Result<Vec<SubmoduleEntry>> {
        let output = self.run(&["--no-optional-locks", "submodule", "status"])?;
        Ok(parse_submodule_status(&output))
    }

    /// One configured submodule's state, identified by its repository-relative path.
    ///
    /// The path is validated at the boundary before it selects a record, so a
    /// caller can never turn the lookup into a different Git operation.
    pub fn submodule_status(&self, path: &str) -> Result<Option<SubmoduleEntry>> {
        Self::validate_submodule_path(path)?;
        Ok(self
            .submodule_list()?
            .into_iter()
            .find(|entry| entry.path == path))
    }

    /// Update one submodule to the commit the superproject records, forwarding
    /// `switches` such as `--init` and `--recursive` as Git arguments.
    ///
    /// The path is validated before the update starts; a Git failure is a
    /// refusal unless it left a paused conflict, which the shared seam reports
    /// as [`NetworkOutcome::Conflicted`].
    pub fn submodule_update(&self, path: &str, switches: &[&str]) -> Result<NetworkOutcome> {
        self.submodule_operation(
            path,
            "Check the submodule path with `git submodule status`, then try again.",
            || {
                let mut args = vec!["submodule", "update"];
                args.extend_from_slice(switches);
                args.extend_from_slice(&["--", path]);
                self.run(&args).map(|_| ())
            },
        )
    }

    /// Initialize and update one submodule through `git submodule update --init`,
    /// forwarding `switches` as Git arguments.
    ///
    /// The path is validated before the update starts; a Git failure is a
    /// refusal unless it left a paused conflict.
    pub fn submodule_populate(&self, path: &str, switches: &[&str]) -> Result<NetworkOutcome> {
        self.submodule_operation(
            path,
            "Check the submodule path with `git submodule status`, then try again.",
            || {
                let mut args = vec!["submodule", "update", "--init"];
                args.extend_from_slice(switches);
                args.extend_from_slice(&["--", path]);
                self.run(&args).map(|_| ())
            },
        )
    }

    /// Synchronize one submodule's configured URL, forwarding `switches` such as
    /// `--recursive` as Git arguments.
    ///
    /// The path is validated before the sync starts; a Git failure is a refusal
    /// unless it left a paused conflict.
    pub fn submodule_sync(&self, path: &str, switches: &[&str]) -> Result<NetworkOutcome> {
        self.submodule_operation(
            path,
            "Check the submodule path with `git submodule status`, then try again.",
            || {
                let mut args = vec!["submodule", "sync"];
                args.extend_from_slice(switches);
                args.extend_from_slice(&["--", path]);
                self.run(&args).map(|_| ())
            },
        )
    }

    /// Fetch in every populated submodule through `git submodule foreach`.
    ///
    /// `switches` such as `--recursive` are forwarded to the `foreach` step; the
    /// fetch carries no path because `foreach` visits every module.
    pub fn submodule_fetch(&self, switches: &[&str]) -> Result<NetworkOutcome> {
        self.classify_operation(
            || {
                let mut args = vec!["submodule", "foreach"];
                args.extend_from_slice(switches);
                args.extend_from_slice(&["git", "fetch"]);
                self.run(&args).map(|_| ())
            },
            "Check the submodule configuration with `git submodule status`, then try again.",
        )
    }

    /// Add the repository at `url` as a submodule at `path`, forwarding
    /// `switches` such as `--force` as Git arguments.
    ///
    /// `url` and `path` are validated before `git submodule add` starts, so an
    /// option-like or escaping value is a readable refusal instead of a
    /// different Git operation. A Git failure, such as an unreachable URL or an
    /// occupied path, is a refusal carrying a hint.
    pub fn submodule_add(
        &self,
        url: &str,
        path: &str,
        switches: &[&str],
    ) -> Result<NetworkOutcome> {
        if let Err(error) = Self::validate_submodule_url(url) {
            return Ok(NetworkOutcome::Refused(operation_refusal(
                error,
                "Check the submodule URL, then try again.",
            )));
        }
        if let Err(error) = Self::validate_submodule_path(path) {
            return Ok(NetworkOutcome::Refused(operation_refusal(
                error,
                "Check the submodule path, then try again.",
            )));
        }
        self.classify_operation(
            || {
                let mut args = vec!["submodule", "add"];
                args.extend_from_slice(switches);
                args.extend_from_slice(&["--", url, path]);
                self.run(&args).map(|_| ())
            },
            "Check the submodule URL and path, then try again.",
        )
    }

    /// Register the configured submodule at `path` in `.git/config` through
    /// `git submodule init`.
    ///
    /// The path is validated at the boundary so an option-like value cannot
    /// select a different Git operation.
    pub fn submodule_register(&self, path: &str) -> Result<()> {
        Self::validate_submodule_path(path)?;
        self.run(&["submodule", "init", "--", path]).map(|_| ())
    }

    /// Deinitialize the submodule at `path`, removing its worktree through
    /// `git submodule deinit`; `force` discards local modifications.
    ///
    /// The path is validated before the deinit starts; a Git failure is a
    /// refusal unless it left a paused conflict.
    pub fn submodule_unpopulate(&self, path: &str, force: bool) -> Result<NetworkOutcome> {
        self.submodule_operation(
            path,
            "Check the submodule path with `git submodule status`, then try again.",
            || {
                let mut args = vec!["submodule", "deinit"];
                if force {
                    args.push("--force");
                }
                args.extend_from_slice(&["--", path]);
                self.run(&args).map(|_| ())
            },
        )
    }

    /// Remove the submodule at `path` from the worktree, index and `.gitmodules`
    /// through `git rm`.
    ///
    /// The removal is forced once the caller has confirmed or selected `--force`;
    /// the path is validated first, and a Git failure is a refusal unless it
    /// left a paused conflict.
    pub fn submodule_remove(&self, path: &str) -> Result<NetworkOutcome> {
        self.submodule_operation(
            path,
            "Check the submodule path with `git submodule status`, then try again.",
            || self.run(&["rm", "--force", "--", path]).map(|_| ()),
        )
    }

    /// Run one path-targeted submodule operation through the shared conflict seam.
    ///
    /// `path` is validated before `operation` runs, so option-like, absolute or
    /// escaping input is a readable refusal instead of a different Git operation.
    fn submodule_operation<F>(
        &self,
        path: &str,
        refusal_hint: &str,
        operation: F,
    ) -> Result<NetworkOutcome>
    where
        F: FnOnce() -> Result<()>,
    {
        if let Err(error) = Self::validate_submodule_path(path) {
            return Ok(NetworkOutcome::Refused(operation_refusal(
                error,
                refusal_hint,
            )));
        }
        self.classify_operation(operation, refusal_hint)
    }

    /// Validate a submodule URL at the boundary: non-empty and not option-like.
    fn validate_submodule_url(url: &str) -> Result<()> {
        Self::reject_option_like("submodule URL", url)?;
        if url.trim().is_empty() {
            return Err(Error::new("invalid submodule URL: enter a non-empty URL"));
        }
        Ok(())
    }

    /// Validate a submodule path at the boundary: non-empty, relative, without
    /// parent traversal, and not option-like.
    fn validate_submodule_path(path: &str) -> Result<()> {
        Self::reject_option_like("submodule path", path)?;
        let candidate = Path::new(path);
        if path.is_empty()
            || candidate.is_absolute()
            || candidate
                .components()
                .any(|component| matches!(component, std::path::Component::ParentDir))
        {
            return Err(Error::new(format!("invalid submodule path: {path}")));
        }
        Ok(())
    }

    /// Create branch `new` at `startpoint` without switching to it.
    ///
    /// A startpoint that names a local branch becomes the new branch's
    /// upstream via explicit tracking; any other startpoint creates the branch
    /// at that revision. Neither answer can select a different `git branch`
    /// operation: the new name is validated and an option-like startpoint is
    /// refused here.
    pub fn create_branch_at(&self, new: &str, startpoint: &str) -> Result<()> {
        let new = self.validate_branch_name(new)?;
        Self::reject_option_like("start point", startpoint)?;
        if self.is_local_branch(startpoint) {
            return self.create_tracking_branch(&new, startpoint);
        }
        self.run(&["branch", new.as_str(), "--", startpoint])
            .map(|_| ())
    }

    /// Create branch `new` at `startpoint` and switch to it.
    ///
    /// A local-branch startpoint becomes the new branch's upstream, matching
    /// [`Self::create_branch_at`]. The ref creation and worktree switch happen
    /// in one `git switch`, so a checkout Git refuses (for example because it
    /// would overwrite local changes) leaves no new ref behind.
    pub fn create_and_checkout_branch(&self, new: &str, startpoint: &str) -> Result<()> {
        let new = self.validate_branch_name(new)?;
        Self::reject_option_like("start point", startpoint)?;
        if self.is_local_branch(startpoint) {
            return self
                .run(&["switch", "-c", new.as_str(), "--track", startpoint])
                .map(|_| ());
        }
        self.run(&["switch", "-c", new.as_str(), startpoint])
            .map(|_| ())
    }

    /// Create branch `new` at `startpoint`, setting `startpoint` as its
    /// upstream.
    ///
    /// Both answers are guarded here: the new name is validated and a
    /// startpoint Git would parse as an option is refused, so an answer can
    /// never select a different `git branch` operation.
    pub fn create_tracking_branch(&self, new: &str, startpoint: &str) -> Result<()> {
        let new = self.validate_branch_name(new)?;
        Self::reject_option_like("start point", startpoint)?;
        self.run(&["branch", "--track", new.as_str(), "--", startpoint])
            .map(|_| ())
    }

    /// Switch the worktree to `name` without changing the checked-out commit.
    ///
    /// Uses `git switch` rather than `git checkout`, so the validated branch
    /// name can never be read as a path.
    pub fn checkout_branch(&self, name: &str) -> Result<()> {
        let name = self.validate_branch_name(name)?;
        self.run(&["switch", name.as_str()]).map(|_| ())
    }

    /// Check out `revision` with a detached HEAD at its commit.
    ///
    /// The revision is resolved to a commit first, so a name that only points
    /// at a tree or blob is refused, and an option-like answer is refused here.
    pub fn checkout_detached(&self, revision: &str) -> Result<()> {
        Self::reject_option_like("revision", revision)?;
        let commit = self.resolve_commit(revision)?;
        self.run(&["switch", "--detach", commit.as_str()])
            .map(|_| ())
    }

    /// Create a local branch tracking `remote_ref` and switch to it.
    ///
    /// The intended local name is the remote-tracking ref without its
    /// configured remote prefix. An existing local branch is never moved or
    /// reset: the operation is refused before any ref changes. Git creates the
    /// branch and updates the worktree in one checkout, so a refused checkout
    /// never force-deletes a ref another actor could own.
    pub fn checkout_remote_ref(&self, remote_ref: &str) -> Result<String> {
        Self::reject_option_like("remote ref", remote_ref)?;
        if !self.is_remote_ref(remote_ref) {
            return Err(Error::new(format!(
                "{remote_ref} is not a remote-tracking ref."
            )));
        }
        let local = self.local_name_for_remote_ref(remote_ref).ok_or_else(|| {
            Error::new(format!(
                "Cannot derive a local branch name from {remote_ref}."
            ))
        })?;
        let local = self.validate_branch_name(&local)?;
        if self.is_local_branch(&local) {
            return Err(Error::new(format!(
                "A local branch {local} already exists; use local branch checkout to switch to it."
            )));
        }
        self.run(&["switch", "-c", local.as_str(), "--track", remote_ref])?;
        Ok(local)
    }

    /// Local branch name implied by `remote_ref`, using the longest configured
    /// remote prefix so remote names containing slashes still resolve.
    fn local_name_for_remote_ref(&self, remote_ref: &str) -> Option<String> {
        let remote = self
            .remote_names()
            .ok()?
            .into_iter()
            .filter(|remote| {
                remote_ref
                    .strip_prefix(remote)
                    .is_some_and(|rest| rest.starts_with('/') && rest.len() > 1)
            })
            .max_by_key(String::len)?;
        Some(remote_ref[remote.len() + 1..].to_string())
    }

    /// Full ref name of the configured upstream of `branch`, or `None` when it
    /// has no upstream.
    pub fn upstream_ref(&self, branch: &str) -> Option<String> {
        let branch = self.validate_branch_name(branch).ok()?;
        let spec = format!("{branch}@{{upstream}}");
        self.run(&["rev-parse", "--symbolic-full-name", &spec])
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    }

    /// Abbreviate `oid` the way Git displays it in header lines.
    fn abbrev_oid(&self, oid: &str) -> Result<String> {
        self.run(&["rev-parse", "--short", oid])
            .map(|short| short.trim().to_owned())
    }

    /// Summarize `rev` for display as `name`, or `None` when it resolves to
    /// no commit. Callers omit the header line instead of showing a stale ref.
    fn ref_summary(&self, name: &str, rev: &str) -> Option<RefSummary> {
        let oid = self
            .run(&[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{rev}^{{commit}}"),
            ])
            .ok()?
            .trim()
            .to_owned();
        if oid.is_empty() {
            return None;
        }
        let short = self.abbrev_oid(&oid).ok()?;
        let subject = self.commit_subject(&oid).ok()?;
        Some(RefSummary {
            name: name.to_owned(),
            oid,
            short,
            subject,
        })
    }

    /// Abbreviated summary of the tag `HEAD` points at, or `None` when no tag
    /// points at it. A tag name is peeled to its commit through
    /// [`Self::ref_summary`], so an annotated tag resolves from its tag object.
    fn head_tag_summary(&self) -> Option<RefSummary> {
        let tags = self.run(&["tag", "--points-at", "HEAD"]).ok()?;
        let name = tags.lines().map(str::trim).find(|name| !name.is_empty())?;
        self.ref_summary(name, name)
    }

    /// Push-destination ref display name for `branch`, or `None` when Git
    /// defines no implicit push destination.
    ///
    /// Precedence (from `git help config`): `branch.<name>.pushRemote`, else
    /// `remote.pushDefault`, else `branch.<name>.remote` (the merge remote Git
    /// pushes to when nothing overrides it). `push.default = upstream` pushes
    /// the configured upstream instead of the same-named branch, and
    /// `push.default = nothing` disables the implicit destination entirely.
    fn resolve_push_ref(&self, branch: &str, upstream: Option<&str>) -> Result<Option<String>> {
        match self.push_default()? {
            Some(PushDefault::Nothing) => return Ok(None),
            Some(PushDefault::Upstream) => {
                if let Some(upstream) = upstream {
                    return Ok(Some(upstream.to_owned()));
                }
            }
            Some(PushDefault::Current)
            | Some(PushDefault::Simple)
            | Some(PushDefault::Matching)
            | None => {}
        }
        let remote = self
            .branch_push_remote(branch)?
            .or(self.remote_push_default()?)
            .or(self.branch_remote(branch)?);
        Ok(remote.map(|remote| format!("{remote}/{branch}")))
    }

    /// Fill the `Head:`/`Merge:`/`Push:`/`Tag:` summaries and the unpushed
    /// baseline of a freshly parsed status. Resolution is best-effort: anything
    /// unconfigured or
    /// unresolvable stays `None` so the header omits the line instead of
    /// showing a stale or invented ref. A detached HEAD has no branch config
    /// to resolve from, so both remote lines are skipped outright, but a tag
    /// still points at its commit.
    fn resolve_header_refs(&self, status: &mut Status) {
        if status.head.is_some() {
            status.tag = self.head_tag_summary();
        }
        if status.branch == "HEAD" {
            if let Some(head) = status.head.clone() {
                status.head_summary = self.ref_summary("HEAD", &head);
            }
            return;
        }
        if let Some(head) = status.head.clone() {
            status.head_summary = self.ref_summary(&status.branch, &head);
        }
        if let Some(upstream) = status.upstream.clone() {
            status.merge = self.ref_summary(&upstream, &upstream);
        }
        let push = self
            .resolve_push_ref(&status.branch, status.upstream.as_deref())
            .ok()
            .flatten();
        status.push = push
            .as_deref()
            .and_then(|name| self.ref_summary(name, name));
        // The baseline is the push destination Git would push to, falling back
        // to the upstream when Git defines no push destination or its
        // remote-tracking ref does not exist locally. Resolution is a
        // read-only `rev-parse`/config probe; it never fetches.
        status.baseline = match &status.push {
            Some(push) => Some(push.name.clone()),
            None => status.upstream.clone(),
        };
    }

    /// Number of recent commits the status view lists.
    const RECENT_LIMIT: usize = 10;

    /// Number of pushed commits the status view lists.
    const PUSHED_LIMIT: usize = 20;

    /// Number of unpulled commits the status view lists.
    const UNPULLED_LIMIT: usize = 20;

    /// Fill the display-only commit lists of a freshly parsed status.
    ///
    /// These are best-effort reads: the unpushed list needs a branch with a
    /// baseline, the pushed and unpulled lists need a push destination that
    /// differs from the upstream, and the recent list needs a commit, so an
    /// unborn, detached or untracked repository simply keeps the empty list its
    /// section labels.
    fn read_commit_sections(&self, status: &mut Status) {
        if status.head.is_some() && status.branch != "HEAD" {
            if let Some(baseline) = &status.baseline {
                status.unpushed = self
                    .commit_rows(&format!("{baseline}..HEAD"), None)
                    .unwrap_or_default();
                // Pushed commits are the push destination's commits the
                // upstream lacks, and unpulled commits are the upstream's
                // commits the push destination lacks. Equal refs share every
                // commit, so both sections stay empty.
                if let Some(upstream) = &status.upstream {
                    if upstream != baseline {
                        status.pushed = self
                            .commit_rows(
                                &format!("{upstream}..{baseline}"),
                                Some(Self::PUSHED_LIMIT),
                            )
                            .unwrap_or_default();
                        status.unpulled = self
                            .commit_rows(
                                &format!("{baseline}..{upstream}"),
                                Some(Self::UNPULLED_LIMIT),
                            )
                            .unwrap_or_default();
                    }
                }
            }
        }
        if status.head.is_some() {
            status.recent = self
                .commit_rows("HEAD", Some(Self::RECENT_LIMIT))
                .unwrap_or_default();
        }
    }

    /// Read abbreviated commit rows for `revision`, newest first.
    fn commit_rows(&self, revision: &str, limit: Option<usize>) -> Result<Vec<StatusCommit>> {
        let mut args: Vec<String> = vec![
            "log".to_string(),
            "--no-color".to_string(),
            "--format=%h%x00%H%x00%s".to_string(),
        ];
        if let Some(limit) = limit {
            args.push("-n".to_string());
            args.push(limit.to_string());
        }
        args.push("--end-of-options".to_string());
        args.push(revision.to_string());
        let raw = self.run(&args.iter().map(String::as_str).collect::<Vec<_>>())?;
        Ok(raw
            .lines()
            .filter_map(|line| {
                let mut fields = line.split('\0');
                let short = fields.next()?.to_string();
                let oid = fields.next()?.to_string();
                let subject = fields.next().unwrap_or_default().to_string();
                Some(StatusCommit {
                    oid,
                    short,
                    subject,
                })
            })
            .collect())
    }

    /// Most recent commit shared by `left` and `right`, or `None` when Git
    /// finds no merge base.
    pub fn merge_base(&self, left: &str, right: &str) -> Option<String> {
        Self::reject_option_like("revision", left).ok()?;
        Self::reject_option_like("revision", right).ok()?;
        self.run(&["merge-base", left, right])
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    }

    /// Rename `source` to `target` after validating both names.
    pub fn rename_branch(&self, source: &str, target: &str) -> Result<()> {
        let source = self.validate_branch_name(source)?;
        let target = self.validate_branch_name(target)?;
        self.run(&["branch", "-m", source.as_str(), target.as_str()])
            .map(|_| ())
    }

    /// Delete `name`, leaving Git's refusal of the current or an unmerged
    /// branch to surface as its own error.
    pub fn delete_branch(&self, name: &str) -> Result<()> {
        let name = self.validate_branch_name(name)?;
        self.run(&["branch", "-d", name.as_str()]).map(|_| ())
    }

    /// Force `name` to point at `target` without checking it out or touching
    /// the working tree.
    ///
    /// The branch name is validated with [`Self::validate_branch_name`] and a
    /// target Git would parse as an option is refused here, so an answer can
    /// never select a different `git branch` operation. Git reports its own
    /// refusal of invalid revisions.
    pub fn reset_branch(&self, name: &str, target: &str) -> Result<()> {
        let name = self.validate_branch_name(name)?;
        Self::reject_option_like("revision", target)?;
        self.run(&["branch", "-f", name.as_str(), "--", target])
            .map(|_| ())
    }

    /// Whether the index or worktree has any uncommitted change, including
    /// untracked files.
    pub fn is_dirty(&self) -> Result<bool> {
        Ok(!self.run(&["status", "--porcelain"])?.trim().is_empty())
    }

    /// Reset the current branch and index to `revision`, leaving the worktree
    /// untouched.
    ///
    /// `revision` is refused here when it would parse as an option; Git
    /// reports its own refusal of invalid revisions. The revision follows the
    /// mode directly because `git reset` reads an operand after `--` as a
    /// path.
    pub fn reset_mixed(&self, revision: &str) -> Result<()> {
        Self::reject_option_like("revision", revision)?;
        self.run(&["reset", "--mixed", revision]).map(|_| ())
    }

    /// Move the current branch to `revision`, leaving the index and worktree
    /// untouched.
    pub fn reset_soft(&self, revision: &str) -> Result<()> {
        Self::reject_option_like("revision", revision)?;
        self.run(&["reset", "--soft", revision]).map(|_| ())
    }

    /// Reset the current branch, index and worktree to `revision`.
    ///
    /// Git discards staged and unstaged changes to tracked files here; it does
    /// not refuse the operation when those changes would be lost.
    pub fn reset_hard(&self, revision: &str) -> Result<()> {
        Self::reject_option_like("revision", revision)?;
        self.run(&["reset", "--hard", revision]).map(|_| ())
    }

    /// Reset the current branch and index to `revision`, keeping local
    /// changes that do not conflict with it.
    ///
    /// Git refuses the operation itself when local changes conflict.
    pub fn reset_keep(&self, revision: &str) -> Result<()> {
        Self::reject_option_like("revision", revision)?;
        self.run(&["reset", "--keep", revision]).map(|_| ())
    }

    /// Refuse a free-text operand that Git would read as an option.
    ///
    /// Operands are forwarded after a `--` terminator as well; this check
    /// exists so the user sees a readable refusal instead of Git's or a
    /// different operation's output.
    fn reject_option_like(kind: &str, value: &str) -> Result<()> {
        if value.starts_with('-') {
            return Err(Error::new(format!(
                "A {kind} cannot begin with '-'. Enter a plain name without leading dashes."
            )));
        }
        Ok(())
    }

    /// Create a lightweight tag at HEAD. Tag signing is disabled for this
    /// invocation only, so a `tag.gpgSign` default cannot turn it into an
    /// annotated, signed tag; the repository configuration is left untouched.
    /// An option-like name is refused at this boundary so it cannot select a
    /// different `git tag` mode; Git refuses invalid or duplicate names itself.
    pub fn create_tag(&self, name: &str) -> Result<()> {
        self.create_lightweight_tag(name, "HEAD")
    }

    /// Create a lightweight tag at a selected commit, ignoring signing config.
    pub fn create_lightweight_tag(&self, name: &str, revision: &str) -> Result<()> {
        self.create_tag_at(name, revision, None, false)
    }

    /// Create an annotated tag with `message` at a selected commit, ignoring
    /// signing config. The empty message is refused before Git runs.
    pub fn create_annotated_tag(&self, name: &str, revision: &str, message: &str) -> Result<()> {
        self.create_tag_at(name, revision, Some(message), false)
    }

    /// Create a tag at a selected commit, annotated when `message` is given and
    /// replacing an existing tag when `force` is set.
    ///
    /// Signing is disabled for this invocation only, so a `tag.gpgSign` default
    /// cannot add a signature or convert a lightweight tag into an annotated
    /// one; the repository configuration is left untouched. Name and revision
    /// are refused when option-like, and an annotated tag needs a non-empty
    /// message, so neither can change `git tag`'s mode.
    pub fn create_tag_at(
        &self,
        name: &str,
        revision: &str,
        message: Option<&str>,
        force: bool,
    ) -> Result<()> {
        Self::reject_option_like("tag name", name)?;
        Self::reject_option_like("revision", revision)?;
        if let Some(message) = message {
            if message.trim().is_empty() || message.contains('\0') {
                return Err(Error::new("An annotated tag needs a non-empty message"));
            }
        }
        let commit = self.resolve_commit(revision)?;
        let mut args = vec!["-c", "tag.gpgSign=false", "tag"];
        if force {
            args.push("-f");
        }
        if let Some(message) = message {
            args.push("-a");
            args.push("-m");
            args.push(message);
        }
        args.push("--");
        args.push(name);
        args.push(&commit);
        self.run(&args).map(|_| ())
    }

    /// Delete `name`, leaving Git's refusal of a missing tag to surface as its
    /// own error. An option-like name is refused at this boundary.
    pub fn delete_tag(&self, name: &str) -> Result<()> {
        Self::reject_option_like("tag name", name)?;
        self.run(&["tag", "-d", "--", name]).map(|_| ())
    }

    /// Add remote `name` pointing at `url`. Option-like names and URLs are
    /// refused at this boundary; Git refuses invalid or duplicate names itself.
    pub fn add_remote(&self, name: &str, url: &str) -> Result<()> {
        Self::reject_option_like("remote name", name)?;
        Self::reject_option_like("remote URL", url)?;
        self.run(&["remote", "add", "--", name, url]).map(|_| ())
    }

    /// Replace an existing remote's fetch and push URLs, preserving other config.
    pub fn remote_configure(&self, name: &str, fetch_url: &str, push_url: &str) -> Result<()> {
        Self::reject_option_like("remote name", name)?;
        for url in [fetch_url, push_url] {
            Self::reject_option_like("remote URL", url)?;
            if url.is_empty() || url.contains(['\n', '\r', '\0']) {
                return Err(Error::new(
                    "Remote URL must be non-empty and contain no line breaks",
                ));
            }
        }
        if !self.remote_names()?.iter().any(|remote| remote == name) {
            return Err(Error::new(format!("Remote '{name}' does not exist")));
        }
        self.run(&[
            "config",
            "--replace-all",
            &format!("remote.{name}.url"),
            fetch_url,
        ])?;
        self.run(&[
            "config",
            "--replace-all",
            &format!("remote.{name}.pushurl"),
            push_url,
        ])?;
        Ok(())
    }

    /// Remove remote `name`, leaving Git's refusal of a missing remote to
    /// surface as its own error. An option-like name is refused at this
    /// boundary.
    pub fn remove_remote(&self, name: &str) -> Result<()> {
        Self::reject_option_like("remote name", name)?;
        self.run(&["remote", "remove", "--", name]).map(|_| ())
    }

    /// Rename remote `old` to `new`, leaving Git's refusals (missing source,
    /// duplicate target) to surface as their own errors. Option-like names are
    /// refused at this boundary.
    pub fn rename_remote(&self, old: &str, new: &str) -> Result<()> {
        Self::reject_option_like("remote name", old)?;
        Self::reject_option_like("remote name", new)?;
        self.run(&["remote", "rename", "--", old, new]).map(|_| ())
    }

    /// Delete local tracking refs of remote `name` that no longer exist on it.
    /// Git contacts the remote to discover its current refs and then deletes
    /// the stale local tracking refs without fetching new objects. Git's
    /// refusal of a missing remote surfaces as its own error; an option-like
    /// name is refused at this boundary.
    pub fn prune_remote(&self, name: &str) -> Result<()> {
        Self::reject_option_like("remote name", name)?;
        self.run(&["remote", "prune", "--", name]).map(|_| ())
    }

    /// Fetch from `remote`, applying `switches` such as `--prune` and
    /// `--tags`. The caller runs this through [`Self::network_operation`],
    /// which validates `remote` before the fetch starts and classifies a
    /// refusal or conflicted result.
    pub fn fetch(&self, remote: &str, switches: &[&str]) -> Result<()> {
        let mut args = vec!["fetch"];
        args.extend_from_slice(switches);
        args.push("--");
        args.push(remote);
        self.run(&args).map(|_| ())
    }

    /// Push `refspecs` to `remote`, applying `switches` such as `--force` and
    /// `--set-upstream`. The caller runs this through
    /// [`Self::network_operation`], which validates `remote` before the push
    /// starts and classifies a refusal or conflicted result.
    pub fn push(&self, remote: &str, refspecs: &[&str], switches: &[&str]) -> Result<()> {
        let mut args = vec!["push"];
        args.extend_from_slice(switches);
        args.push("--");
        args.push(remote);
        args.extend_from_slice(refspecs);
        self.run(&args).map(|_| ())
    }

    /// Pull `branch` from `remote`, applying `switches` such as `--ff-only`
    /// and `--rebase=true`. The caller runs this through
    /// [`Self::network_operation`], which validates `remote` before the pull
    /// starts and classifies a refusal or conflicted result.
    pub fn pull(&self, remote: &str, branch: &str, switches: &[&str]) -> Result<()> {
        let mut args = vec!["pull"];
        args.extend_from_slice(switches);
        args.push("--");
        args.push(remote);
        args.push(branch);
        self.run(&args).map(|_| ())
    }

    /// Run one network-facing operation through the shared seam.
    ///
    /// `remote` is validated before `operation` runs, so option-like input is
    /// a refusal instead of selecting a different Git operation. A Git command
    /// failure is a refusal unless it left a conflicted rebase, merge,
    /// cherry-pick or revert, in
    /// which case [`NetworkOutcome::Conflicted`] carries that state. Any other
    /// error, including cancellation, propagates unchanged so a caller never
    /// mistakes it for a refusal or applies a partial result.
    pub fn network_operation<F>(&self, remote: &str, operation: F) -> Result<NetworkOutcome>
    where
        F: FnOnce() -> Result<()>,
    {
        if let Err(error) = Self::reject_option_like("remote name", remote) {
            return Ok(NetworkOutcome::Refused(operation_refusal(
                error,
                "Check the remote name and URL with `git remote -v`, then try again.",
            )));
        }
        self.classify_operation(
            operation,
            "Check the remote name and URL with `git remote -v`, then try again.",
        )
    }

    /// Run one merge operation through the shared conflict seam.
    ///
    /// A Git failure that left a paused merge, rebase, cherry-pick or revert is
    /// conflicted; any
    /// other Git failure is a refusal carrying `refusal_hint`. Cancellation and
    /// non-Git errors propagate so they are never mistaken for a refusal.
    pub fn merge_operation<F>(&self, refusal_hint: &str, operation: F) -> Result<NetworkOutcome>
    where
        F: FnOnce() -> Result<()>,
    {
        self.classify_operation(operation, refusal_hint)
    }

    /// Classify a finished operation as clean, refused or conflicted.
    fn classify_operation<F>(&self, operation: F, refusal_hint: &str) -> Result<NetworkOutcome>
    where
        F: FnOnce() -> Result<()>,
    {
        if let Err(error) = operation() {
            if error.git.is_none() {
                return Err(error);
            }
            if let Some(state) = self.conflicted_state()? {
                return Ok(NetworkOutcome::Conflicted(state));
            }
            return Ok(NetworkOutcome::Refused(operation_refusal(
                error,
                refusal_hint,
            )));
        }
        match self.conflicted_state()? {
            Some(state) => Ok(NetworkOutcome::Conflicted(state)),
            None => Ok(NetworkOutcome::Clean),
        }
    }

    /// The conflicted rebase, merge, cherry-pick, revert or `git am` apply that
    /// owns the worktree, if any.
    fn conflicted_state(&self) -> Result<Option<ConflictState>> {
        Ok(self.paused_state()?.filter(|state| match state {
            ConflictState::Rebase(state) => state.conflicted,
            ConflictState::Merge(state) => state.conflicted,
            ConflictState::CherryPick(state) => state.conflicted,
            ConflictState::Revert(state) => state.conflicted,
            ConflictState::Am(state) => state.conflicted,
        }))
    }

    /// Read the stored description of an existing local branch, or `None`
    /// when unset. Reads stay `--local`-scoped like every other branch
    /// configuration read here: a global or system `branch.<name>.description`
    /// never leaks into the menu preview. A read failure (as opposed to a
    /// missing key) surfaces as an error so callers never render it as
    /// `unset`.
    pub fn branch_description(&self, branch: &str) -> Result<Option<String>> {
        self.branch_string_config(branch, "description")
    }

    /// Store `description` in Git's configuration for the named branch.
    /// The `--` terminator keeps dash-leading prose a stored value instead of
    /// letting it select a `git config` operation.
    pub fn set_branch_description(&self, name: &str, description: &str) -> Result<()> {
        let name = self.validate_branch_name(name)?;
        let key = format!("branch.{name}.description");
        self.run(&["config", "--", key.as_str(), description])
            .map(|_| ())
    }

    /// Clear the stored description of an existing local branch. Clearing a
    /// missing key is a no-op success, mirroring [`Self::set_branch_value`].
    pub fn clear_branch_description(&self, name: &str) -> Result<()> {
        let name = self.existing_local_branch(name)?;
        let key = format!("branch.{name}.description");
        if let Err(error) = self.run(&["config", "--local", "--unset-all", "--", &key]) {
            if !is_missing_config_clear(&error) {
                return Err(error);
            }
        }
        Ok(())
    }

    fn existing_local_branch(&self, name: &str) -> Result<String> {
        let name = self.validate_branch_name(name)?;
        self.run(&[
            "show-ref",
            "--verify",
            "--quiet",
            &format!("refs/heads/{name}"),
        ])?;
        Ok(name)
    }

    /// Read a branch's Git-resolved upstream, or `None` when unset.
    pub fn branch_upstream(&self, branch: &str) -> Result<Option<String>> {
        let branch = self.existing_local_branch(branch)?;
        let value = self.run(&[
            "for-each-ref",
            "--format=%(upstream:short)",
            &format!("refs/heads/{branch}"),
        ])?;
        Ok((!value.trim().is_empty()).then(|| value.trim().to_owned()))
    }

    /// Set or clear the upstream of an existing local branch using Git's upstream semantics.
    pub fn set_branch_upstream(&self, branch: &str, upstream: Option<&str>) -> Result<()> {
        let branch = self.existing_local_branch(branch)?;
        match upstream {
            Some(upstream) => {
                if self
                    .run(&[
                        "rev-parse",
                        "--verify",
                        "--quiet",
                        &format!("{upstream}^{{commit}}"),
                    ])
                    .is_err()
                {
                    return Err(Error::new(format!(
                        "Upstream ref does not exist: {upstream}"
                    )));
                }
                self.run(&[
                    "branch",
                    &format!("--set-upstream-to={upstream}"),
                    "--",
                    &branch,
                ])?;
            }
            None => {
                self.run(&["branch", "--unset-upstream", "--", &branch])?;
            }
        }
        Ok(())
    }

    /// Read branch-specific rebase policy, distinguishing unset from false.
    ///
    /// Display rule: an unset `branch.<name>.rebase` inherits the
    /// repository-local `pull.rebase` at rebase time, so menus show the
    /// explicit value or `unset` here and never merge the inherited value
    /// into this row.
    ///
    /// Only boolean spellings survive this read: `merges` and `interactive`
    /// are valid Git values (see [`Self::branch_rebase_value`]) that this
    /// boolean view reports as an error, never as `true` or `false`.
    pub fn branch_rebase(&self, branch: &str) -> Result<Option<bool>> {
        self.branch_bool_config(branch, "rebase")
    }
    /// Set or clear branch-specific rebase policy on an existing local branch.
    pub fn set_branch_rebase(&self, branch: &str, value: Option<bool>) -> Result<()> {
        self.set_branch_value(
            branch,
            "rebase",
            value.map(|v| if v { "true" } else { "false" }),
        )
    }
    /// Read a branch's rebase policy over the full Git value set: booleans
    /// plus `merges` (or `m`) and `interactive` (or `i`). `None` means unset
    /// (the branch inherits `pull.rebase`); anything else is an error so
    /// callers never render it as `unset` or coerce it to a boolean.
    pub fn branch_rebase_value(&self, branch: &str) -> Result<Option<RebaseValue>> {
        self.branch_string_config(branch, "rebase")?
            .map(|value| {
                RebaseValue::parse(&value).ok_or_else(|| {
                    Error::new(format!("Invalid branch.{branch}.rebase value: {value}"))
                })
            })
            .transpose()
    }
    /// Set or clear a branch's rebase policy, persisting the canonical
    /// spelling (`true`, `false`, `merges` or `interactive`).
    pub fn set_branch_rebase_value(&self, branch: &str, value: Option<RebaseValue>) -> Result<()> {
        self.set_branch_value(branch, "rebase", value.map(RebaseValue::as_str))
    }
    /// Read branch-specific push remote, or `None` when unset.
    ///
    /// Display rule: menus show this explicit value (or `unset`) in the
    /// pushRemote row. The effective push destination additionally falls
    /// back through `remote.pushDefault` and then `branch.<name>.remote`
    /// (see [`Self::effective_push_remote`]); that fallback is rendered
    /// separately, never merged into this row.
    pub fn branch_push_remote(&self, branch: &str) -> Result<Option<String>> {
        self.branch_string_config(branch, "pushRemote")
    }
    /// Read the branch's configured fetch remote (`branch.<name>.remote`), or
    /// `None` when unset. Git pushes to this remote when neither
    /// `branch.<name>.pushRemote` nor `remote.pushDefault` overrides it.
    pub fn branch_remote(&self, branch: &str) -> Result<Option<String>> {
        self.branch_string_config(branch, "remote")
    }
    /// The remote Git would push `branch` to: explicit
    /// `branch.<name>.pushRemote` first, then the repository fallback
    /// `remote.pushDefault`, then `branch.<name>.remote`. All reads stay
    /// `--local`-scoped; global or system values never contribute.
    pub fn effective_push_remote(&self, branch: &str) -> Result<Option<String>> {
        Ok(self
            .branch_push_remote(branch)?
            .or(self.remote_push_default()?)
            .or(self.branch_remote(branch)?))
    }
    /// Set or clear branch-specific push remote after validating it exists.
    pub fn set_branch_push_remote(&self, branch: &str, remote: Option<&str>) -> Result<()> {
        if let Some(remote) = remote {
            Self::reject_option_like("remote name", remote)?;
            self.run(&["remote", "get-url", remote])?;
        }
        self.set_branch_value(branch, "pushRemote", remote)
    }

    fn branch_bool_config(&self, branch: &str, key: &str) -> Result<Option<bool>> {
        let Some(value) = self.branch_string_config(branch, key)? else {
            return Ok(None);
        };
        match value.as_str() {
            "true" | "yes" | "on" | "1" => Ok(Some(true)),
            "false" | "no" | "off" | "0" => Ok(Some(false)),
            _ => Err(Error::new(format!(
                "Invalid branch.{branch}.{key} value: {value}"
            ))),
        }
    }
    /// Read one `branch.<name>.<key>` value from the repository-local
    /// configuration. `--local` keeps global and system files out of every
    /// branch preview: only what `git config --local` would persist is shown.
    /// A missing key yields `None`; any other failure is an error so callers
    /// never misrender it as `unset`.
    fn branch_string_config(&self, branch: &str, key: &str) -> Result<Option<String>> {
        let branch = self.existing_local_branch(branch)?;
        let key = format!("branch.{branch}.{key}");
        Ok(self.config_get(&key)?.map(|value| value.trim().to_owned()))
    }
    fn set_branch_value(&self, branch: &str, key: &str, value: Option<&str>) -> Result<()> {
        let branch = self.existing_local_branch(branch)?;
        let key = format!("branch.{branch}.{key}");
        match value {
            Some(value) => {
                self.run(&["config", "--local", "--", &key, value])?;
            }
            None => {
                if let Err(error) = self.run(&["config", "--local", "--unset-all", &key]) {
                    if !is_missing_config_clear(&error) {
                        return Err(error);
                    }
                }
            }
        }
        Ok(())
    }

    /// Read repository-local pull.rebase, or `None` when unset.
    ///
    /// Only boolean spellings survive this read; use
    /// [`Self::pull_rebase_value`] for the full Git value set.
    pub fn pull_rebase(&self) -> Result<Option<bool>> {
        self.repo_bool_config("pull.rebase")
    }
    /// Set or clear repository-local pull.rebase.
    pub fn set_pull_rebase(&self, value: Option<bool>) -> Result<()> {
        self.set_repo_value(
            "pull.rebase",
            value.map(|v| if v { "true" } else { "false" }),
        )
    }
    /// Read repository-local pull.rebase over the full Git value set
    /// (booleans plus `merges` and `interactive`), or `None` when unset.
    pub fn pull_rebase_value(&self) -> Result<Option<RebaseValue>> {
        self.repo_string_config("pull.rebase")?
            .map(|value| {
                RebaseValue::parse(&value)
                    .ok_or_else(|| Error::new(format!("Invalid pull.rebase value: {value}")))
            })
            .transpose()
    }
    /// Set or clear repository-local pull.rebase, persisting the canonical
    /// spelling of the full Git value set.
    pub fn set_pull_rebase_value(&self, value: Option<RebaseValue>) -> Result<()> {
        self.set_repo_value("pull.rebase", value.map(RebaseValue::as_str))
    }
    /// Read repository-local push.default, or `None` when unset.
    pub fn push_default(&self) -> Result<Option<PushDefault>> {
        self.repo_string_config("push.default")?
            .map(|v| PushDefault::parse(&v))
            .transpose()
    }
    /// Read the repository-wide fallback push remote (`remote.pushDefault`),
    /// or `None` when unset. It overrides `branch.<name>.remote` for pushes
    /// but yields to `branch.<name>.pushRemote`.
    fn remote_push_default(&self) -> Result<Option<String>> {
        self.repo_string_config("remote.pushDefault")
    }
    /// Set or clear repository-local push.default.
    pub fn set_push_default(&self, value: Option<PushDefault>) -> Result<()> {
        self.set_repo_value("push.default", value.map(PushDefault::as_str))
    }
    /// Read one repository-local configuration value. `git config --get` exits
    /// 1 when the key is unset, which is the expected "not configured" answer
    /// rather than a failed invocation: the miss keeps its `git_call` trace but
    /// stays out of the process log, so only real Git failures are recorded.
    fn config_get(&self, key: &str) -> Result<Option<String>> {
        self.config_get_scoped(&ConfigScope::Local, key)
    }

    /// Read one configuration value from an explicit scope. A missing key is
    /// the expected `None`; any other failure is an error so callers never
    /// misrender it as unset.
    pub fn config_get_scoped(&self, scope: &ConfigScope, key: &str) -> Result<Option<String>> {
        let mut args = vec!["config".to_string()];
        args.extend(scope.args());
        args.push("--get".to_string());
        args.push(key.to_string());
        self.config_read(&args)
    }

    /// Set or clear (with `--unset-all`) one value in an explicit scope.
    pub fn config_set_scoped(
        &self,
        scope: &ConfigScope,
        key: &str,
        value: Option<&str>,
    ) -> Result<()> {
        let mut args = vec!["config".to_string()];
        args.extend(scope.args());
        match value {
            Some(value) => {
                args.push(key.to_string());
                args.push(value.to_string());
            }
            None => {
                args.push("--unset-all".to_string());
                args.push(key.to_string());
            }
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        match self.run(&args) {
            Ok(_) => Ok(()),
            Err(error) if value.is_none() && is_missing_config_clear(&error) => Ok(()),
            Err(error) => Err(error),
        }
    }

    fn config_read(&self, args: &[String]) -> Result<Option<String>> {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let started = Instant::now();
        tracing::debug!(cwd = %self.root.display(), args = ?args, "git");
        let mut command = git_command(&self.root, &args, Stdio::null(), &[]);
        let out = runner::run_owned(&mut command, None)
            .map_err(|e| Error::new(format!("failed to run git: {e}")))?;
        if out.status.is_some_and(|status| status.code() == Some(1)) {
            trace_finished(&args, 1, started.elapsed());
            tracing::debug!(cwd = %self.root.display(), args = ?args, "git config key unset");
            return Ok(None);
        }
        Ok(Some(
            Self::finish_command(&self.root, &args, &[], started, out)?
                .trim()
                .to_owned(),
        ))
    }

    fn repo_string_config(&self, key: &str) -> Result<Option<String>> {
        Ok(self.config_get(key)?.map(|value| value.trim().to_owned()))
    }
    fn repo_bool_config(&self, key: &str) -> Result<Option<bool>> {
        let Some(value) = self.repo_string_config(key)? else {
            return Ok(None);
        };
        match value.as_str() {
            "true" | "yes" | "on" | "1" => Ok(Some(true)),
            "false" | "no" | "off" | "0" => Ok(Some(false)),
            _ => Err(Error::new(format!("Invalid {key} value: {value}"))),
        }
    }
    fn set_repo_value(&self, key: &str, value: Option<&str>) -> Result<()> {
        match value {
            Some(value) => {
                self.run(&["config", "--local", key, value])?;
            }
            None => {
                if let Err(error) = self.run(&["config", "--local", "--unset-all", key]) {
                    if !is_missing_config_clear(&error) {
                        return Err(error);
                    }
                }
            }
        }
        Ok(())
    }

    /// The configured Git author identity as `Name <email>`.
    ///
    /// Reads the identity Git itself would use for a new commit, including
    /// environment and repository configuration, so trailers match authorship.
    pub fn author_ident(&self) -> Result<String> {
        let ident = Self::command_in(&self.root, &["var", "GIT_AUTHOR_IDENT"])?;
        parse_author_ident(&ident)
    }

    /// Check an external author-date expression without changing repository state.
    pub fn validate_author_date(&self, date: &str) -> Result<()> {
        Self::command_in_with_env(
            &self.root,
            &["var", "GIT_AUTHOR_IDENT"],
            &[
                ("GIT_AUTHOR_NAME", "Date validation"),
                ("GIT_AUTHOR_EMAIL", "date@example.invalid"),
                ("GIT_AUTHOR_DATE", date),
            ],
        )?;
        Ok(())
    }

    /// Open the repository containing `path`, resolving its working-tree root.
    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        Self::discover(path)?
            .ok_or_else(|| Error::new("This folder is not inside a Git repository."))
    }

    /// Discover a repository and its canonical worktree/Git identities.
    pub fn discover<P: AsRef<Path>>(path: P) -> Result<Option<Self>> {
        Ok(Self::discover_with_branch(path)?.map(|(repo, _)| repo))
    }

    /// Discover a repository and its checked-out branch in one Git invocation.
    ///
    /// The branch is the checked-out branch name, or `"HEAD"` when HEAD is
    /// detached, matching the status view's branch header. It is returned as
    /// separate data because `current_branch` remains the authoritative query.
    pub fn discover_with_branch<P: AsRef<Path>>(path: P) -> Result<Option<(Self, String)>> {
        let path = path.as_ref();
        let cwd = if path.is_dir() {
            path.to_path_buf()
        } else {
            path.parent().unwrap_or(path).to_path_buf()
        };
        let out = match Self::command_in(
            &cwd,
            &[
                "rev-parse",
                "--show-toplevel",
                "--git-dir",
                "--git-common-dir",
            ],
        ) {
            Ok(out) => out,
            Err(error)
                if error.git.as_deref().is_some_and(|failure| {
                    failure
                        .stderr
                        .to_lowercase()
                        .contains("not a git repository")
                }) =>
            {
                return Ok(None)
            }
            Err(error) => return Err(error),
        };
        let mut lines = out.lines();
        let root = lines.next().unwrap_or_default().trim();
        let git_dir = lines.next().unwrap_or_default().trim();
        let common_dir = lines.next().unwrap_or_default().trim();
        if root.is_empty() {
            return Ok(None);
        }
        if git_dir.is_empty() || common_dir.is_empty() {
            return Err(Error::new(
                "git rev-parse did not report the repository directories",
            ));
        }
        let root = crate::path::canonical(Path::new(root))?;
        let resolve_dir = |value: &str| {
            let path = Path::new(value);
            let path = if path.is_absolute() {
                path.to_path_buf()
            } else {
                cwd.join(path)
            };
            crate::path::canonical(&path)
        };
        let git_dir = resolve_dir(git_dir)?;
        let common_dir = resolve_dir(common_dir)?;
        let branch = Self::read_head_branch(&git_dir)?;
        Ok(Some((
            Self {
                root,
                git_dir,
                common_dir,
                diff_context: DEFAULT_DIFF_CONTEXT,
            },
            branch,
        )))
    }

    /// Read the checked-out branch from HEAD, using `"HEAD"` when it is detached.
    ///
    /// Reading HEAD instead of resolving it through Git keeps discovery to one
    /// invocation while still naming the branch of an unborn repository.
    fn read_head_branch(git_dir: &Path) -> Result<String> {
        let head = std::fs::read(git_dir.join("HEAD"))?;
        let head = String::from_utf8_lossy(&head);
        let head = head.trim();
        Ok(head
            .strip_prefix("ref: ")
            .map(|name| name.strip_prefix("refs/heads/").unwrap_or(name).to_owned())
            .unwrap_or_else(|| "HEAD".to_owned()))
    }

    /// The repository's working-tree root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The unified-diff context size (`-U<n>`) this handle's diffs request.
    pub fn diff_context(&self) -> u32 {
        self.diff_context
    }

    /// Return this handle with `context` as the unified-diff context size.
    ///
    /// Configuration is applied once at the boundary that owns it; every diff
    /// this handle produces then requests the same `-U<n>`, so a displayed
    /// hunk and the fresh diff that builds its patch never disagree.
    pub fn with_diff_context(mut self, context: u32) -> Self {
        self.diff_context = context;
        self
    }

    /// Append an ignore rule to the explicitly selected scope without replacing existing bytes.
    pub fn add_ignore_rule(&self, scope: IgnoreScope, rule: IgnoreRule<'_>) -> Result<()> {
        use std::io::Write;
        let (path, directory_scope) = match scope {
            IgnoreScope::Root => (self.root.join(".gitignore"), false),
            IgnoreScope::Directory => {
                let IgnoreRule::LiteralPath(selected) = rule else {
                    return Err(Error::new("Directory ignore scope requires a literal path"));
                };
                validate_repo_path(selected)?;
                let parent = selected.parent().unwrap_or(Path::new(""));
                (self.root.join(parent).join(".gitignore"), true)
            }
            IgnoreScope::Repository => (self.common_dir.join("info/exclude"), false),
            IgnoreScope::User => (user_excludes_path(&self.root)?, false),
        };
        let line = match rule {
            IgnoreRule::LiteralPath(selected) => {
                validate_repo_path(selected)?;
                let selected = if directory_scope {
                    selected
                        .file_name()
                        .ok_or_else(|| Error::new("Ignore path must name a file"))?
                } else {
                    selected.as_os_str()
                };
                let mut escaped = String::new();
                for ch in selected.to_string_lossy().chars() {
                    if matches!(ch, '\\' | '*' | '?' | '[' | ']' | '#' | '!' | ' ') {
                        escaped.push('\\');
                    }
                    escaped.push(ch);
                }
                format!("/{escaped}")
            }
            IgnoreRule::Pattern(pattern)
                if !pattern.is_empty() && !pattern.contains('\n') && !pattern.contains('\r') =>
            {
                pattern.to_owned()
            }
            IgnoreRule::Pattern(_) => {
                return Err(Error::new("Invalid empty or multiline ignore pattern"))
            }
        };
        if path.starts_with(&self.root) {
            reject_symlink_components(&self.root, &path)?;
        } else if scope == IgnoreScope::User {
            reject_symlink_destination(&self.root, &path)?;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)?;
        let len = file.metadata()?.len();
        if len > 0 {
            let bytes = std::fs::read(&path)?;
            if !bytes.ends_with(b"\n") {
                file.write_all(b"\n")?;
            }
        }
        file.write_all(line.as_bytes())?;
        file.write_all(b"\n")?;
        Ok(())
    }

    /// The per-worktree Git directory.
    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    /// The shared Git directory, identical across linked worktrees.
    pub fn common_dir(&self) -> &Path {
        &self.common_dir
    }

    /// Resolve COMMIT_EDITMSG in this worktree's actual, canonical Git directory.
    /// Linked worktrees must not use the common repository's message file.
    pub fn commit_message_path(&self) -> Result<PathBuf> {
        let args = ["rev-parse", "--absolute-git-dir"];
        let mut command = git_command(&self.root, &args, Stdio::null(), &[]);
        let out = runner::run_owned(&mut command, None)
            .map_err(|error| Error::new(format!("Cannot resolve editor directory: {error}")))?;
        let status = out
            .status
            .ok_or_else(|| Error::new("Editor directory lookup was cancelled"))?;
        if !status.success() {
            return Err(Error::git(GitFailure::from_output(
                &args,
                status,
                &out.stderr,
            )));
        }
        if out.outcome.stdout_truncated
            || out.outcome.stderr_truncated
            || out.outcome.drain_incomplete
        {
            return Err(Error::new(
                "Editor directory lookup returned incomplete output",
            ));
        }
        let output = std::str::from_utf8(&out.stdout)
            .map_err(|_| Error::new("Git editor directory is not UTF-8"))?;
        let path = output
            .strip_suffix('\n')
            .filter(|path| !path.is_empty() && !path.contains(['\n', '\r', '\0']))
            .ok_or_else(|| Error::new("Git returned an invalid editor directory"))?;
        let path = Path::new(path);
        if !path.is_absolute() {
            return Err(Error::new("Git returned a relative editor directory"));
        }
        Ok(crate::path::canonical(path)?.join("COMMIT_EDITMSG"))
    }

    /// Resolve Git's worktree-specific interactive rebase todo path.
    pub fn rebase_todo_path(&self) -> Result<PathBuf> {
        let args = [
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "rebase-merge/git-rebase-todo",
        ];
        let mut command = git_command(&self.root, &args, Stdio::null(), &[]);
        let out = runner::run_owned(&mut command, None)
            .map_err(|error| Error::new(format!("Cannot resolve rebase todo: {error}")))?;
        let status = out
            .status
            .ok_or_else(|| Error::new("Rebase todo lookup was cancelled"))?;
        if !status.success() {
            return Err(Error::git(GitFailure::from_output(
                &args,
                status,
                &out.stderr,
            )));
        }
        if out.outcome.stdout_truncated
            || out.outcome.stderr_truncated
            || out.outcome.drain_incomplete
        {
            return Err(Error::new("Rebase todo lookup returned incomplete output"));
        }
        let output = std::str::from_utf8(&out.stdout)
            .map_err(|_| Error::new("Git rebase todo path is not UTF-8"))?;
        let path = output
            .strip_suffix('\n')
            .filter(|path| !path.is_empty() && !path.contains(['\n', '\r', '\0']))
            .ok_or_else(|| Error::new("Git returned an invalid rebase todo path"))?;
        let path = Path::new(path);
        if !path.is_absolute() {
            return Err(Error::new("Git returned a relative rebase todo path"));
        }
        Ok(path.to_path_buf())
    }

    /// Read the todo owned by an active paused merge-backend rebase.
    /// Capture todo bytes, metadata, and directory identity as one validated snapshot.
    pub(crate) fn read_rebase_todo_snapshot(&self) -> Result<RebaseTodoSnapshot> {
        if self.rebase_state()?.is_none() || !self.git_dir.join("rebase-merge").is_dir() {
            return Err(Error::new("no paused merge-backend rebase owns the todo"));
        }
        let git_dir = crate::path::canonical(&self.git_dir)?;
        let merge = git_dir.join("rebase-merge");
        let merge_identity = std::sync::Arc::new(same_file::Handle::from_path(&merge)?);
        let mut metadata = Vec::new();
        for name in ["orig-head", "onto", "head-name"] {
            metadata.push((name.to_owned(), std::fs::read(merge.join(name))?));
        }
        let path = self.rebase_todo_path()?;
        if path
            .parent()
            .and_then(|parent| crate::path::canonical(parent).ok())
            .as_deref()
            != Some(merge.as_path())
        {
            return Err(Error::new(
                "rebase todo path is outside the paused operation",
            ));
        }
        let source = std::fs::read(path)?;
        let owner = RebaseTodoOwner {
            git_dir,
            metadata,
            merge_identity,
        };
        if self.rebase_todo_identity()? != owner
            || std::fs::read(self.rebase_todo_path()?)? != source
        {
            return Err(Error::new(
                "rebase todo operation changed while it was loaded",
            ));
        }
        Ok(RebaseTodoSnapshot { source, owner })
    }

    /// Capture the active operation identity, including the merge directory instance.
    pub(crate) fn rebase_todo_identity(&self) -> Result<RebaseTodoOwner> {
        if self.rebase_state()?.is_none() || !self.git_dir.join("rebase-merge").is_dir() {
            return Err(Error::new("no paused merge-backend rebase owns the todo"));
        }
        let git_dir = crate::path::canonical(&self.git_dir)?;
        let merge = git_dir.join("rebase-merge");
        let merge_identity = std::sync::Arc::new(same_file::Handle::from_path(&merge)?);
        let mut metadata = Vec::new();
        for name in ["orig-head", "onto", "head-name"] {
            metadata.push((name.to_owned(), std::fs::read(merge.join(name))?));
        }
        Ok(RebaseTodoOwner {
            git_dir,
            metadata,
            merge_identity,
        })
    }

    /// Atomically replace the todo of this repository's paused merge-backend rebase.
    pub(crate) fn write_rebase_todo(
        &self,
        identity: &RebaseTodoOwner,
        expected: &[u8],
        contents: &[u8],
    ) -> Result<()> {
        if !self.rebase_state()?.is_some() || !self.git_dir.join("rebase-merge").is_dir() {
            return Err(Error::new("no paused merge-backend rebase owns the todo"));
        }
        let path = self.rebase_todo_path()?;
        let merge_dir = crate::path::canonical(&self.git_dir.join("rebase-merge"))?;
        if path
            .parent()
            .and_then(|parent| crate::path::canonical(parent).ok())
            .as_deref()
            != Some(merge_dir.as_path())
        {
            return Err(Error::new(
                "rebase todo path is outside the paused operation",
            ));
        }
        let lock_path = merge_dir.join("git-rebase-todo.lock");
        let lock_file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock_path)
            .map_err(|error| {
                if error.kind() == std::io::ErrorKind::AlreadyExists {
                    Error::new("rebase todo is locked by another process")
                } else {
                    Error::from(error)
                }
            })?;
        let _lock = RebaseTodoLock {
            path: lock_path,
            file: lock_file,
        };
        if &self.rebase_todo_identity()? != identity {
            return Err(Error::new(
                "rebase todo operation changed since it was loaded",
            ));
        }
        if std::fs::read(&path)? != expected {
            return Err(Error::new("rebase todo changed since it was loaded"));
        }
        let mut temporary = tempfile::NamedTempFile::new_in(&merge_dir)?;
        std::io::Write::write_all(&mut temporary, contents)?;
        std::io::Write::flush(&mut temporary)?;
        if &self.rebase_todo_identity()? != identity || std::fs::read(&path)? != expected {
            return Err(Error::new("rebase todo changed since it was loaded"));
        }
        temporary.persist(&path).map_err(|error| error.error)?;
        Ok(())
    }

    /// Read HEAD's committer timestamp for Magit-style metadata-preserving amendments.
    pub fn head_committer_date(&self) -> Result<String> {
        let date = self.run(&["show", "-s", "--format=%cI", "HEAD"])?;
        let date = date.trim();
        if date.is_empty() {
            return Err(Error::new("Cannot read HEAD committer date"));
        }
        Ok(date.to_string())
    }

    /// Whether any fetched remote-tracking branch contains the current HEAD.
    pub fn head_is_published(&self) -> Result<bool> {
        Ok(!self
            .run(&[
                "for-each-ref",
                "--format=%(refname)",
                "--contains=HEAD",
                "refs/remotes/",
            ])?
            .trim()
            .is_empty())
    }

    /// Return a coherent page of log records; filtering values are individual
    /// argv entries and paths are separated from revisions by `--`.
    pub fn log(&self, options: &GitLogOptions) -> Result<GitLogPage> {
        if options.merges_only && options.no_merges {
            return Err(Error::new(
                "Log filters cannot include and exclude merges at the same time.",
            ));
        }
        let size = if options.page_size == 0 {
            100
        } else {
            options.page_size
        };
        let query_limit = size
            .checked_add(1)
            .ok_or_else(|| Error::new("log page size is too large"))?;
        let mut args: Vec<String> = vec!["log".into(), "--topo-order".into(), "--no-color".into()];
        if options.graph {
            args.push("--graph".into());
        }
        if options.decorate {
            args.push("--decorate=short".into());
        } else {
            args.push("--no-decorate".into());
        }
        args.extend(["--format=%H%x00%P%x00%s%x00%an <%ae>%x00%aI%x00%D".into()]);
        args.extend(["-n".into(), query_limit.to_string()]);
        for (flag, value) in [
            ("--author", options.author.as_ref()),
            ("--since", options.since.as_ref()),
            ("--until", options.until.as_ref()),
            ("--grep", options.grep.as_ref()),
            ("-S", options.pickaxe.as_ref()),
            ("-G", options.pickaxe_regex.as_ref()),
        ] {
            if let Some(value) = value {
                args.push(if flag == "-S" || flag == "-G" {
                    format!("{flag}{value}")
                } else {
                    format!("{flag}={value}")
                });
            }
        }
        if options.merges_only {
            args.push("--merges".into());
        }
        if options.no_merges {
            args.push("--no-merges".into());
        }
        if options.first_parent {
            args.push("--first-parent".into());
        }
        let revision = options.revision.as_deref().unwrap_or("HEAD");
        if let Some(selection) = &options.ref_selection {
            if selection != "local" && selection != "branches" && selection != "all" {
                return Err(Error::new("Unsupported log ref selection."));
            }
        }
        if options.revision.is_none()
            && options.ref_selection.is_none()
            && self
                .run(&["rev-parse", "--verify", "HEAD^{commit}"])
                .is_err()
        {
            let missing_head =
                self.run(&["symbolic-ref", "-q", "HEAD"])
                    .ok()
                    .is_some_and(|reference| {
                        self.run(&["show-ref", "--verify", "--quiet", reference.trim()])
                            .is_err()
                    });
            if !missing_head {
                return Err(self
                    .run(&["rev-parse", "--verify", "HEAD^{commit}"])
                    .unwrap_err());
            }
            return Ok(GitLogPage {
                commits: Vec::new(),
                has_more: false,
                rows: Vec::new(),
            });
        }
        if let Some(selection) = &options.ref_selection {
            if selection == "all" {
                args.push("--all".into());
            } else {
                args.push("--branches".into());
                if selection == "branches" {
                    args.push("--remotes".into());
                }
            }
        }
        args.push("--end-of-options".into());
        if options.ref_selection.is_none() {
            args.push(revision.to_string());
        }
        if !options.paths.is_empty() {
            args.push("--".into());
            args.extend(options.paths.iter().map(|path| format!(":(literal){path}")));
        }
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let raw = self.run(&refs)?;
        let mut commits = Vec::new();
        let mut rows = Vec::new();
        for line in raw.lines() {
            let oid_start = line
                .find(|c: char| c.is_ascii_hexdigit())
                .unwrap_or(line.len());
            let graph_prefix = &line[..oid_start];
            let fields: Vec<_> = line[oid_start..].split('\0').collect();
            if fields.len() < 6
                || fields[0].len() < 40
                || !fields[0].bytes().all(|b| b.is_ascii_hexdigit())
            {
                if options.graph && !line.trim().is_empty() {
                    rows.push(GitLogRow::Connector(line.to_string()));
                }
                continue;
            }
            commits.push(GitCommit {
                oid: fields[0].to_string(),
                parents: fields[1].split_whitespace().map(str::to_string).collect(),
                subject: fields[2].to_string(),
                author: fields[3].to_string(),
                date: fields[4].to_string(),
                decorations: if options.decorate {
                    fields[5]
                        .split(", ")
                        .filter(|s| !s.is_empty())
                        .map(str::to_string)
                        .collect()
                } else {
                    Vec::new()
                },
                graph_prefix: graph_prefix.to_string(),
            });
            rows.push(GitLogRow::Commit(fields[0].to_string()));
        }
        let mut seen = std::collections::HashSet::new();
        commits.retain(|commit| seen.insert(commit.oid.clone()));
        let has_more = commits.len() > size;
        let retained: std::collections::HashSet<_> =
            commits.iter().take(size).map(|c| c.oid.clone()).collect();
        commits.truncate(size);
        rows.retain(|row| match row {
            GitLogRow::Commit(oid) => retained.contains(oid),
            GitLogRow::Connector(_) => true,
        });
        if let Some(last) = rows
            .iter()
            .rposition(|row| matches!(row, GitLogRow::Commit(_)))
        {
            rows.truncate(last + 1);
        }
        Ok(GitLogPage {
            commits,
            has_more,
            rows,
        })
    }

    /// Fetch one revision's full message, parents and per-file diffs.
    ///
    /// The message comes from the commit object, not the log subject, and each
    /// file entry is parsed at this boundary through [`patch`], so callers never
    /// read or re-parse rendered text. A merge is diffed against its first
    /// parent.
    pub fn revision_detail(&self, oid: &str) -> Result<RevisionData> {
        let meta = self.run(&[
            "show",
            "-s",
            "--no-color",
            "--format=%H%x00%P%x00%an <%ae>%x00%aI%x00%B%x00",
            "--end-of-options",
            oid,
        ])?;
        let fields: Vec<&str> = meta.split('\0').collect();
        if fields.len() < 5
            || fields[0].len() < 40
            || !fields[0].bytes().all(|b| b.is_ascii_hexdigit())
        {
            return Err(Error::new("unexpected git output for a revision"));
        }
        let diff = self.run(&[
            "-c",
            "core.quotepath=false",
            "diff-tree",
            "--no-commit-id",
            "--patch",
            "--root",
            "--first-parent",
            "--no-color",
            &format!("-U{}", self.diff_context),
            "--end-of-options",
            fields[0],
        ])?;
        let files = Self::parse_diff_sections(&diff)?;
        Ok(RevisionData {
            oid: fields[0].to_string(),
            parents: fields[1].split_whitespace().map(str::to_string).collect(),
            message: fields[4].to_string(),
            author: fields[2].to_string(),
            date: fields[3].to_string(),
            files,
        })
    }

    /// Read `path`'s committed content at `revision` from the Git object store.
    ///
    /// The content always comes from the object named by the revision, never the
    /// worktree, so a modified or deleted working file leaves it unchanged. An
    /// unresolvable revision, a path absent from that revision, or a path that
    /// names something other than a blob is reported as a readable [`Error`]
    /// message.
    pub fn file_at_revision(&self, revision: &str, path: &str) -> Result<String> {
        if path.is_empty() {
            return Err(Error::new(
                "The `file-at-revision` view requires a non-empty `path`.",
            ));
        }
        let tree = self
            .run(&[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{revision}^{{tree}}"),
            ])
            .map_err(|_| Error::new(format!("Revision `{revision}` cannot be resolved.")))?;
        let tree = tree.trim();
        let object = self
            .run(&[
                "rev-parse",
                "--verify",
                "--end-of-options",
                &format!("{tree}:{path}"),
            ])
            .map_err(|_| {
                Error::new(format!(
                    "Path `{path}` does not exist at revision `{revision}`."
                ))
            })?;
        let object = object.trim().to_string();
        let kind = self.run(&["cat-file", "-t", &object])?;
        if kind.trim() != "blob" {
            return Err(Error::new(format!(
                "`{path}` at revision `{revision}` is not a file."
            )));
        }
        self.run(&["cat-file", "blob", &object])
    }

    /// Parse one `diff --git` section emitted by `git diff-tree` or `git diff`.
    fn revision_file(section: &str) -> Result<FileDiff> {
        patch::parse_file_diff(section)
            .ok_or_else(|| Error::new("unexpected git diff output for a revision"))
    }

    /// Split a multi-file patch into one parsed [`FileDiff`] per file.
    fn parse_diff_sections(diff: &str) -> Result<Vec<FileDiff>> {
        let mut files = Vec::new();
        let mut section = String::new();
        for line in diff.split_inclusive('\n') {
            if line.starts_with("diff --git ") && !section.is_empty() {
                files.push(Self::revision_file(&section)?);
                section.clear();
            }
            section.push_str(line);
        }
        if !section.trim().is_empty() {
            files.push(Self::revision_file(&section)?);
        }
        Ok(files)
    }

    /// Parsed per-file diff between two endpoints.
    ///
    /// `three_dot` selects `from...to` (changes since the merge base) instead
    /// of `from..to` (the two endpoint trees). Both endpoints are resolved to
    /// commit object IDs first, so the comparison is explicit and cannot be
    /// read as an option.
    pub fn range_diff(&self, from: &str, to: &str, three_dot: bool) -> Result<Vec<FileDiff>> {
        let left = self.resolve_commit(from)?;
        let right = self.resolve_commit(to)?;
        let separator = if three_dot { "..." } else { ".." };
        let spec = format!("{left}{separator}{right}");
        let unified = format!("-U{}", self.diff_context);
        let diff = self.run(&[
            "-c",
            "core.quotepath=false",
            "diff",
            "--patch",
            "--no-color",
            "--no-ext-diff",
            unified.as_str(),
            &spec,
        ])?;
        Self::parse_diff_sections(&diff)
    }

    /// Resolve a revision expression to its full commit object ID.
    pub fn resolve_commit(&self, revision: &str) -> Result<String> {
        let value = self.run(&[
            "rev-parse",
            "--verify",
            "--end-of-options",
            &format!("{revision}^{{commit}}"),
        ])?;
        Ok(value.trim().to_string())
    }

    /// Stable identity for the selected worktree and Git directory.
    pub fn repository_identity(&self) -> Result<String> {
        Ok(format!(
            "{}\0{}",
            crate::path::canonical(&self.root)?.display(),
            crate::path::canonical(&self.git_dir)?.display()
        ))
    }

    /// Identify HEAD by its resolved commit and exact symbolic ref, or detached state.
    pub fn head_identity(&self) -> Result<(String, Option<String>)> {
        let commit = self.resolve_commit("HEAD")?;
        let reference = self
            .run(&["symbolic-ref", "--quiet", "HEAD"])
            .ok()
            .map(|value| value.trim().to_owned());
        Ok((commit, reference))
    }

    /// Capture exact index bytes and require a clean, operation-free worktree.
    pub fn rebase_launch_preconditions(&self) -> Result<(String, String)> {
        if self.rebase_state()?.is_some() {
            return Err(Error::new(
                "cannot prepare rebase while a Git operation is in progress",
            ));
        }
        let status = self.run(&["status", "--porcelain", "--untracked-files=all"])?;
        if !status.is_empty() {
            return Err(Error::new(
                "cannot prepare rebase with staged, unstaged, or untracked changes",
            ));
        }
        let index = self.run(&["rev-parse", "--git-path", "index"])?;
        let path = PathBuf::from(index.trim());
        let path = if path.is_absolute() {
            path
        } else {
            self.root.join(path)
        };
        let bytes = std::fs::read(path)?;
        use sha2::{Digest, Sha256};
        let index = format!("{:x}", Sha256::digest(&bytes));
        let worktree = self.run(&["diff", "--binary", "HEAD", "--"])?;
        Ok((index, worktree))
    }

    /// Refuse an instant autosquash while another Git operation owns the worktree.
    fn ensure_instant_rebase_idle(&self) -> Result<()> {
        if self.git_dir.join("rebase-merge").exists()
            || self.git_dir.join("rebase-apply").exists()
            || self.git_dir.join("sequencer").exists()
            || [
                "MERGE_HEAD",
                "CHERRY_PICK_HEAD",
                "REVERT_HEAD",
                "BISECT_LOG",
            ]
            .iter()
            .any(|name| self.git_dir.join(name).exists())
        {
            return Err(Error::new(
                "cannot prepare instant autosquash while a Git operation is in progress",
            ));
        }
        Ok(())
    }

    /// Capture exact staged state after refusing repository state an instant rebase cannot own.
    pub(crate) fn instant_rebase_preconditions(&self) -> Result<InstantRebaseState> {
        self.ensure_instant_rebase_idle()?;
        let status = self.status_listing()?;
        if !status.untracked.is_empty() {
            return Err(Error::new(
                "cannot prepare instant autosquash with untracked files",
            ));
        }
        if !status.unstaged.is_empty() {
            return Err(Error::new(
                "cannot prepare instant autosquash with tracked unstaged changes",
            ));
        }
        if status.staged.is_empty() {
            return Err(Error::new("instant autosquash requires a staged change"));
        }
        let staged_patch = self.run(&["diff", "--cached", "--binary", "HEAD", "--"])?;
        if staged_patch.is_empty() {
            return Err(Error::new("instant autosquash requires a staged change"));
        }
        let index = self.run(&["rev-parse", "--git-path", "index"])?;
        let path = PathBuf::from(index.trim());
        let path = if path.is_absolute() {
            path
        } else {
            self.root.join(path)
        };
        use sha2::{Digest, Sha256};
        let index = format!("{:x}", Sha256::digest(std::fs::read(path)?));
        Ok(InstantRebaseState {
            index,
            staged_patch,
        })
    }

    /// Capture exact clean state for a message-only reword of a past commit.
    ///
    /// A reword marker carries no content, so unlike fixup and squash it
    /// requires a clean index and worktree rather than a staged change.
    pub(crate) fn instant_reword_preconditions(&self) -> Result<InstantRebaseState> {
        self.ensure_instant_rebase_idle()?;
        let status = self.status_listing()?;
        if !status.untracked.is_empty() {
            return Err(Error::new(
                "cannot reword a past commit with untracked files",
            ));
        }
        if !status.unstaged.is_empty() {
            return Err(Error::new(
                "cannot reword a past commit with tracked unstaged changes",
            ));
        }
        if !status.staged.is_empty() {
            return Err(Error::new(
                "cannot reword a past commit with staged changes",
            ));
        }
        let index = self.run(&["rev-parse", "--git-path", "index"])?;
        let path = PathBuf::from(index.trim());
        let path = if path.is_absolute() {
            path
        } else {
            self.root.join(path)
        };
        use sha2::{Digest, Sha256};
        let index = format!("{:x}", Sha256::digest(std::fs::read(path)?));
        Ok(InstantRebaseState {
            index,
            staged_patch: String::new(),
        })
    }

    /// Launch Git's interactive rebase using a validated external todo plan.
    /// Launch interactive rebase with either an exact prepared todo or Git-preserved autosquash todo.
    pub fn launch_interactive_rebase(
        &self,
        base: &str,
        plan: Option<&[u8]>,
        policy: crate::rebase_sequence_editor::SequenceEditorPolicy,
        executable: &Path,
    ) -> Result<()> {
        self.launch_interactive_rebase_with_env(base, plan, policy, executable, &[], &[])
    }

    /// Launch interactive rebase with editor variables inherited by Git's replay callbacks.
    ///
    /// `arguments` are extra `git rebase` options already validated by their caller.
    pub fn launch_interactive_rebase_with_env(
        &self,
        base: &str,
        plan: Option<&[u8]>,
        policy: crate::rebase_sequence_editor::SequenceEditorPolicy,
        executable: &Path,
        editor_env: &[(&str, &str)],
        arguments: &[String],
    ) -> Result<()> {
        let directory = tempfile::Builder::new()
            .prefix("magit-lsp-rebase-")
            .tempdir()?;
        let plan_path = if let Some(plan) = plan {
            let path = directory.path().join("todo plan");
            std::fs::write(&path, plan)?;
            Some(path)
        } else {
            None
        };
        let editor = crate::rebase_sequence_editor::command_for(executable, policy);
        let plan_path = plan_path.map(|path| path.to_string_lossy().into_owned());
        let mut command_args = vec![
            "-c",
            if policy == crate::rebase_sequence_editor::SequenceEditorPolicy::PreserveAutosquash {
                "rebase.autoSquash=true"
            } else {
                "rebase.autoSquash=false"
            },
            "rebase",
            "--interactive",
        ];
        if policy == crate::rebase_sequence_editor::SequenceEditorPolicy::PreserveAutosquash {
            command_args.push("--autosquash");
        } else {
            command_args.push("--no-autosquash");
        }
        command_args.extend(arguments.iter().map(String::as_str));
        command_args.push(base);
        let args = command_args;
        let mut env = vec![("GIT_SEQUENCE_EDITOR", editor.as_str())];
        env.extend_from_slice(editor_env);
        if let Some(path) = plan_path.as_deref() {
            env.push((crate::rebase_sequence_editor::PLAN_FILE_ENV, path));
        }
        let started = Instant::now();
        let mut command = git_command(&self.root, &args, Stdio::null(), &env);
        let out = runner::run_owned(&mut command, None)
            .map_err(|error| Error::new(format!("failed to run git: {error}")))?;
        let status = out
            .status
            .ok_or_else(|| Error::new("git command was cancelled; process reap is incomplete"))?;
        log_finished(
            &self.root,
            &args,
            status,
            started.elapsed(),
            &out.stdout,
            &out.stderr,
        );
        if !status.success() {
            return Err(Error::git(GitFailure::from_output(
                &args,
                status,
                &out.stderr,
            )));
        }
        Ok(())
    }

    /// Verify exact autosquash marker subject, identity, and expected captured HEAD parent.
    pub fn verify_autosquash_marker(
        &self,
        marker: &str,
        expected_parent: &str,
        expected_subject: &str,
    ) -> Result<()> {
        let head = self.run(&["rev-parse", "HEAD"])?;
        let parent = self.run(&["rev-parse", &format!("{marker}^")])?;
        let subject = self.run(&["show", "-s", "--format=%s", marker])?;
        let subject = subject.strip_suffix('\n').unwrap_or(&subject);
        if head.trim() != marker || parent.trim() != expected_parent || subject != expected_subject
        {
            return Err(Error::new(
                "created autosquash marker does not match captured target and HEAD",
            ));
        }
        Ok(())
    }

    /// Return full commit IDs after an exclusive base, rejecting non-linear history.
    pub fn linear_replay_membership(&self, base: &str, head: &str) -> Result<Vec<String>> {
        let ancestry = self.run(&["merge-base", "--is-ancestor", base, head]);
        if ancestry.is_err() {
            return Err(Error::new("selected base is not an ancestor of HEAD"));
        }
        let output = self.run(&[
            "rev-list",
            "--reverse",
            "--topo-order",
            "--parents",
            &format!("{base}..{head}"),
        ])?;
        let mut result = Vec::new();
        let mut expected_parent = base;
        for line in output.lines() {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            if fields.len() != 2 || fields[1] != expected_parent {
                return Err(Error::new(
                    "selected range is not a supported linear history",
                ));
            }
            result.push(fields[0].to_owned());
            expected_parent = fields[0];
        }
        if expected_parent != head {
            return Err(Error::new("selected range does not end at captured HEAD"));
        }
        Ok(result)
    }

    /// Return full commit IDs after an exclusive `base` in topological order,
    /// each with its parent IDs, allowing merge commits in the range.
    pub fn replay_commits_with_parents(
        &self,
        base: &str,
        head: &str,
    ) -> Result<Vec<(String, Vec<String>)>> {
        let ancestry = self.run(&["merge-base", "--is-ancestor", base, head]);
        if ancestry.is_err() {
            return Err(Error::new("selected base is not an ancestor of HEAD"));
        }
        let output = self.run(&[
            "rev-list",
            "--reverse",
            "--topo-order",
            "--parents",
            &format!("{base}..{head}"),
        ])?;
        let mut result = Vec::new();
        for line in output.lines() {
            let mut fields = line.split_whitespace();
            let Some(oid) = fields.next() else {
                continue;
            };
            result.push((oid.to_owned(), fields.map(str::to_owned).collect()));
        }
        if result.last().map(|(oid, _)| oid.as_str()) != Some(head) {
            return Err(Error::new("selected range does not end at captured HEAD"));
        }
        Ok(result)
    }

    /// Resolve ordered hexadecimal todo tokens in one batch to per-token outcomes.
    pub fn resolve_todo_commits(&self, tokens: &[String]) -> Result<Vec<Result<String>>> {
        for (index, token) in tokens.iter().enumerate() {
            if token.len() < 4 || !token.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                return Err(Error::new(format!(
                    "todo batch row {} identity must be at least four hexadecimal characters",
                    index + 1
                )));
            }
        }
        let input = tokens
            .iter()
            .map(|token| format!("{token}\n"))
            .collect::<String>();
        let output = self.command_with_input(
            &["cat-file", "--batch-check=%(objectname) %(objecttype)"],
            input.as_bytes(),
        )?;
        decode_todo_commit_batch(&output, tokens.len())
    }

    /// Read the subject belonging to a validated commit object ID.
    pub fn commit_subject(&self, oid: &str) -> Result<String> {
        self.run(&["show", "-s", "--format=%s", oid])
            .map(|subject| subject.trim_end().to_string())
    }

    /// Read the full message belonging to a validated commit object ID.
    pub fn commit_message(&self, oid: &str) -> Result<String> {
        self.run(&["show", "-s", "--format=%B", oid])
    }

    /// Whether `value` resolves to a revision in this repository.
    pub fn verify_revision(&self, value: &str) -> bool {
        self.run(&["rev-parse", "--verify", "--end-of-options", value])
            .is_ok()
    }

    /// Whether `value` names a configured remote.
    pub fn verify_remote(&self, value: &str) -> bool {
        self.run(&["remote", "get-url", value]).is_ok()
    }

    /// Whether `value` resolves as a revision or names a configured remote.
    pub fn verify_ref_or_remote(&self, value: &str) -> bool {
        self.verify_revision(value) || self.verify_remote(value)
    }

    /// Every local branch, remote-tracking branch and tag name.
    pub fn ref_names(&self) -> Result<Vec<String>> {
        let output = self.run(&[
            "for-each-ref",
            "--format=%(refname:short)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ])?;
        Ok(output
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect())
    }

    /// Every local branch, remote-tracking branch and tag with its commit.
    ///
    /// An annotated tag resolves through its peeled object, so `oid` always
    /// names a commit the revision view can load.
    pub fn ref_details(&self) -> Result<Vec<RefEntry>> {
        let output = self.run(&[
            "for-each-ref",
            "--format=%(refname)%00%(refname:short)%00%(if)%(*objectname)%(then)%(*objectname)%(else)%(objectname)%(end)",
            "refs/heads",
            "refs/remotes",
            "refs/tags",
        ])?;
        Ok(output
            .lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| {
                let mut fields = line.split('\0');
                let full_name = fields.next()?.trim().to_string();
                let name = fields.next()?.trim().to_string();
                let oid = fields.next()?.trim().to_string();
                Some(RefEntry {
                    full_name,
                    name,
                    oid,
                })
            })
            .collect())
    }

    /// Every HEAD reflog entry, newest first.
    ///
    /// Each entry carries the full commit object ID so callers open revisions by
    /// identity; the selector is only a display label.
    pub fn reflog_entries(&self) -> Result<Vec<ReflogEntry>> {
        self.reflog_entries_with_ref(None)
    }

    /// Every reflog entry for `reference`, newest first.
    ///
    /// `reference` is forwarded to Git after the format options. An option-like
    /// value is refused here so user text can never select a different `git
    /// reflog` mode.
    pub fn reflog_entries_for_ref(&self, reference: &str) -> Result<Vec<ReflogEntry>> {
        Self::reject_option_like("ref", reference)?;
        self.reflog_entries_with_ref(Some(reference))
    }

    /// Read the reflog for `reference`, or HEAD when it is `None`.
    fn reflog_entries_with_ref(&self, reference: Option<&str>) -> Result<Vec<ReflogEntry>> {
        let mut args = vec!["reflog", "--format=%H%x00%gD%x00%gs"];
        if let Some(reference) = reference {
            args.push(reference);
        }
        let output = match self.run(&args) {
            Ok(output) => output,
            Err(error) => {
                // An unborn repository has no HEAD and so no reflog; it lists no
                // entries instead of surfacing Git's "no commits yet" failure.
                if reference.is_none() && !self.head_present()? {
                    return Ok(Vec::new());
                }
                return Err(error);
            }
        };
        Ok(output
            .lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| {
                let mut fields = line.split('\0');
                let oid = fields.next()?.trim().to_string();
                let selector = fields.next()?.trim().to_string();
                let subject = fields.next()?.trim().to_string();
                Some(ReflogEntry {
                    oid,
                    selector,
                    subject,
                })
            })
            .collect())
    }

    /// Commits `head` has that `upstream` does not, one entry per `git cherry` line.
    ///
    /// `upstream` and `head` are resolved by Git itself when omitted: the
    /// current branch's upstream and `HEAD`. An option-like argument is refused
    /// here so user text can never select a different `git cherry` mode.
    /// `patch_equivalent` is `true` for a `-` line (an equivalent patch is
    /// already upstream) and `false` for a `+` line (the patch is missing).
    pub fn cherry(&self, upstream: Option<&str>, head: Option<&str>) -> Result<Vec<CherryEntry>> {
        if let Some(upstream) = upstream {
            Self::reject_option_like("upstream", upstream)?;
        }
        if let Some(head) = head {
            Self::reject_option_like("head", head)?;
        }
        let upstream = upstream.unwrap_or("@{upstream}");
        // `-v` adds the subject; without it Git prints only the sign and hash.
        let mut args = vec!["cherry", "--no-abbrev", "-v", upstream];
        if let Some(head) = head {
            args.push(head);
        }
        let output = self.run(&args)?;
        Ok(output
            .lines()
            .filter_map(|line| {
                let mut fields = line.splitn(3, ' ');
                let patch_equivalent = match fields.next()? {
                    "+" => false,
                    "-" => true,
                    _ => return None,
                };
                let oid = fields.next()?.trim().to_string();
                let subject = fields.next().unwrap_or("").trim().to_string();
                Some(CherryEntry {
                    oid,
                    subject,
                    patch_equivalent,
                })
            })
            .collect())
    }

    /// Commits that touched `start..=end` of `path`, newest first.
    ///
    /// A range Git cannot walk - an unborn branch, a path absent from history or
    /// a line past the file end - has no history to report, so it yields an
    /// empty list and the view renders its message row rather than an error.
    pub fn line_history(&self, path: &str, start: u64, end: u64) -> Result<Vec<LineHistoryEntry>> {
        let range = format!("{start},{end}:{path}");
        let output = match self.run(&["log", "-s", "--format=%H%x00%s", "-L", &range]) {
            Ok(output) => output,
            Err(_) => return Ok(Vec::new()),
        };
        Ok(output
            .lines()
            .filter(|line| !line.trim().is_empty())
            .filter_map(|line| {
                let mut fields = line.split('\0');
                let oid = fields.next()?.trim().to_string();
                let subject = fields.next()?.trim().to_string();
                Some(LineHistoryEntry { oid, subject })
            })
            .collect())
    }

    /// Annotate every line of `path` at `revision` (default the worktree file).
    ///
    /// Porcelain output carries each line's commit, author, date and summary in
    /// one pass. A target Git cannot blame - an unborn branch, an untracked
    /// path, or a revision where the path is absent - has nothing to annotate,
    /// so it yields an empty list and the view renders its message row rather
    /// than an error, mirroring [`Self::line_history`].
    pub fn blame(&self, path: &str, revision: Option<&str>) -> Result<Vec<BlameLine>> {
        if let Some(revision) = revision {
            Self::reject_option_like("revision", revision)?;
        }
        let mut args = vec!["blame", "--porcelain"];
        if let Some(revision) = revision {
            args.push(revision);
        }
        args.push("--");
        args.push(path);
        let output = match self.run(&args) {
            Ok(output) => output,
            Err(_) => return Ok(Vec::new()),
        };
        Ok(parse_blame_porcelain(&output))
    }

    /// Every configured remote name.
    pub fn remote_names(&self) -> Result<Vec<String>> {
        let output = self.run(&["remote"])?;
        Ok(output
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_string)
            .collect())
    }

    /// Compute the full status with every file's diff hunks.
    ///
    /// Views that hide bodies use [`Self::status_listing`] and load hunks only
    /// for visible files with [`Self::file_hunks`].
    pub fn status(&self) -> Result<Status> {
        let mut status = self.status_listing()?;
        for file in &mut status.staged {
            file.hunks = self.file_hunks(&file.path, true)?;
        }
        for file in &mut status.unstaged {
            file.hunks = self.file_hunks(&file.path, false)?;
        }
        Ok(status)
    }

    /// Compute the status without reading any file's diff.
    pub fn status_listing(&self) -> Result<Status> {
        let options = crate::config::LoadOptions {
            repo_path: Some(self.root.clone()),
            ..Default::default()
        };
        let policy = crate::config::load_config(&options)
            .map(|config| config.presentation_files)
            .unwrap_or_else(|_| vec![".magit".to_owned()]);
        self.status_listing_excluding(&policy)
    }

    /// Set or clear Git's skip-worktree bit for explicitly selected tracked paths.
    pub fn set_skip_worktree(&self, paths: &[&str], enabled: bool) -> Result<()> {
        self.set_index_flag(paths, enabled, "--skip-worktree", "--no-skip-worktree")
    }

    /// Set or clear Git's assume-unchanged bit for explicitly selected tracked paths.
    pub fn set_assume_unchanged(&self, paths: &[&str], enabled: bool) -> Result<()> {
        self.set_index_flag(
            paths,
            enabled,
            "--assume-unchanged",
            "--no-assume-unchanged",
        )
    }

    fn set_index_flag(&self, paths: &[&str], enabled: bool, set: &str, clear: &str) -> Result<()> {
        if paths.is_empty() {
            return Err(Error::new("at least one tracked path is required"));
        }
        let mut literals = Vec::with_capacity(paths.len());
        for path in paths {
            let p = Path::new(path);
            if path.is_empty()
                || p.is_absolute()
                || p.components()
                    .any(|c| matches!(c, std::path::Component::ParentDir))
            {
                return Err(Error::new(format!("invalid tracked path: {path}")));
            }
            if self
                .run(&[
                    "--literal-pathspecs",
                    "ls-files",
                    "--error-unmatch",
                    "-z",
                    "--",
                    path,
                ])
                .is_err()
            {
                return Err(Error::new(format!("path is not tracked: {path}")));
            }
            literals.push(path.to_string());
        }
        let mut owned = vec![
            "--literal-pathspecs".to_string(),
            "update-index".to_string(),
            if enabled { set } else { clear }.to_string(),
            "--".to_string(),
        ];
        owned.extend(literals);
        let args = owned.iter().map(String::as_str).collect::<Vec<_>>();
        self.run(&args)?;
        Ok(())
    }

    /// Read status while excluding configured presentation-document basenames.
    pub fn status_listing_excluding(&self, presentation_files: &[String]) -> Result<Status> {
        let repo_path = self.root.to_string_lossy().into_owned();
        // `-z` keeps paths verbatim; `--no-optional-locks` keeps a read from
        // taking the index lock away from a concurrent mutation.
        let raw = self.run(&[
            "--no-optional-locks",
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
        ])?;
        let mut status = self.parse_status(&raw, repo_path, presentation_files)?;
        self.resolve_header_refs(&mut status);
        status.stashes = self.list_stashes()?;
        self.read_commit_sections(&mut status);
        // HEAD presence answers the same for every entry of this read, and the
        // porcelain branch header already carries it, so no per-file
        // `rev-parse --verify HEAD` spawn is needed.
        let head_present = status.head.is_some();
        for file in status
            .staged
            .iter_mut()
            .chain(&mut status.unstaged)
            .chain(&mut status.untracked)
        {
            file.mutation_identity = Some(self.file_mutation_identity_in(
                &file.path,
                file.orig_path.as_deref(),
                true,
                head_present,
            )?);
        }
        Ok(status)
    }

    /// List stash entries oldest-last as `git stash list` reports them.
    ///
    /// Records carry the stash commit (the stable identity), the positional
    /// `stash@{n}` name and the message, separated by unit/record separators
    /// so messages with spaces or newlines cannot shift the fields.
    pub fn list_stashes(&self) -> Result<Vec<StashEntry>> {
        let raw = self.run(&[
            "--no-optional-locks",
            "stash",
            "list",
            "--format=%H%x1f%gd%x1f%s%x1e",
        ])?;
        Ok(raw
            .split('\x1e')
            .filter_map(|record| {
                let record = record.strip_prefix('\n').unwrap_or(record);
                let (commit, rest) = record.split_once('\x1f')?;
                let (name, message) = rest.split_once('\x1f')?;
                if commit.is_empty() || name.is_empty() {
                    return None;
                }
                Some(StashEntry {
                    commit: commit.to_string(),
                    name: name.to_string(),
                    message: message.to_string(),
                })
            })
            .collect())
    }

    /// Resolve a stash entry's stable commit to the positional name Git prints
    /// now, so a mutation never acts on an index stored before a renumbering.
    fn stash_name(&self, commit: &str) -> Result<String> {
        self.list_stashes()?
            .into_iter()
            .find(|entry| entry.commit == commit)
            .map(|entry| entry.name)
            .ok_or_else(|| {
                Error::new("That stash entry is no longer available; refresh and try again.")
            })
    }

    /// Apply the stash entry named by its stable commit, keeping it in the list.
    pub fn stash_apply(&self, commit: &str) -> Result<()> {
        let name = self.stash_name(commit)?;
        self.run(&["stash", "apply", &name]).map(|_| ())
    }

    /// Pop the stash entry named by its stable commit. Git removes the entry
    /// only after a clean apply; a conflict leaves it in place.
    pub fn stash_pop(&self, commit: &str) -> Result<()> {
        let name = self.stash_name(commit)?;
        self.run(&["stash", "pop", &name]).map(|_| ())
    }

    /// Drop the stash entry named by its stable commit.
    pub fn stash_drop(&self, commit: &str) -> Result<()> {
        let name = self.stash_name(commit)?;
        self.run(&["stash", "drop", &name]).map(|_| ())
    }

    /// Whether the index currently has unmerged entries, i.e. a failed apply
    /// or pop left conflicts for the user instead of a clean result.
    pub fn has_unmerged_paths(&self) -> Result<bool> {
        Ok(!self
            .run(&["diff", "--name-only", "--diff-filter=U"])?
            .trim()
            .is_empty())
    }

    /// Create `branch` at the stash entry's base commit and apply the entry
    /// there. Git drops the entry only when the stash name applies cleanly.
    pub fn stash_branch(&self, commit: &str, branch: &str) -> Result<()> {
        let name = self.stash_name(commit)?;
        let branch = self.validate_branch_name(branch)?;
        self.run(&["stash", "branch", &branch, &name]).map(|_| ())
    }

    /// Capture blobs/modes for both endpoints, optionally including non-following
    /// worktree content. Unstage authorization does not inspect the worktree.
    pub fn file_mutation_identity(
        &self,
        path: &str,
        original: Option<&str>,
        worktree: bool,
    ) -> Result<FileMutationIdentity> {
        let head_present = self.head_present()?;
        self.file_mutation_identity_in(path, original, worktree, head_present)
    }

    /// Whether `HEAD` resolves to a commit, probed once per caller.
    ///
    /// Absence is the quiet exit-1 failure of `rev-parse --verify --quiet`; any
    /// other failure propagates.
    fn head_present(&self) -> Result<bool> {
        match self.run(&["rev-parse", "--verify", "--quiet", "HEAD"]) {
            Ok(_) => Ok(true),
            Err(error)
                if error
                    .git
                    .as_ref()
                    .is_some_and(|failure| failure.exit_code == 1 && failure.stderr.is_empty()) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    /// Capture identities for one endpoint with a HEAD-presence answer in hand.
    ///
    /// `head_present` is repository-global, so [`Self::status_listing_excluding`]
    /// answers it once from the porcelain branch header and reuses it for every
    /// entry and rename origin. The `ls-tree`/`ls-files` lookups stay per path:
    /// both are pathspec lookups whose directory-descendant and per-path
    /// semantics a batched query would change.
    fn file_mutation_identity_in(
        &self,
        path: &str,
        original: Option<&str>,
        worktree: bool,
        head_present: bool,
    ) -> Result<FileMutationIdentity> {
        let head = if head_present {
            self.run(&["ls-tree", "-r", "-z", "HEAD", "--", path])?
        } else {
            String::new()
        };
        let literal = format!(":(literal){path}");
        let index = self.run(&["ls-files", "--stage", "-z", "--", &literal])?;
        let original = original
            .map(|origin| {
                self.file_mutation_identity_in(origin, None, worktree, head_present)
                    .map(|identity| (origin.to_string(), Box::new(identity)))
            })
            .transpose()?;
        let worktree = if worktree {
            worktree_identity(&self.root.join(path))?
        } else {
            String::new()
        };
        Ok(FileMutationIdentity {
            head,
            index,
            worktree,
            original,
        })
    }

    fn parse_status(
        &self,
        raw: &str,
        repo_path: String,
        presentation_files: &[String],
    ) -> Result<Status> {
        let mut status = Status::empty(repo_path);

        let mut tokens = raw.split('\0');
        while let Some(token) = tokens.next() {
            if token.is_empty() {
                continue;
            }
            if let Some(header) = token.strip_prefix("# ") {
                self.read_branch_header(&mut status, header);
                continue;
            }
            match token.as_bytes()[0] {
                b'1' | b'2' => {
                    let renamed = token.as_bytes()[0] == b'2';
                    // A rename record ends with a second NUL-separated path.
                    let fields = token
                        .splitn(if renamed { 10 } else { 9 }, ' ')
                        .collect::<Vec<_>>();
                    let path = fields.last().copied().unwrap_or("");
                    let xy = fields.get(1).copied().unwrap_or("..");
                    let orig_path = renamed.then(|| tokens.next().unwrap_or("").to_string());
                    self.push_entry(&mut status, xy, path, orig_path)?;
                }
                b'u' => {
                    let fields = token.splitn(11, ' ').collect::<Vec<_>>();
                    let path = fields.last().copied().unwrap_or("");
                    // Unmerged paths need conflict resolution, not staging; the
                    // section is surfaced as `U` without hunks for now.
                    status.unstaged.push(FileEntry {
                        path: path.to_string(),
                        status: "U".to_string(),
                        orig_path: None,
                        hunks: Vec::new(),
                        mutation_identity: None,
                    });
                }
                b'?' => {
                    if let Some(path) = token.strip_prefix("? ") {
                        // Plain presentation documents are editor state, not repository content.
                        if crate::config::is_presentation_file(Path::new(path), presentation_files)
                        {
                            continue;
                        }
                        status.untracked.push(FileEntry {
                            path: path.to_string(),
                            status: "?".to_string(),
                            orig_path: None,
                            hunks: Vec::new(),
                            mutation_identity: None,
                        });
                    }
                }
                // Ignored entries are not part of the status view.
                _ => {}
            }
        }

        Ok(status)
    }

    fn read_branch_header(&self, status: &mut Status, header: &str) {
        if let Some(oid) = header.strip_prefix("branch.oid ") {
            if oid != "(initial)" {
                status.head = Some(oid.to_string());
            }
        } else if let Some(head) = header.strip_prefix("branch.head ") {
            status.branch = if head == "(detached)" {
                "HEAD".to_string()
            } else {
                head.to_string()
            };
        } else if let Some(upstream) = header.strip_prefix("branch.upstream ") {
            status.upstream = Some(upstream.to_string());
        } else if let Some(counts) = header.strip_prefix("branch.ab ") {
            for count in counts.split_whitespace() {
                if let Some(ahead) = count.strip_prefix('+') {
                    status.ahead = ahead.parse().ok();
                } else if let Some(behind) = count.strip_prefix('-') {
                    status.behind = behind.parse().ok();
                }
            }
        }
    }

    fn push_entry(
        &self,
        status: &mut Status,
        xy: &str,
        path: &str,
        orig_path: Option<String>,
    ) -> Result<()> {
        let bytes = xy.as_bytes();
        if let Some(staged) = side_status(bytes.first().copied()) {
            status.staged.push(FileEntry {
                path: path.to_string(),
                status: staged,
                orig_path: orig_path.clone(),
                hunks: Vec::new(),
                mutation_identity: None,
            });
        }
        if let Some(unstaged) = side_status(bytes.get(1).copied()) {
            status.unstaged.push(FileEntry {
                path: path.to_string(),
                status: unstaged,
                orig_path,
                hunks: Vec::new(),
                mutation_identity: None,
            });
        }
        Ok(())
    }

    /// Unified diff of the unstaged changes to `path` (index vs working tree).
    pub fn diff_unstaged(&self, path: &str) -> Result<String> {
        let origin = self.rename_origin(path, false)?;
        self.diff_side(path, false, origin.as_deref())
    }

    /// Unified diff of the staged changes to `path` (HEAD vs index).
    pub fn diff_staged(&self, path: &str) -> Result<String> {
        let origin = self.rename_origin(path, true)?;
        self.diff_side(path, true, origin.as_deref())
    }

    /// Diff one side of `path`, including `origin` when it is a rename side.
    ///
    /// Path limiting disables Git's rename detection, so a rename pair has to
    /// be passed to `git diff` together or it looks like a new file. Callers
    /// pass the origin from [`Self::rename_origin`] or a snapshot-scoped
    /// [`RenameOrigins`] lookup.
    fn diff_side(&self, path: &str, staged: bool, origin: Option<&str>) -> Result<String> {
        record_diff_call(&self.root.join(path));
        let unified = format!("-U{}", self.diff_context);
        let mut args = vec!["-c", "core.quotepath=false", "diff"];
        if staged {
            args.push("--cached");
        }
        args.extend(["-M", unified.as_str(), "--"]);
        match origin {
            Some(origin) => {
                args.push(origin);
                args.push(path);
            }
            None => args.push(path),
        }
        self.run(&args)
    }

    /// Apply the whole hunk with `hunk_id` for `path`, targeting the index or
    /// the worktree.
    ///
    /// The diff is re-read first, so the hunk is located by content even when
    /// lines above it shifted since the status was rendered.
    fn hunk_op(&self, path: &str, hunk_id: &str, staged: bool, worktree: bool) -> Result<()> {
        let layout = self.file_layout(path, staged)?;
        let hunk = layout
            .hunks
            .iter()
            .find(|h| h.hunk.id == hunk_id)
            .ok_or_else(|| Error::hunk_not_found(path))?;
        let patch = format!("{}{}", layout.header, patch::full_hunk_patch(&hunk.hunk));
        if worktree {
            self.apply_worktree(&patch, true)
        } else {
            self.apply_index(&patch, staged)
        }
    }

    /// Stage the whole unstaged hunk with `hunk_id` for `path`.
    ///
    /// The diff is re-read first, so the hunk is located by content even when
    /// lines above it shifted since the status was rendered.
    pub fn stage_hunk(&self, path: &str, hunk_id: &str) -> Result<()> {
        self.hunk_op(path, hunk_id, false, false)
    }

    /// Unstage the whole staged hunk with `hunk_id` for `path`.
    pub fn unstage_hunk(&self, path: &str, hunk_id: &str) -> Result<()> {
        self.hunk_op(path, hunk_id, true, false)
    }

    /// Discard an unstaged hunk by its content-based identity.
    pub fn discard_hunk(&self, path: &str, hunk_id: &str) -> Result<()> {
        self.hunk_op(path, hunk_id, false, true)
    }

    /// Discard a document-line selection from the worktree without changing the index.
    pub fn discard_selection(&self, files: &[FileLayout], start: u32, end: u32) -> Result<bool> {
        let Selection::Ops(ops) = patch::normalise_selection(files, start, end) else {
            return Ok(false);
        };
        self.discard_selection_ops(files, &ops)
    }

    /// Discard identity-resolved operations using verified fresh diffs.
    pub fn discard_selection_ops(&self, files: &[FileLayout], ops: &[SelectionOp]) -> Result<bool> {
        if ops.is_empty() {
            return Ok(false);
        }
        for file in files {
            let file_ops: Vec<&SelectionOp> =
                ops.iter().filter(|op| op.path() == file.path).collect();
            if file_ops.is_empty() {
                continue;
            }
            if file_ops
                .iter()
                .any(|op| matches!(op, SelectionOp::WholeFile { .. }))
            {
                self.discard_file(&file.path)?;
                continue;
            }
            let mut body = String::new();
            for op in file_ops {
                let (hunk_id, lines) = match op {
                    SelectionOp::WholeHunk { hunk_id, .. } => {
                        let h = file
                            .hunks
                            .iter()
                            .find(|h| &h.hunk.id == hunk_id)
                            .ok_or_else(|| Error::hunk_not_found(&file.path))?;
                        body.push_str(&patch::full_hunk_patch(&h.hunk));
                        continue;
                    }
                    SelectionOp::Lines { hunk_id, lines, .. } => (hunk_id, lines),
                    SelectionOp::WholeFile { .. } => unreachable!(),
                };
                let hunk = file
                    .hunks
                    .iter()
                    .find(|h| &h.hunk.id == hunk_id)
                    .ok_or_else(|| Error::hunk_not_found(&file.path))?;
                body.push_str(&patch::selected_hunk_patch(&hunk.hunk, lines, true));
            }
            self.apply_worktree(&format!("{}{}", file.header, body), true)?;
        }
        Ok(true)
    }

    /// Discard all worktree changes for a path, preserving its index contents.
    pub fn discard_file(&self, path: &str) -> Result<()> {
        let status = self.status_listing()?;
        if status.untracked.iter().any(|file| file.path == path) {
            let full = self.root.join(path);
            let metadata = std::fs::symlink_metadata(&full)?;
            if metadata.is_dir() {
                std::fs::remove_dir_all(full)?;
            } else {
                std::fs::remove_file(full)?;
            }
            return Ok(());
        }
        self.run(&["restore", "--worktree", "--", path]).map(|_| ())
    }

    /// Discard all tracked worktree changes, leaving untracked files untouched.
    pub fn discard_all_unstaged(&self) -> Result<()> {
        self.run(&["restore", "--worktree", "--", "."])?;
        Ok(())
    }

    /// Remove every untracked path without changing tracked files.
    pub fn discard_all_untracked(&self) -> Result<()> {
        for file in self.status_listing()?.untracked {
            self.discard_file(&file.path)?;
        }
        Ok(())
    }

    /// Stage the lines in `start..=end` of the unstaged hunk with `hunk_id`.
    /// Returns `false` when the range contains no changed lines.
    pub fn stage_lines(&self, path: &str, hunk_id: &str, start: usize, end: usize) -> Result<bool> {
        self.apply_hunk_lines(path, hunk_id, start, end, false)
    }

    /// Unstage the lines in `start..=end` of the staged hunk with `hunk_id`.
    /// Returns `false` when the range contains no changed lines.
    pub fn unstage_lines(
        &self,
        path: &str,
        hunk_id: &str,
        start: usize,
        end: usize,
    ) -> Result<bool> {
        self.apply_hunk_lines(path, hunk_id, start, end, true)
    }

    /// Apply a document-line selection, one `git apply` per affected file.
    ///
    /// Returns `false` when the selection contains no changed lines.
    pub fn apply_selection(
        &self,
        files: &[FileLayout],
        start: u32,
        end: u32,
        reverse: bool,
    ) -> Result<bool> {
        let Selection::Ops(ops) = patch::normalise_selection(files, start, end) else {
            return Ok(false);
        };

        self.apply_selection_ops(files, &ops, reverse)
    }

    /// Apply identity-resolved operations using verified fresh diffs.
    pub fn apply_selection_ops(
        &self,
        files: &[FileLayout],
        ops: &[SelectionOp],
        reverse: bool,
    ) -> Result<bool> {
        if ops.is_empty() {
            return Ok(false);
        }
        for file in files {
            let file_ops: Vec<&SelectionOp> = ops
                .iter()
                .filter(|op| op.path() == file.path.as_str())
                .collect();
            if file_ops.is_empty() {
                continue;
            }
            if file_ops
                .iter()
                .any(|op| matches!(op, SelectionOp::WholeFile { .. }))
            {
                if reverse {
                    self.unstage_file(&file.path)?;
                } else {
                    self.stage_file(&file.path)?;
                }
                continue;
            }

            let mut body = String::new();
            let mut synthetic_header = false;
            for op in file_ops {
                match op {
                    SelectionOp::WholeHunk { hunk_id, .. } => {
                        let hunk = file
                            .hunks
                            .iter()
                            .find(|h| &h.hunk.id == hunk_id)
                            .ok_or_else(|| Error::hunk_not_found(&file.path))?;
                        body.push_str(&patch::full_hunk_patch(&hunk.hunk));
                    }
                    SelectionOp::Lines { hunk_id, lines, .. } => {
                        let hunk = file
                            .hunks
                            .iter()
                            .find(|h| &h.hunk.id == hunk_id)
                            .ok_or_else(|| Error::hunk_not_found(&file.path))?;
                        // A partial apply of a file creation or deletion needs
                        // a normal header instead of the original `/dev/null`.
                        if (reverse && patch::is_new_file(&hunk.hunk))
                            || (!reverse && patch::is_deleted_file(&hunk.hunk))
                        {
                            synthetic_header = true;
                        }
                        body.push_str(&patch::selected_hunk_patch(&hunk.hunk, lines, reverse));
                    }
                    SelectionOp::WholeFile { .. } => unreachable!(),
                }
            }
            let header = if synthetic_header {
                patch::synthetic_file_header(&file.path, false)
            } else {
                file.header.clone()
            };
            self.apply_index(&format!("{header}{body}"), reverse)?;
        }
        Ok(true)
    }

    fn apply_hunk_lines(
        &self,
        path: &str,
        hunk_id: &str,
        start: usize,
        end: usize,
        reverse: bool,
    ) -> Result<bool> {
        let layout = self.file_layout(path, reverse)?;
        let hunk = layout
            .hunks
            .iter()
            .find(|h| h.hunk.id == hunk_id)
            .ok_or_else(|| Error::hunk_not_found(path))?;
        let first_line = hunk.first_line;
        let len = hunk.hunk.lines.len();
        if len == 0 {
            return Ok(false);
        }
        let start = start.min(len - 1) as u32;
        let end = end.min(len - 1) as u32;
        let (start, end) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        self.apply_selection(&[layout], first_line + start, first_line + end, reverse)
    }

    /// Stage the entire file, including untracked files and rename pairs.
    pub fn stage_file(&self, path: &str) -> Result<()> {
        match self.rename_origin(path, false)? {
            Some(origin) => self.run(&["add", "--", origin.as_str(), path]).map(|_| ()),
            None => self.run(&["add", "--", path]).map(|_| ()),
        }
    }

    /// Unstage the entire file, leaving the working tree untouched.
    ///
    /// A staged rename is reset at both its old and new path so the pair leaves
    /// the index together.
    pub fn unstage_file(&self, path: &str) -> Result<()> {
        match self.rename_origin(path, true)? {
            Some(origin) => self.unstage_paths(&[origin.as_str(), path]),
            None => self.unstage_paths(&[path]),
        }
    }

    /// Rename and copy origins for one side of the working tree.
    ///
    /// `staged` compares HEAD against the index; the other side compares the
    /// index against the working tree. One whole-repository scan serves every
    /// file body of a render, which then looks its origin up in the returned
    /// map instead of rescanning; one-shot dispatch-time actions keep using
    /// [`Self::rename_origin`].
    pub fn rename_origins(&self, staged: bool) -> Result<RenameOrigins> {
        let mut args = vec!["diff"];
        if staged {
            args.push("--cached");
        }
        args.extend(["--name-status", "-z", "--find-renames"]);
        let raw = self.run(&args)?;
        let mut origins = HashMap::new();
        let mut tokens = raw.split('\0');
        while let Some(status) = tokens.next() {
            if status.is_empty() {
                continue;
            }
            let first = tokens.next().unwrap_or("");
            if status.starts_with('R') || status.starts_with('C') {
                let second = tokens.next().unwrap_or("");
                origins
                    .entry(second.to_string())
                    .or_insert_with(|| first.to_string());
            }
        }
        Ok(RenameOrigins { origins })
    }

    /// The old path when `path` is the new side of a rename or copy.
    fn rename_origin(&self, path: &str, staged: bool) -> Result<Option<String>> {
        Ok(self
            .rename_origins(staged)?
            .origin(path)
            .map(str::to_string))
    }

    /// Stage all tracked modifications and deletions.
    pub fn stage_all(&self) -> Result<()> {
        self.run(&["add", "-u"]).map(|_| ())
    }

    /// Stage every untracked file, leaving tracked changes alone.
    ///
    /// Paths come from the status so spaces and non-ASCII names stay intact;
    /// `git add -A` would also stage tracked modifications.
    pub fn stage_untracked(&self) -> Result<()> {
        let status = self.status_listing()?;
        let mut args = vec!["add", "--"];
        args.extend(status.untracked.iter().map(|file| file.path.as_str()));
        if args.len() == 2 {
            return Ok(());
        }
        self.run(&args).map(|_| ())
    }

    /// Unstage everything, including repositories without a commit yet.
    pub fn unstage_all(&self) -> Result<()> {
        self.unstage_paths(&["."])
    }

    /// Unstage `paths`, leaving the working tree untouched, even without HEAD.
    fn unstage_paths(&self, paths: &[&str]) -> Result<()> {
        let mut reset = vec!["reset", "-q", "--"];
        reset.extend_from_slice(paths);
        self.run(&reset).map(|_| ())
    }

    fn file_layout(&self, path: &str, staged: bool) -> Result<FileLayout> {
        let diff = if staged {
            self.diff_staged(path)?
        } else {
            self.diff_unstaged(path)?
        };
        FileLayout::from_diff(&diff, 0).ok_or_else(|| Error::new(format!("no diff for {path}")))
    }

    /// The diff hunks for one file, reading its diff from Git.
    ///
    /// A type change renders as two file sections and has no single hunk list;
    /// treat it as whole-file only so the status view stays honest.
    pub fn file_hunks(&self, path: &str, staged: bool) -> Result<Vec<Hunk>> {
        let diff = if staged {
            self.diff_staged(path)?
        } else {
            self.diff_unstaged(path)?
        };
        Ok(patch::parse_file_diff(&diff)
            .map(|file| file.hunks)
            .unwrap_or_default())
    }

    /// The diff hunks for one file, reusing a snapshot-scoped origin map.
    ///
    /// Same hunks as [`Self::file_hunks`] without the per-file whole-repository
    /// rename scan; `origins` must be the map for the same side of one status
    /// read.
    pub fn file_hunks_with_origins(
        &self,
        path: &str,
        staged: bool,
        origins: &RenameOrigins,
    ) -> Result<Vec<Hunk>> {
        let diff = self.diff_side(path, staged, origins.origin(path))?;
        Ok(patch::parse_file_diff(&diff)
            .map(|file| file.hunks)
            .unwrap_or_default())
    }

    fn apply_index(&self, patch_text: &str, reverse: bool) -> Result<()> {
        self.apply_patch(patch_text, true, reverse)
    }

    fn apply_patch(&self, patch_text: &str, cached: bool, reverse: bool) -> Result<()> {
        // `--unidiff-zero` lets line subsets of a new file apply, where the
        // hunk has no context lines to anchor it. `--recount` lets us keep the
        // original hunk header counts after neutralising unselected lines.
        let mut args: Vec<&str> = vec!["apply"];
        if cached {
            args.push("--cached");
        }
        args.extend(["--unidiff-zero", "--recount"]);
        if reverse {
            args.push("-R");
        }
        let started = Instant::now();
        tracing::debug!(cwd = %self.root.display(), args = ?args, "git");
        // The patch body is user content: only ever visible at trace level.
        tracing::trace!(patch = %patch_text, "git stdin");

        let mut command = git_command(&self.root, &args, Stdio::null(), &[]);
        let out = runner::run_owned(&mut command, Some(patch_text.as_bytes()))
            .map_err(|e| Error::new(format!("failed to run git apply: {e}")))?;
        let Some(status) = out.status else {
            return Err(Error::new(
                "git apply was cancelled; process reap is incomplete",
            ));
        };
        log_finished(
            &self.root,
            &args,
            status,
            started.elapsed(),
            &out.stdout,
            &out.stderr,
        );
        if !status.success() {
            let mut failure = GitFailure::from_output(&args, status, &out.stderr);
            failure.warning = warn_if_git_is_below_recommendation(&self.root, &[], &status);
            return Err(Error::git(failure));
        }
        if out.outcome.stdout_truncated
            || out.outcome.stderr_truncated
            || out.outcome.drain_incomplete
        {
            return Err(Error::new(
                "git apply completed with incomplete process output",
            ));
        }
        if out.outcome.stdin_error {
            return Err(Error::new("failed to write patch to git apply stdin"));
        }
        Ok(())
    }

    fn apply_worktree(&self, patch_text: &str, reverse: bool) -> Result<()> {
        self.apply_patch(patch_text, false, reverse)
    }

    /// Run `git commit` with extra environment variables and return the
    /// committed message as read back by `git log -1 --format=%B`. Only the
    /// mutation inherits cancellation, not the subsequent message read.
    pub fn commit(&self, args: &[&str], env: &[(&str, &str)]) -> Result<CommitOutcome> {
        let mut commit_args = vec!["commit"];
        commit_args.extend_from_slice(args);
        let started = Instant::now();
        let refs: Vec<_> = commit_args.iter().copied().collect();
        // Git updates HEAD before post-commit runs. A killed post-commit must
        // not turn an already recorded commit into a reported failure.
        let before = commit_head(&self.root);
        let mut command = git_command(&self.root, &refs, Stdio::null(), env);
        let out = runner::run_owned(&mut command, None)
            .map_err(|e| Error::new(format!("failed to run git: {e}")))?;
        let Some(status) = out.status else {
            return Err(Error::new("git commit cancellation is incomplete; process ownership remains with the reaper. Git lock files may remain; no locks were removed."));
        };
        log_finished(
            &self.root,
            &refs,
            status,
            started.elapsed(),
            &out.stdout,
            &out.stderr,
        );
        let recorded = out.outcome.cancelled
            && before.as_ref().is_some_and(|before| {
                commit_head(&self.root).is_some_and(|after| !after.is_empty() && &after != before)
            });
        let cancellation_warning = out
            .outcome
            .cancelled
            .then(|| cancellation_lock_warning(&self.root));
        if !status.success() && !recorded {
            let mut failure = GitFailure::from_output(&refs, status, &out.stderr);
            failure.warning = cancellation_warning
                .or_else(|| warn_if_git_is_below_recommendation(&self.root, env, &status));
            return Err(Error::git(failure));
        }
        let mut warning = (out.outcome.stdout_truncated
            || out.outcome.stderr_truncated
            || out.outcome.drain_incomplete)
            .then(|| "git commit completed, but process output was incomplete".to_string());
        if let Some(locks) = cancellation_warning {
            warning = Some(format!("Git recorded a commit before cancellation; a hook may have been interrupted. {locks}"));
        }
        let read = runner::with_cancel(None, || self.run(&["log", "-1", "--format=%B"]));
        let message = match read {
            Ok(message) => Some(message.trim_end().to_string()),
            Err(error) => {
                warning = Some(format!(
                    "{}; commit message could not be read: {error}",
                    warning.unwrap_or_else(|| "commit succeeded".into())
                ));
                None
            }
        };
        Ok(CommitOutcome { message, warning })
    }

    fn run(&self, args: &[&str]) -> Result<String> {
        Self::command_in(&self.root, args)
    }

    /// Run an arbitrary `git` invocation in the repository root, returning its
    /// standard output; the invocation is recorded in the process log.
    pub fn run_command(&self, args: &[&str]) -> Result<String> {
        self.run(args)
    }

    fn command_with_input(&self, args: &[&str], input: &[u8]) -> Result<String> {
        let started = Instant::now();
        tracing::debug!(cwd = %self.root.display(), args = ?args, "git");
        let mut command = git_command(&self.root, args, Stdio::piped(), &[]);
        let out = runner::run_owned(&mut command, Some(input))
            .map_err(|e| Error::new(format!("failed to run git: {e}")))?;
        let Some(status) = out.status else {
            return Err(Error::new(
                "git command was cancelled; process reap is incomplete",
            ));
        };
        log_finished(
            &self.root,
            args,
            status,
            started.elapsed(),
            &out.stdout,
            &out.stderr,
        );
        if !status.success() {
            return Err(Error::git(GitFailure::from_output(
                args,
                status,
                &out.stderr,
            )));
        }
        if out.outcome.stdout_truncated
            || out.outcome.stderr_truncated
            || out.outcome.drain_incomplete
        {
            return Err(Error::new("git command completed with incomplete output"));
        }
        if out.outcome.stdin_error {
            return Err(Error::new("git command stdin write failed"));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn command_in(cwd: &Path, args: &[&str]) -> Result<String> {
        Self::command_in_with_env(cwd, args, &[])
    }

    fn command_in_with_env(cwd: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<String> {
        let started = Instant::now();
        tracing::debug!(cwd = %cwd.display(), args = ?args, "git");
        let mut command = git_command(cwd, args, Stdio::null(), env);
        let out = runner::run_owned(&mut command, None)
            .map_err(|e| Error::new(format!("failed to run git: {e}")))?;
        Self::finish_command(cwd, args, env, started, out)
    }

    /// Turn one finished `git` invocation into its stdout, recording it in the
    /// process log and reporting any failure as an `Error`.
    fn finish_command(
        cwd: &Path,
        args: &[&str],
        env: &[(&str, &str)],
        started: Instant,
        out: runner::OwnedOutput,
    ) -> Result<String> {
        let Some(status) = out.status else {
            return Err(Error::new(
                "git command was cancelled; process reap is incomplete",
            ));
        };
        log_finished(
            cwd,
            args,
            status,
            started.elapsed(),
            &out.stdout,
            &out.stderr,
        );
        if !status.success() {
            let mut failure = GitFailure::from_output(args, status, &out.stderr);
            failure.warning = warn_if_git_is_below_recommendation(cwd, env, &status);
            return Err(Error::git(failure));
        }
        if out.outcome.stdout_truncated
            || out.outcome.stderr_truncated
            || out.outcome.drain_incomplete
        {
            return Err(Error::new("git command completed with incomplete output"));
        }
        if out.outcome.stdin_error {
            return Err(Error::new("git command stdin write failed"));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }
}

fn is_missing_config_clear(error: &crate::Error) -> bool {
    error
        .git
        .as_ref()
        .is_some_and(|failure| failure.exit_code == 5)
}

/// Parse `git worktree list --porcelain` into one record per blank-line-
/// separated block.
fn parse_worktree_porcelain(output: &str) -> Vec<WorktreeInfo> {
    let mut entries = Vec::new();
    let mut current: Option<WorktreeInfo> = None;
    for line in output.lines() {
        if line.is_empty() {
            entries.extend(current.take());
            continue;
        }
        let (key, value) = match line.split_once(' ') {
            Some((key, value)) => (key, Some(value)),
            None => (line, None),
        };
        match key {
            "worktree" => {
                entries.extend(current.take());
                current = Some(WorktreeInfo {
                    path: PathBuf::from(unescape_c_quoted(value.unwrap_or(""))),
                    head: None,
                    branch: None,
                    bare: false,
                    locked: None,
                });
            }
            "HEAD" => {
                if let Some(info) = current.as_mut() {
                    info.head = value.map(str::to_owned);
                }
            }
            "branch" => {
                if let Some(info) = current.as_mut() {
                    info.branch = value.map(|refname| {
                        refname
                            .strip_prefix("refs/heads/")
                            .unwrap_or(refname)
                            .to_owned()
                    });
                }
            }
            "bare" => {
                if let Some(info) = current.as_mut() {
                    info.bare = true;
                }
            }
            "locked" => {
                if let Some(info) = current.as_mut() {
                    info.locked = Some(value.unwrap_or("").to_owned());
                }
            }
            _ => {}
        }
    }
    entries.extend(current);
    entries
}

/// Parse `git submodule status` into one record per line.
///
/// The first column is the state marker (` `, `+`, `-` or `U`), immediately
/// followed by the reported commit, a space and the module path. Git appends
/// ` (<describe>)` to the path when it can describe the commit; that suffix is
/// stripped, and the path itself may contain spaces.
fn parse_submodule_status(output: &str) -> Vec<SubmoduleEntry> {
    output.lines().filter_map(parse_submodule_line).collect()
}

/// Parse one `git submodule status` line, skipping a malformed record.
fn parse_submodule_line(line: &str) -> Option<SubmoduleEntry> {
    let mut chars = line.chars();
    let state = match chars.next()? {
        ' ' => SubmoduleState::Clean,
        '+' => SubmoduleState::Modified,
        '-' => SubmoduleState::Uninitialized,
        'U' => SubmoduleState::Conflicted,
        _ => return None,
    };
    let (head, tail) = chars.as_str().split_once(' ')?;
    let path = match tail.rfind(" (") {
        Some(open) if tail.ends_with(')') => &tail[..open],
        _ => tail,
    };
    if head.is_empty() || path.is_empty() {
        return None;
    }
    Some(SubmoduleEntry {
        path: path.to_string(),
        state,
        head: Some(head.to_string()),
    })
}

/// Unescape Git's C-style quoted path, leaving an unquoted value untouched.
///
/// Git quotes a porcelain path only when it contains characters that need it;
/// a plain path, including one with spaces, is returned verbatim.
fn unescape_c_quoted(value: &str) -> String {
    let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) else {
        return value.to_owned();
    };
    let mut bytes = Vec::with_capacity(inner.len());
    let mut chars = inner.bytes();
    while let Some(byte) = chars.next() {
        if byte != b'\\' {
            bytes.push(byte);
            continue;
        }
        match chars.next() {
            Some(b'n') => bytes.push(b'\n'),
            Some(b't') => bytes.push(b'\t'),
            Some(b'r') => bytes.push(b'\r'),
            Some(b'a') => bytes.push(0x07),
            Some(b'b') => bytes.push(0x08),
            Some(b'f') => bytes.push(0x0c),
            Some(b'v') => bytes.push(0x0b),
            Some(b'\\') => bytes.push(b'\\'),
            Some(b'"') => bytes.push(b'"'),
            Some(digit @ b'0'..=b'7') => {
                let mut value = u32::from(digit - b'0');
                for _ in 0..2 {
                    match chars.clone().next() {
                        Some(next @ b'0'..=b'7') => {
                            value = value * 8 + u32::from(next - b'0');
                            chars.next();
                        }
                        _ => break,
                    }
                }
                bytes.push(value as u8);
            }
            Some(other) => {
                bytes.push(b'\\');
                bytes.push(other);
            }
            None => bytes.push(b'\\'),
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

// Diagnostics have their own cancellation deadline, never consume mutation
// intent, and use the same sole-Child owner as every other Git invocation.
// The 500ms probe budget is followed by the owner's bounded TERM/KILL/reap.
fn readonly_probe(root: &Path, args: &[&str]) -> Option<runner::OwnedOutput> {
    let cancel = runner::CancelHandle::new();
    let timer_cancel = cancel.clone();
    let (done, waiting) = std::sync::mpsc::channel();
    let timer = std::thread::spawn(move || {
        if waiting
            .recv_timeout(std::time::Duration::from_millis(500))
            .is_err()
        {
            timer_cancel.cancel();
        }
    });
    let mut args_with_flags = vec!["--no-optional-locks"];
    args_with_flags.extend_from_slice(args);
    let result = runner::with_cancel(Some(cancel), || {
        runner::run_owned(
            &mut git_command(root, &args_with_flags, Stdio::null(), &[]),
            None,
        )
    });
    let _ = done.send(());
    let _ = timer.join();
    let out = result.ok()?;
    (out.status.is_some()
        && !out.outcome.cancelled
        && !out.outcome.stdout_truncated
        && !out.outcome.stderr_truncated
        && !out.outcome.drain_incomplete)
        .then_some(out)
}

// An empty, successfully observed state denotes unborn HEAD; None is unknown.
fn commit_head(root: &Path) -> Option<String> {
    let out = readonly_probe(root, &["rev-parse", "--verify", "--quiet", "HEAD"])?;
    if out.status?.code() == Some(1) && out.stdout.is_empty() && out.stderr.is_empty() {
        return Some(String::new());
    }
    if !out.status?.success() {
        return None;
    }
    let oid = std::str::from_utf8(&out.stdout).ok()?.trim();
    (matches!(oid.len(), 40 | 64) && oid.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| oid.to_string())
}

fn cancellation_lock_warning(root: &Path) -> String {
    let mut locks = Vec::new();
    if let Some(out) = readonly_probe(
        root,
        &["rev-parse", "--absolute-git-dir", "--git-common-dir"],
    ) {
        if out.status.is_some_and(|s| s.success()) {
            if let Ok(paths) = std::str::from_utf8(&out.stdout) {
                // Exactly two paths are expected. Newlines in Git paths or
                // malformed diagnostic output must not expand the scan budget.
                let paths: Vec<_> = paths.lines().take(3).collect();
                if paths.len() == 2 && paths.iter().all(|p| !p.is_empty() && !p.contains('\0')) {
                    let deadline = Instant::now() + std::time::Duration::from_millis(25);
                    let mut remaining = 128usize;
                    let mut dirs: Vec<_> = paths.into_iter().map(|p| root.join(p)).collect();
                    dirs.sort();
                    dirs.dedup();
                    for dir in dirs {
                        for name in [
                            "index.lock",
                            "HEAD.lock",
                            "packed-refs.lock",
                            "config.lock",
                            "shallow.lock",
                        ] {
                            let path = dir.join(name);
                            if path.symlink_metadata().is_ok() {
                                locks.push(path);
                            }
                        }
                        let mut pending = vec![dir.join("refs")];
                        while let Some(dir) = pending.pop() {
                            if remaining == 0 || Instant::now() >= deadline {
                                break;
                            }
                            let Ok(entries) = std::fs::read_dir(dir) else {
                                continue;
                            };
                            for entry in entries {
                                if remaining == 0 || Instant::now() >= deadline {
                                    break;
                                }
                                remaining -= 1;
                                let Ok(entry) = entry else {
                                    continue;
                                };
                                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                                    pending.push(entry.path());
                                } else if entry.path().extension().is_some_and(|e| e == "lock") {
                                    locks.push(entry.path());
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    let mut warning = "Cancellation may leave Git lock files; no locks were removed. Check that no Git process is still using them before manual recovery.".to_string();
    if !locks.is_empty() {
        warning.push_str(" Observed: ");
        warning.push_str(
            &locks
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(", "),
        );
    }
    warning
}

/// Best-effort warning for a completed Git failure on an older-than-recommended Git.
/// This separate `--version` probe cannot alter the original invocation result.
fn warn_if_git_is_below_recommendation(
    cwd: &Path,
    env: &[(&str, &str)],
    status: &std::process::ExitStatus,
) -> Option<String> {
    // Do not register the diagnostic as the operation's cancellation target.
    // Cap both output and elapsed time, including inherited pipe handles.
    let deadline = Instant::now() + std::time::Duration::from_millis(500);
    let Ok(mut child) = git_command(cwd, &["--version"], Stdio::null(), env)
        .stderr(Stdio::null())
        .spawn()
    else {
        return None;
    };
    let Some(stdout) = child.stdout.take() else {
        // `Child::kill` terminates the probe child (SIGKILL on Unix). This is
        // routine probe cleanup, not a Git failure, so it stays at debug.
        tracing::debug!(
            pid = child.id(),
            subcommand = "--version",
            reason = "version_probe_stdout_missing",
            signal = 9,
            "probe kill"
        );
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::Read;
        let mut bytes = Vec::new();
        let result = stdout.take(1024).read_to_end(&mut bytes);
        let _ = tx.send(result.map(|_| bytes));
    });
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return None,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            _ => {
                // `Child::kill` terminates the probe child (SIGKILL on Unix).
                // This is routine probe cleanup, not a Git failure, so it
                // stays at debug.
                tracing::debug!(
                    pid = child.id(),
                    subcommand = "--version",
                    reason = "version_probe_deadline",
                    signal = 9,
                    "probe kill"
                );
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let Ok(Ok(bytes)) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) else {
        return None;
    };
    let installed = String::from_utf8_lossy(&bytes);
    let version = installed.trim().strip_prefix("git version ")?;
    let installed_version = parse_git_version(version)?;
    let recommended_version = parse_git_version(RECOMMENDED_GIT_VERSION)?;
    if compare_versions(&installed_version, &recommended_version).is_lt() {
        let warning = format!(
            "Git {version} is older than the recommended version {}. Upgrade Git to at least {}.",
            RECOMMENDED_GIT_VERSION.trim(),
            RECOMMENDED_GIT_VERSION.trim()
        );
        tracing::warn!(
            installed = %installed.trim(),
            recommended = RECOMMENDED_GIT_VERSION.trim(),
            exit_code = status.code().unwrap_or(-1),
            "Git command failed with an older-than-recommended Git; upgrade Git or report compatibility issues"
        );
        return Some(warning);
    }
    None
}

fn parse_git_version(text: &str) -> Option<Vec<u64>> {
    let digits = text
        .trim()
        .split(|ch: char| !ch.is_ascii_digit() && ch != '.')
        .next()?;
    let components = digits
        .trim_end_matches('.')
        .split('.')
        .map(str::parse::<u64>)
        .collect::<std::result::Result<Vec<_>, _>>()
        .ok()?;
    (!components.is_empty()).then_some(components)
}

fn compare_versions(left: &[u64], right: &[u64]) -> std::cmp::Ordering {
    let count = left.len().max(right.len());
    (0..count)
        .map(|index| {
            left.get(index)
                .copied()
                .unwrap_or(0)
                .cmp(&right.get(index).copied().unwrap_or(0))
        })
        .find(|ordering| !ordering.is_eq())
        .unwrap_or(std::cmp::Ordering::Equal)
}

/// Per-file `git diff` counters, used by tests to prove lazy bodies.
fn diff_calls() -> &'static Mutex<HashMap<PathBuf, usize>> {
    static CALLS: OnceLock<Mutex<HashMap<PathBuf, usize>>> = OnceLock::new();
    CALLS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// How many `git diff` invocations this process made for `path`.
///
/// Keyed by absolute path, so concurrent tests with separate repositories do
/// not observe each other.
pub fn diff_invocation_count(path: &Path) -> usize {
    diff_calls()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .get(path)
        .copied()
        .unwrap_or(0)
}

fn record_diff_call(path: &Path) {
    *diff_calls()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .entry(path.to_path_buf())
        .or_insert(0) += 1;
}

/// Extract `Name <email>` from `git var GIT_AUTHOR_IDENT` output, which appends
/// a timestamp and timezone after the closing angle bracket.
fn parse_author_ident(ident: &str) -> Result<String> {
    let ident = ident.trim();
    let open = ident
        .rfind('<')
        .ok_or_else(|| Error::new("Git author identity has no email address"))?;
    let close = ident[open + 1..]
        .find('>')
        .map(|offset| open + 1 + offset)
        .ok_or_else(|| Error::new("Git author identity has no closing email bracket"))?;
    let name = ident[..open].trim();
    let email = &ident[open + 1..close];
    if name.is_empty() || email.is_empty() {
        return Err(Error::new("Git author identity is incomplete"));
    }
    Ok(format!("{name} <{email}>"))
}

/// Build a `git` child that can never write to the server's own stdout and
/// never prompts on a terminal nobody is reading.
///
/// The target directory is passed as the git global option `-C <cwd>` rather
/// than through `Command::current_dir`: on Darwin a set cwd qualifies for Rust
/// std's fork+exec fallback whenever the runtime `posix_spawn_file_actions_addchdir_np`
/// probe fails, while `-C` keeps the spawn on the unconditional `posix_spawn`
/// path (see `docs/design/process-ownership.md`).
fn git_command(cwd: &Path, args: &[&str], stdin: Stdio, env: &[(&str, &str)]) -> Command {
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(cwd)
        .args(args)
        .stdin(stdin)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env("GIT_TERMINAL_PROMPT", "0");
    // Git may need a password or passphrase; route it through the editor
    // bridge so the client can show a masked prompt. Without a running server
    // (unit tests, a bare `git` backend) leave the normal Git behaviour.
    if let Some(socket) = crate::editor::socket_path() {
        command.env(crate::editor::SOCKET_ENV, socket);
        if let Some(askpass) = crate::editor::askpass_invocation() {
            command.env("GIT_ASKPASS", askpass);
            command.env("SSH_ASKPASS", askpass);
        }
    }
    for (key, value) in env {
        command.env(key, value);
    }
    command
}

/// Record the outcome of one Git invocation.
fn log_finished(
    cwd: &Path,
    args: &[&str],
    status: std::process::ExitStatus,
    elapsed: std::time::Duration,
    stdout: &[u8],
    stderr: &[u8],
) {
    // A signal death carries no exit status; keep the negated signal so the
    // process log and the `git_call` trace describe the same command outcome
    // as `GitFailure` instead of a bare -1.
    let exit_code = exit_code_of(status);
    let elapsed_ms = elapsed.as_millis();
    let record_id = runner::global_log().record(cwd, args, exit_code, elapsed, stdout, stderr);
    trace_finished(args, exit_code, elapsed);
    if status.success() {
        tracing::debug!(cwd = %cwd.display(), args = ?args, exit_code, elapsed_ms, record_id, "git ok");
    } else {
        tracing::warn!(
            cwd = %cwd.display(),
            args = ?args,
            exit_code,
            elapsed_ms,
            record_id,
            stderr = %String::from_utf8_lossy(stderr).trim_end(),
            "git failed"
        );
    }
}

/// Trace one finished Git invocation for the current key trace, whose detail
/// describes the same command outcome the process log records.
fn trace_finished(args: &[&str], exit_code: i32, elapsed: std::time::Duration) {
    runner::trace_current(
        "git_call",
        serde_json::json!({
            "cmd": format!("git {}", args.join(" ")),
            "duration_ms": u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
            "exit_code": exit_code,
        }),
    );
}

fn decode_todo_commit_batch(output: &str, expected: usize) -> Result<Vec<Result<String>>> {
    let lines = output.lines().collect::<Vec<_>>();
    if lines.len() != expected {
        return Err(Error::new(format!(
            "malformed todo object batch response: expected {expected} records, received {}",
            lines.len()
        )));
    }
    Ok(lines
        .into_iter()
        .enumerate()
        .map(|(index, line)| {
            let fields = line.split_whitespace().collect::<Vec<_>>();
            if fields.len() != 2 {
                return Err(Error::new(format!(
                    "malformed todo object response on batch row {}",
                    index + 1
                )));
            }
            match fields[1] {
                "missing" => Err(Error::new("missing todo commit object")),
                "ambiguous" => Err(Error::new("ambiguous todo commit identity")),
                "commit"
                    if matches!(fields[0].len(), 40 | 64)
                        && fields[0].bytes().all(|byte| byte.is_ascii_hexdigit()) =>
                {
                    Ok(fields[0].to_owned())
                }
                "commit" => Err(Error::new(format!(
                    "malformed todo object response on batch row {}",
                    index + 1
                ))),
                "blob" | "tree" | "tag" => Err(Error::new("todo identity is not a commit")),
                _ => Err(Error::new(format!(
                    "malformed todo object response on batch row {}",
                    index + 1
                ))),
            }
        })
        .collect())
}

/// Parse `git blame --porcelain` output into one entry per file line.
///
/// Commit metadata is printed once per commit, so it is cached by object ID and
/// reused for later lines that share it.
fn parse_blame_porcelain(output: &str) -> Vec<BlameLine> {
    #[derive(Clone, Default)]
    struct Meta {
        author: String,
        timestamp: String,
        tz: String,
        summary: String,
    }

    let mut by_oid: std::collections::HashMap<String, Meta> = std::collections::HashMap::new();
    let mut current_oid: Option<String> = None;
    let mut current = Meta::default();
    let mut lines = Vec::new();

    for raw in output.lines() {
        if let Some(content) = raw.strip_prefix('\t') {
            let Some(oid) = current_oid.take() else {
                continue;
            };
            let meta = by_oid.entry(oid.clone()).or_insert_with(|| current.clone());
            lines.push(BlameLine {
                oid,
                author: meta.author.clone(),
                date: blame_date(&meta.timestamp, &meta.tz),
                summary: meta.summary.clone(),
                content: content.to_string(),
            });
            continue;
        }
        if let Some(oid) = blame_header_oid(raw) {
            current = by_oid.get(oid).cloned().unwrap_or_default();
            current_oid = Some(oid.to_string());
            continue;
        }
        if let Some(value) = raw.strip_prefix("author ") {
            current.author = value.to_string();
        } else if let Some(value) = raw.strip_prefix("author-time ") {
            current.timestamp = value.to_string();
        } else if let Some(value) = raw.strip_prefix("author-tz ") {
            current.tz = value.to_string();
        } else if let Some(value) = raw.strip_prefix("summary ") {
            current.summary = value.to_string();
        }
    }
    lines
}

/// The object ID from a blame porcelain header line, if `line` is one.
fn blame_header_oid(line: &str) -> Option<&str> {
    let oid = line.split(' ').next()?;
    (oid.len() == 40 && oid.bytes().all(|byte| byte.is_ascii_hexdigit())).then_some(oid)
}

/// Format a blame author timestamp as the author's local `YYYY-MM-DD` date.
fn blame_date(timestamp: &str, tz: &str) -> String {
    let Ok(seconds) = timestamp.trim().parse::<i64>() else {
        return String::new();
    };
    utc_date(seconds + tz_offset(tz))
}

/// The signed offset in seconds encoded by a `+HHMM`/`-HHMM` timezone.
fn tz_offset(tz: &str) -> i64 {
    if tz.len() != 5 {
        return 0;
    }
    let Ok(hours) = tz[1..3].parse::<i64>() else {
        return 0;
    };
    let Ok(minutes) = tz[3..5].parse::<i64>() else {
        return 0;
    };
    let offset = hours * 3600 + minutes * 60;
    match tz.as_bytes()[0] {
        b'-' => -offset,
        b'+' => offset,
        _ => 0,
    }
}

/// Format a Unix timestamp as a UTC `YYYY-MM-DD` date.
fn utc_date(timestamp: i64) -> String {
    let days = timestamp.div_euclid(86_400);
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    format!("{year:04}-{month:02}-{day:02}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repo whose root is never touched: these cases need no diffs.
    fn header_repo() -> GitRepo {
        GitRepo {
            root: PathBuf::from("/nonexistent"),
            git_dir: PathBuf::new(),
            common_dir: PathBuf::new(),
            diff_context: DEFAULT_DIFF_CONTEXT,
        }
    }

    fn parse(raw: &str) -> Status {
        header_repo()
            .parse_status(raw, "/repo".to_string(), &[".magit".to_owned()])
            .expect("parse")
    }

    #[test]
    fn worktree_porcelain_parses_bare_detached_locked_and_quoted_paths() {
        let entries = parse_worktree_porcelain(
            "worktree /repo\n\
             HEAD 1111\n\
             branch refs/heads/main\n\
             \n\
             worktree /repo/linked worktree\n\
             HEAD 2222\n\
             detached\n\
             \n\
             worktree /repo/locked\n\
             HEAD 3333\n\
             branch refs/heads/topic/nested\n\
             locked fix the build\n\
             \n\
             worktree /repo/locked-without-reason\n\
             HEAD 4444\n\
             branch refs/heads/other\n\
             locked\n\
             \n\
             worktree \"/repo/with space/na\\303\\257ve\"\n\
             HEAD 5555\n\
             branch refs/heads/unicode\n\
             \n\
             worktree /bare.git\n\
             bare\n",
        );
        assert_eq!(entries.len(), 6);
        assert_eq!(entries[0].path, PathBuf::from("/repo"));
        assert_eq!(entries[0].branch.as_deref(), Some("main"));
        assert!(!entries[0].bare);
        assert_eq!(entries[1].path, PathBuf::from("/repo/linked worktree"));
        assert_eq!(entries[1].branch, None);
        assert_eq!(entries[1].head.as_deref(), Some("2222"));
        assert_eq!(entries[2].branch.as_deref(), Some("topic/nested"));
        assert_eq!(entries[2].locked.as_deref(), Some("fix the build"));
        assert_eq!(entries[3].locked.as_deref(), Some(""));
        assert_eq!(
            entries[4].path,
            PathBuf::from("/repo/with space/na\u{00ef}ve")
        );
        assert_eq!(entries[5].path, PathBuf::from("/bare.git"));
        assert!(entries[5].bare);
        assert_eq!(entries[5].head, None);
        assert_eq!(entries[5].branch, None);
    }

    #[test]
    fn permission_encoding_pins_canonical_bytes() {
        let directory = tempfile::tempdir().expect("temp dir");
        let path = directory.path().join("fixture");
        std::fs::write(&path, b"x").expect("fixture");
        let mut permissions = std::fs::metadata(&path).expect("metadata").permissions();
        permissions.set_readonly(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            permissions.set_mode(0o555);
        }
        std::fs::set_permissions(&path, permissions).expect("chmod");
        let permissions = std::fs::metadata(&path).expect("metadata").permissions();
        let executable = if cfg!(unix) { b'1' } else { b'0' };
        assert_eq!(permission_encoding(&permissions), [b'1', executable, 0]);

        let mut writable = permissions.clone();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            writable.set_mode(writable.mode() | 0o200);
        }
        #[cfg(not(unix))]
        writable.set_readonly(false);
        std::fs::set_permissions(&path, writable).expect("chmod back");
        let permissions = std::fs::metadata(&path).expect("metadata").permissions();
        assert_eq!(permission_encoding(&permissions), [b'0', executable, 0]);
    }

    #[test]
    fn parses_initial_branch_header() {
        let status = parse("# branch.oid (initial)\0# branch.head main\0");
        assert_eq!(status.branch, "main");
        assert!(status.head.is_none());
        assert!(status.staged.is_empty());
    }

    #[test]
    fn parses_detached_branch_and_upstream_counts() {
        let raw = "# branch.oid abc123\0# branch.head (detached)\0\
                   # branch.upstream origin/main\0# branch.ab +2 -3\0";
        let status = parse(raw);
        assert_eq!(status.branch, "HEAD");
        assert_eq!(status.head.as_deref(), Some("abc123"));
        assert_eq!(status.upstream.as_deref(), Some("origin/main"));
        assert_eq!((status.ahead, status.behind), (Some(2), Some(3)));
    }

    #[test]
    fn parses_unmerged_and_skips_ignored() {
        let raw = "u UU N... 100644 100644 100644 100644 a b c conflict.txt\0\
                   ! build/\0? new file.txt\0";
        let status = parse(raw);
        assert_eq!(status.unstaged.len(), 1);
        assert_eq!(status.unstaged[0].status, "U");
        assert_eq!(status.unstaged[0].path, "conflict.txt");
        assert_eq!(status.untracked.len(), 1);
        assert_eq!(status.untracked[0].status, "?");
        assert_eq!(status.untracked[0].path, "new file.txt");
    }

    #[test]
    fn todo_batch_decoder_rejects_malformed_incomplete_and_extra_records() {
        let oid = "0123456789abcdef0123456789abcdef01234567";
        let malformed = decode_todo_commit_batch(&format!("{oid} commit\nbroken\n"), 2).unwrap();
        assert!(malformed[1]
            .as_ref()
            .unwrap_err()
            .to_string()
            .contains("malformed"));
        assert!(malformed[1]
            .as_ref()
            .unwrap_err()
            .to_string()
            .contains("row 2"));

        for output in [
            format!("{oid} commit\n"),
            format!("{oid} commit\n{oid} commit\n{oid} commit\n"),
        ] {
            let message = decode_todo_commit_batch(&output, 2)
                .unwrap_err()
                .to_string();
            assert!(message.contains("malformed"), "unreadable error: {message}");
            assert!(
                message.contains("expected 2 records"),
                "missing cardinality: {message}"
            );
        }
    }

    /// The production builder must select the repository with `-C <cwd>`, not
    /// with the child's process cwd: a relative pathspec resolves against the
    /// repository root exactly as the old `Command::current_dir` form did.
    #[test]
    fn git_command_passes_cwd_as_dash_c_for_relative_pathspecs() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        let git = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .args(args)
                    .current_dir(root)
                    .status()
                    .expect("run git")
                    .success(),
                "git {args:?} failed"
            );
        };
        git(&["init", "-q"]);
        git(&["config", "user.email", "test@example.com"]);
        git(&["config", "user.name", "Test"]);
        std::fs::create_dir(root.join("sub")).expect("sub dir");
        std::fs::write(root.join("sub/tracked.txt"), "before\n").expect("tracked file");
        git(&["add", "sub/tracked.txt"]);
        git(&["commit", "-qm", "initial"]);
        std::fs::write(root.join("sub/tracked.txt"), "after\n").expect("edit tracked file");

        let mut command = git_command(
            root,
            &["status", "--porcelain", "--", "sub/tracked.txt"],
            Stdio::null(),
            &[],
        );
        // `-C` leads so the argv shape is stable for logs and fixtures.
        let argv: Vec<_> = command.get_args().collect();
        assert_eq!(argv[0], "-C");
        assert_eq!(Path::new(argv[1]), root);
        let output = command.output().expect("run git status");
        assert!(output.status.success(), "git status failed: {output:?}");
        assert_eq!(
            String::from_utf8_lossy(&output.stdout),
            " M sub/tracked.txt\n",
            "the relative pathspec must resolve against the -C directory"
        );

        // The old `current_dir` spawn is the control: identical output proves
        // the `-C` mechanism preserves its semantics.
        let control = Command::new("git")
            .args(["status", "--porcelain", "--", "sub/tracked.txt"])
            .current_dir(root)
            .output()
            .expect("run control git status");
        assert_eq!(control.stdout, output.stdout);
    }

    /// The second production Git spawn (`user_excludes_path`) must resolve the
    /// repository through `-C` too, not through its own process cwd.
    #[test]
    fn user_excludes_path_resolves_config_through_dash_c() {
        let dir = tempfile::tempdir().expect("temp dir");
        let root = dir.path();
        assert!(Command::new("git")
            .args(["init", "-q"])
            .current_dir(root)
            .status()
            .expect("run git init")
            .success());
        let excludes = root.join("global-ignore");
        assert!(Command::new("git")
            .args([
                "config",
                "core.excludesFile",
                excludes.to_str().expect("utf-8 temp path"),
            ])
            .current_dir(root)
            .status()
            .expect("run git config")
            .success());
        assert_eq!(
            user_excludes_path(root).expect("resolve excludes"),
            excludes
        );
    }
}
