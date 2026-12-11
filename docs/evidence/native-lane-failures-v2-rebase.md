# Native-lane failures v2 — rebase-interactive completion gate (Part 2/3)

Base: `a69ffd2` (Part 1). Part 2 (rebase-interactive tests): this commit.
Do not tick: Part 3 (server_async prepared-rebase consumers) remains.

## Failure signatures (VERIFIED)

- Linux (`/tmp/fail4.log`, source-checks lane): only
  `rebase_merges_menu_flag_launches_and_recreates_the_merge` failed —
  `assertion 'left == right' failed, left: "0", right: "1"` at
  `tests/rebase_interactive.rs:1100`, i.e. the merge-count poll read `0`
  merges after the start-only barrier. The merge fixture already holds one
  merge before submit (`tests/rebase_interactive.rs:146-169`), and a
  mid-rebase read also reports `0`, so neither `0` nor `1` at that point
  proves the outcome.
- Windows (`/tmp/fail5_main.log:2141-2157`, informational Rust lane): both
  rebase-interactive tests failed in `wait_for_repository`
  (`tests/rebase_interactive.rs:176`, "timed out waiting for the detached
  rebase worker"). No Unix-only refusal branch existed, so the tests waited
  for a launch that cannot happen: prepared submit reaches
  `scope_with_lifecycle`, which returns "managed commit drafts require
  Unix" on non-Unix and exits before worker creation
  (`src/editor.rs:732-742`; `src/server/view_execution.rs:1943-1971`).
  The refusal travels as `window/showMessage`, not a response effect
  (`src/server/view_execution.rs:1965-1970`).

## Change (this change, tests only)

- `tests/rebase_interactive.rs`
  (`rebase_merges_menu_flag_launches_and_recreates_the_merge`): the wait
  now pairs the terminal Trace2 `exit` with the launch `sid` of the exact
  `--rebase-merges` invocation (start carries `argv`+`sid`, exit carries
  the same `sid` and a numeric code), so the wait ends on termination —
  success or failure — instead of on start. Final assertions check the
  successful (`code == 0`) terminal outcome first, then the one-merge
  graph, restored `refs/heads/main`, and absent `rebase-merge`/`rebase-apply`
  state; every failure path prints the matching exit codes plus a trace
  tail instead of a bare count poll.
- Both tests (`menu_selected_rebase_flags_reach_the_launched_git_rebase`
  unchanged on Unix): on non-Unix they exercise the same public
  menu/base-selector/edited-plan submit, then assert the async
  `window/showMessage` containing "managed commit drafts require Unix",
  exact unchanged repository state (HEAD/index/attachment/refs/worktree +
  no rebase state), a follow-up `view/resync` proving the transport still
  serves, and clean shutdown — without waiting for any launch event.
- No production, protocol, snapshot, timeout, sleep, or workflow change.

## Linux result (this change)

- Pre-change baseline with the ticket's command:
  `make test-rust FILTER="--test rebase_interactive"` → `ok: rust`
  (`build/test-logs/rust.wXXSGu`). The CI failure above is the observed
  Linux failure; the local pass is the flake's other face (a fast rebase
  beats the start-only barrier), which is exactly the race this change
  removes.
- Post-change, same command, three consecutive runs → `ok: rust` each:
  `build/test-logs/rust.UgTGdT`, `rust.KSZitv`, `rust.g8TOs8`
  (27 passed, 0 failed; warnings are pre-existing and unrelated).

## Explicitly pending hosted proof (not claimed)

- macOS/Windows CI must still run the corrected binary; Linux cannot
  execute the non-Unix refusal branches (they are compiled but
  `cfg!(unix)`-gated at runtime).
- No remaining failed-replay evidence: the new diagnostics (exit codes +
  trace tail) will name a failed invocation instead of passing a count
  poll, and nothing was weakened to obtain the green runs.
- Next user-triggered native CI covers the rebase-interactive binary on
  all three lanes with pass or enumerated failures.
