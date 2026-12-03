# jj fork spike (T098): viable behind the existing boundary, docs-only

Base: `21b1d51`. This is a documentation-only feasibility spike for task T098
("Make an optional jj fork. Do not weaken the Git boundary."). It records what a
jj backend would have to reuse and add against the boundary described in
[forking for another VCS](../FORKING.md), and ends with a go/no-go verdict for a
follow-up slice. No code, protocol, config or client file is touched; no jj
backend is built here. The stance it works within is
[architecture §3.19](../ARCHITECTURE.md#319-backend-boundary-and-jj), and no
other VCS is promised ([README.md](../../README.md)).

## Availability

`jj` is **not installed** in this environment: `command -v jj` exits `1` with no
output, and `jj --version` exits `127` (`jj: command not found`). Every jj CLI
claim below is therefore taken from the official documentation, not from a
local binary, and is marked with its source URL:

- CLI reference (subcommands, options and semantics):
  <https://jj-vcs.github.io/jj/latest/cli-reference/> (accessed 2026-12-03).
- Git comparison (conceptual differences, the index):
  <https://jj-vcs.github.io/jj/latest/git-comparison/> (accessed 2026-12-03).
- Glossary (change ID, bookmark, working copy):
  <https://jj-vcs.github.io/jj/latest/glossary/> (accessed 2026-12-03).

The docs site labels this material `latest`; this spike makes no claim about a
specific jj release. A follow-up slice should re-verify against the installed
`jj --version` it targets before relying on any command shape below.

## CLI-to-seam mapping

The seams are the three provider layers plus presentation/transport in
[`docs/FORKING.md` §"Where the VCS boundary lives"](../FORKING.md#where-the-vcs-boundary-lives)
(`:9-35`): `src/git.rs` is the Git provider, `crates/patch` is the CLI-free
patch/hunk layer, and the view/command providers above them build a `Tree`.
Presentation and transport (`src/tree.rs`, `src/view.rs`, `src/session.rs`,
`src/protocol.rs`, `src/server.rs`) must never call Git or parse its output.

| jj operation | jj CLI (official docs) | Seam it must fill | Reuse / add |
| --- | --- | --- | --- |
| Status | `jj status` / `jj st` shows the working-copy commit and its parents, a summary of changes vs the merged parents, working-copy conflicts and conflicted bookmarks (<https://jj-vcs.github.io/jj/latest/cli-reference/#jj-status>). | A provider model equivalent to the status data `src/git.rs` feeds `src/status_view.rs` (`:14-28`). | **Add** a jj provider module (the `src/git.rs` counterpart). **Reuse** the status view, `Tree` and its stable node identity. |
| Log | `jj log` renders revision history children-before-parents, marks the working-copy commit `@`, defaults to mutable revisions, and supports `-r`/`-T`/`-p` (<https://jj-vcs.github.io/jj/latest/cli-reference/#jj-log>). | The log data `src/log_view.rs` builds a `Tree` from (`:22-28`). | **Add** jj log parsing in the provider. **Reuse** `src/log_view.rs` and navigation. jj changes and bookmarks replace Git refs in the model. |
| Diff | `jj diff` compares file contents between revisions (`-r`, `--from`/`--to`, default `-r @`); `--git` emits Git-format diff and `-s`/`--summary` lists changed paths (<https://jj-vcs.github.io/jj/latest/cli-reference/#jj-diff>). | The provider diff that feeds `crates/patch` (`:18-21`) and the status/log hunk rows. | **Add** a jj diff invocation and parser in the provider. **Reuse** `crates/patch` for line/hunk arithmetic once given diff text: it is CLI-free and backend-neutral. |
| Commit | `jj commit` writes the description and creates a new change on top; without paths it is `jj describe` + `jj new`, and with paths or `--interactive` it keeps the selected changes and moves the rest to a new working-copy commit (`-m` sets the message) (<https://jj-vcs.github.io/jj/latest/cli-reference/#jj-commit>). | The commit operation and its command effect (`src/commands.rs`, `:22-28`). | **Add** a jj commit action behind the provider. **Reuse** the prompt/confirm/abort effect kinds and the commit view. Semantics differ: it always acts on `@` and has no `-r`. |

Staging has no direct jj counterpart: the index is an intermediate commit, so
the equivalent operations are `jj split` / `jj squash` / `jj restore` rather
than `git add`/`git reset` (<https://jj-vcs.github.io/jj/latest/git-comparison/#the-index>).
That is provider/command work, not a wire change.

## Genuinely different jj concepts

These do not map one-to-one onto Git and must be modelled explicitly rather than
hidden behind Git-shaped fields:

- **Change IDs.** A change ID identifies a change across rewrites; a rewrite
  changes the commit ID but generally keeps the change ID
  (<https://jj-vcs.github.io/jj/latest/glossary/#change-id> and
  <https://jj-vcs.github.io/jj/latest/glossary/#rewrite>). Git has no such
  identity, so any display or selection token in the jj views must be built on
  the provider model, not on rendered text.
- **No staging index.** The working copy is automatically snapshotted, so an
  index-like concept does not exist; workflows use real commits instead
  (<https://jj-vcs.github.io/jj/latest/git-comparison/#overview> and
  <https://jj-vcs.github.io/jj/latest/git-comparison/#the-index>). The current
  stage/unstage commands must resolve to split/squash/restore semantics.
- **Auto-committing working copy.** Almost every `jj` command snapshots the
  working copy at its start and updates it at its end, so `@` is itself a
  commit (<https://jj-vcs.github.io/jj/latest/glossary/#working-copy>). Status,
  diff and commit must be modelled against the working-copy commit, not a
  detached working tree.
- **Bookmarks.** Bookmarks are named pointers to commits with no "current
  bookmark"; they do not move on new commits and follow a commit when it is
  rewritten (<https://jj-vcs.github.io/jj/latest/glossary/#bookmark>). They are
  the closest analogue to Git branches but have different movement rules.
- **Conflicts are committable.** Conflicts are recorded in commits rather than
  aborting commands, and are visible in `jj status`/`jj log`
  (<https://jj-vcs.github.io/jj/latest/git-comparison/#overview>). Conflict state
  is a provider concept the Git-shaped views currently do not carry.

## Verdict and next slice

**Verdict: GO for a bounded follow-up slice; NO-GO for a full jj fork inside
this spike.** The four minimum operations all land in provider code that the
existing boundary already isolates, and none requires a client or wire change.
The genuinely different concepts are model additions, not reasons to fork the
codebase.

**Smallest next slice:** a read-only jj provider that resolves `jj status` and
`jj log` into the existing status and log views, behind the `src/git.rs`
boundary, with Rust state tests against a small jj fixture. It exercises the
provider seam end to end, changes no protocol and adds no staging/commit
mutation. Staging (`split`/`squash`/`restore`) and `jj commit` follow only after
that read-only slice proves the mapping.

**Explicit non-goals** (binding, per
[`docs/FORKING.md` §Constraints](../FORKING.md#constraints), `:70-84`):

- No weakening of the Git boundary: no jj CLI calls or jj output parsing above
  the provider, and no Git-only or jj-only domain types in presentation,
  structure or transport.
- No protocol break: no VCS-specific fields or methods on the wire, no protocol
  version bump, no client-side branch.
- No hard fork of the codebase: a second backend is an addition behind the
  boundary, reusing views, key bindings and protocol.
- No installing or vendoring jj, and no jj backend code in this task.
