# 07:33Z CI failures Part 4/5 — signoff rebase completion gate (test-only)

Base: `969c86a`. Do not tick: Part 5 remains.

## Failure signature (from ticket)

- Main run `48737274974` failed at `tests/rebase_interactive.rs:1041`
  (`menu_selected_rebase_flags_reach_the_launched_git_rebase`): the
  post-submit wait polled only the rewritten subjects (`one\ntwo`), which can
  read final before Git cleans up the `rebase-merge`/`rebase-apply` state
  directory, so the rebase-state assertion after it races completion.
- Missing/todo and unknown-mode log signatures alone do not establish another
  production defect.

## Change (this change, tests only)

- `tests/rebase_interactive.rs`
  (`menu_selected_rebase_flags_reach_the_launched_git_rebase`): the server now
  spawns with `GIT_TRACE2_EVENT` pointed outside the worktree (same as the
  neighboring `--rebase-merges` test), and the wait pairs the terminal Trace2
  `exit` with the launch `sid` of the exact `--signoff` rebase invocation, so
  the wait ends on termination instead of on the subject poll. Final assertions
  check the successful (`code == 0`) terminal outcome first, then the
  `one\ntwo` graph, both signoff trailers, restored `refs/heads/main`, and
  absent `rebase-merge`/`rebase-apply` state; every failure path prints the
  matching exit codes plus a bounded trace tail.
- Non-Unix refusal branch unchanged; no production, protocol, snapshot,
  timeout, sleep, or workflow change.

## Linux result (this change)

- `make test-rust FILTER="--test rebase_interactive"` → `ok: rust`
  (`build/test-logs/rust.LO4Rg2`; 27 passed, 0 failed; warnings pre-existing
  and unrelated).

## Explicitly pending hosted proof (not claimed)

- macOS/Windows CI must still run the corrected binary; Linux cannot execute
  the non-Unix refusal branch (compiled but `cfg!(unix)`-gated at runtime).
- Native proof deferred to hosted CI.
