## 6. View catalog

The final column references stable parent task IDs in §7; completed status/process
work is summarized in the archive, managed editor work is R-EDIT, and todo is R7.3.

Status common hierarchy navigation and four-level visibility cycling are
implemented and verified by R-NAV (§7); these are server-tree operations.

| View | Magit analog | Contents | Key commands | §7 parent task |
| --- | --- | --- | --- | --- |
| **Status** | `magit-status` | Header lines (Head, Merge, Push, Tag); sections: in-progress operation, Untracked, Unstaged, Staged, Unmerged, Stashes, Unpushed to `<baseline>`, Pushed to `<push destination>`, Unpulled from `<upstream>`, Recent commits (short list), Submodules | stage/unstage/discard/apply/reverse, visit, toggle, refresh, all menus | Completed (§10/archive); R-3.6; R-6 |
| **Log** | `magit-log` | Commit list with graph, decorations, author, date; options (`-n`, `--graph`, `--decorate`, `--author`, `--since`, `--until`, `--grep`, `-S`, `-G`, path limits, `--merges`, `--no-merges`, `--first-parent`); lazy "load more"; commit-ID selection | load more, select/copy commit IDs, native search/motion, close | R-5.1 (completed; archive); T041 |
| **Log variants** | `l` menu | current (`HEAD`), local branches (`--branches`), all branches (`--branches --remotes`), all references (`--all`, including tags) | same log navigation and filters | T041; remaining variants R-5.3 |
| **Revision** | `magit-revision` | Read-only detail for one commit: short hash, author, date, message and the commit's per-file diffs with hunks; Enter (`common.confirm`) on a commit row opens it, and `select.inspect` opens it without dropping selection marks | common navigation, refresh and text mode; no parent/child navigation, diffstat, combined diff or hunk actions yet | R-5.2 |
| **Diff** | `magit-diff` | Read-only diff for a range `a..b` or `a...b` (`from`, `to` and an optional `operator`), rendered as file and hunk rows with their new-side line metadata; opened through `view/open` | common navigation, refresh and text mode; no worktree/index/stash forms, path limits, formatting options or staging yet | R-5.2 |
| **Refs** | `magit-show-refs` | Read-only Branches, Remotes and Tags list; Enter (`common.confirm`) on a ref row opens that commit's revision view | `common.confirm`, common navigation and refresh; no ahead/behind counts or ref-management actions yet | R-5.3 |
| **Reflog** | `magit-reflog` | Read-only `HEAD` reflog list: selector, short hash and subject; Enter (`common.confirm`) opens the entry's revision view; shares the `refs` scope | `common.confirm`, common navigation and refresh | T054 |
| **Line history** | `magit-log` (line range) | Read-only commits touching a line range of one path: short hash and subject; Enter (`common.confirm`) opens the entry's revision view; shares the `refs` scope | `common.confirm`, common navigation and refresh | T055 |
| **Cherry** | `magit-cherry` | Read-only `git cherry` between two refs (`upstream`, `head`; defaults to the branch's upstream and `HEAD`): `+`/`-` marker, short hash and subject; Enter (`common.confirm`) opens the entry's revision view; shares the `refs` scope | `common.confirm`, common navigation and refresh; cherry-pick remains planned (R-7.2) | T077 |
| **Stash list** | `magit-stash-list` | Read-only stash list: positional name and message; Enter (`common.confirm`) opens the entry's revision view; shares the `refs` scope | `common.confirm`, common navigation and refresh; apply/pop/drop/branch remain planned (T073) | R-6.5 |
| **Rebase todo** | `git-rebase-mode` | Structured paused or prepared initial todo with pick/reword/edit/squash/fixup/drop and full-OID commit rows | `p`/`r`/`e`/`s`/`f`/`d` change action; `K`/`J` move row; `ctrl+s` submits; `Escape` cancels | R-TODO / R-7.3 |
| **Rebase in progress** | status section | Todo position, stopped commit, conflicts | continue, skip, abort, edit todo | R-OP-STATE / R-7.3 |

The status view renders `Unpushed to <baseline>` listing the commits the
comparison baseline (the push destination, else the upstream) lacks, and a
short `Recent commits` list for `HEAD`. Unpushed shows its newest 20 commits
and puts any older ones in a `More` group that loads only when the user expands
it. When the push destination differs from the upstream, a `Pushed to
<push destination>` section lists the commits already pushed there but not
upstream; it starts closed in a new view and renders at most 20 rows when
expanded. When the upstream differs from that push destination, an `Unpulled
from <upstream>` section lists the commits the push destination lacks; it also
starts closed and renders at most 20 rows when expanded. The header renders a
`Tag: <short> <tag> <subject>` line when a tag points at `HEAD`, and omits it
otherwise. Enter (`common.visit`) on a commit row opens its revision view, and
the user's fold choices survive a refresh. A repository with no baseline, a
detached `HEAD` or no commits renders a labeled fallback header
(`Unpushed (no upstream)`, `Unpushed (detached HEAD)`, `Unpushed (unborn branch)`,
`Recent commits (no commits)`) instead of inventing a ref; with no baseline there
is no Pushed section.

Log filters compose with the selected ref set and with author, message and literal
path limits. Dates use Git date expressions. `--first-parent` follows only the
first parent at merges; `--merges` and `--no-merges` restrict commit membership.
Other log menu actions (including reflog object lists, other/related revisions and
matching refs) remain planned; visible menu entries are not a support promise.
Plain log rows open the revision view on Enter (`common.confirm`), and select
mode uses `select.inspect` to open it without dropping marks. The reflog,
line-history, refs and cherry views share the `refs` scope, `file-at-revision` shares the
`revision` scope, and server-emitted `magit://revision/<oid>` links on commit and
ref rows target the revision view. See [log menu keys](./KEYMAPS.md#541-log-menu-supported-subset).

The paused merge-backend todo editor rejects `update-ref` commands; repositories using `rebase.updateRefs=true` cannot use it. A prepared initial todo is removed after execution starts, including when `edit` pauses Git or replay conflicts; the caller remains usable for refresh, conflict resolution and explicit `rebase.continue` or abort. A started execution failure reports its readable Git effect without restoring the prepared editor or automatically aborting the real operation.

Prepared initial todos may display `reword` and `squash`; launching them threads the registered commit-message editor so Git's replay callbacks open the same managed draft lifecycle as an ordinary commit message. Without that managed editor the launch stays refused rather than falling back to an ambient terminal editor.

Instant fixup/squash preparation supports only a non-root target in the linear
ancestry of `HEAD`, with staged changes and no tracked unstaged changes,
untracked files, or active Git operation. Preparation is read-only and binds
the repository, full target-to-`HEAD` membership, `HEAD` attachment, and exact index.
| **Merge / conflicts** | `magit-merge` + unmerged | Unmerged section; per-conflict actions | take ours/theirs, mark resolved, open merge tool (client effect `openMergeTool`), continue, abort | R-7.1 |
| **Sequencer** | `A`, `V` | In-progress cherry-pick/revert | continue, skip, abort | 7 |
| **Commit message** | with-editor buffer | Native real Git file; companion staged diff, history recall (R-EDIT-HISTORY), trailers and lint remain roadmap | confirm, cancel; planned history prev/next, add trailer | R-EDIT |
| **Process log** | `magit-process-buffer` | Every Git invocation: args, exit code, duration, output, hook output | visit, copy command, clear | Completed (archive) |
| **Blame** | `magit-blame` | Annotated file: one row per line carrying short hash, author, date and summary, rendered as an `Other("blame")` view opened through `view/open` with `{path}` and optional `{revision}` (default the worktree file); real file buffers of tracked files show one `textDocument/inlayHint` per line labeled with its short hash and author (no code lens) | common confirm (opens the row's commit revision), refresh and quit; menu actions (show commit, blame at parent, copy hash, chunk navigation) remain Planned R-8.1 | R-8.1 |
| **File at revision** | `magit-find-file` | Read-only content of one path at a `revision`, rendered as an `Other("file-at-revision")` view opened through `view/open` with `{revision, path}`; no virtual document and no diff-against-worktree action yet | common navigation, refresh and text mode | R-5.3 |
| **Bisect** | `magit-bisect` | In-progress section: good/bad/skip log, candidate | good, bad, skip, run, reset | R-8.2 |
| **Worktrees** | `magit-worktree` | List with branch/path/state | add, checkout, move, delete, visit | R-8.2f |
| **Submodules** | `magit-submodule` | Modules section and list | add, register, update, sync, fetch, populate, unpopulate | R-8.2 |
| **Remotes / config** | `magit-remote`, `magit-gitconfig` | Remote menu actions from status; no dedicated remote-list or config view yet | add, rename, remove with confirmation, configure fetch/push URLs, prune; set upstream/pushRemote planned | T042; remaining R-6.3 |
| **Patches** | `w`, `W` | `git am`/`apply`, `format-patch`; in-progress am | apply, continue, skip, abort | R-8.2 |
| **Notes / ignore / run** | `T`, `i`, `!` | Notes; gitignore targets; run arbitrary git command | per command | R-8.2a |
| **Repository list** | `magit-list-repositories` | Multi-repo overview | open status | R-9.3 |
| **Dispatch / help** | `magit-dispatch` | Generated from the command registry and keymap manifest | invoke by key | Completed (§10/archive) |
| **Menus** | transients | commit, branch, fetch, pull, push, merge, rebase, stash, tag, reset, cherry-pick, revert, bisect, remote, submodule, worktree, diff, log, ignore, patch | §3.11 | R-5.1 / R-5.2 |

The remote menu (`M`) supports add, rename, confirmed removal, configuration of
an existing remote's fetch/push URLs, and pruning stale tracking refs. URL
configuration preserves other remote settings; cancelling removal leaves the
remote unchanged. Prune-refspecs, unshallow and default-branch updates remain
planned. See [remote menu keys](./KEYMAPS.md#544-remote-menu-supported-subset).

The tag menu (`t`) creates lightweight tags at a prompted revision (default
`HEAD`), resolved directly to a commit without switching branches or honoring
signing configuration. Tag deletion remains supported; release and prune remain
planned, and T071 owns annotated and signed tags. See
[tag menu keys](./KEYMAPS.md#543-tag-menu-supported-subset).

---
