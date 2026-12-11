# Latest CI native-lane failures — Part 3: Windows rebase-gate premise (this change)

Base: `5f00d1d`. Part 3 (Windows `plain_harness` rebase premise): this commit.
Prior parts: Part 1 `cb2d9a6` (pinned StyLua 2.6.0 + `--no-fail-fast` on native
lanes), Part 2 `4f5cf2f` (`commit-head-operations` settled barriers).

## Root cause (VERIFIED)

- The three informational Windows `plain_harness` failures
  (`/tmp/fail3.log:1800-1830`) share one cause, not OID nondeterminism:
  non-Unix `bind_listener` always errors (`src/editor.rs:1620-1625`),
  `start_listener` records `None` (`src/editor.rs:1150-1159`), and the Plain
  prepared submit refuses before execution when `socket_path` is `None`
  (`src/server/view_execution.rs:1741-1789`). The original `HEAD`/history
  therefore survive, explaining all three state assertions.
- The refusal oracle is `Rebase failed: the editor bridge is not running`
  (`src/server/view_execution.rs:1780,1787-1788`) with exact unchanged
  repository state; the existing non-Unix managed-draft refusal policy
  (`tests/plain_draft_windows.rs:1-11`) is the precedent.

## Change (this commit)

- `tests/plain_harness.rs`: the three tests keep their full read-only
  preparation/cancellation/watcher assertions on all platforms and split only
  the post-submit outcome at the socket-gate boundary. Unix keeps the exact
  mutation oracles (OID/content/conflict/abort/continue); non-Unix asserts the
  readable bridge refusal, exact unchanged repository state
  (`plain_gate_state` / full commit subjects / clean porcelain), a still-serving
  transport (non-empty code actions), and a clean close. No production, protocol,
  or generated-artifact change.

## Linux result (this change)

- `make test-rust FILTER="--test plain_harness -- <three tests>"` → `ok: rust`
  (3 passed; warnings in `build/test-logs/rust.ckwGeH` are pre-existing and
  unrelated: unused import/variable/mut in `src/session/commands.rs`,
  `src/server/view_execution.rs`, `src/session.rs`, schema scripts, and
  `tests/plain_harness.rs:466`).
- Full `make test-rust FILTER="--workspace --locked --no-fail-fast"` → `ok: rust`
  (`build/test-logs/rust.FQjmtk`). First attempt hit one unrelated flake,
  `plain_commit_editor_manual_instructions_cancel_pending_git_run` (pump
  condition timeout, `build/test-logs/rust.puts05`); it passes in isolation
  and on the full re-run, and this change does not touch that test.

## Explicitly pending hosted proof (do not claim)

- macOS/Windows native CI must still run schema plus the formerly masked later
  binaries and the Windows refusal branches; Linux cannot execute them.
- Next user-triggered native CI covers them with pass or enumerated failures.
- Windows socket/draft implementation stays out of scope (deferred phase); the
  lane is not turned off and its refusal expectations are explicit, not silent.
