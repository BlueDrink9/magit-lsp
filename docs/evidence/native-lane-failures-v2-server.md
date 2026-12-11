# Native-lane failures v2 — server_async prepared-submit consumers (Part 3/3)

Base: `37b0e4e` (Part 2). Part 3 (server_async prepared-submit tests): this commit.
Tick the ad hoc item: Parts 1–3 complete, hosted proof pending.

## Failure signatures (VERIFIED)

- Windows (`/tmp/fail5_main.log:2453-2458,2505-2510`, informational Rust lane):
  managed-editor recv/edit-pause timeouts plus the readable Unix-only scope
  refusal. The same scope gate as Part 2 (`src/editor.rs:732-742`;
  `src/server/view_execution.rs:1943-1971`) affects all five prepared-submit
  consumers in `tests/server_async.rs` (`prepared_rebase_submit_through_real_server_keys_restores_caller`,
  `prepared_rebase_message_actions_drive_managed_editor_through_real_server_submit`,
  `prepared_rebase_edit_pause_is_abortable_from_usable_caller`,
  `prepared_rebase_conflict_can_be_resolved_and_continued_from_caller`,
  `stale_prepared_rebase_submit_pops_todo_and_reports_head_change`): no
  non-Unix branch existed, so the tests waited for an `editDocument` frame or
  a worker outcome that cannot happen — the submit is refused at
  `scope_with_lifecycle` before worker creation, and the stale-HEAD worker
  validation is likewise unreachable (`src/server/view_execution.rs:1965-1971,1995-1997`).
- The `message-actions` recv loop only accepts `editDocument`
  (`tests/server_async.rs:3853-3865`); the edit-pause test waits for worker
  completion before asserting the pause, and the stale test waits for a
  worker `HEAD changed` effect. Non-Unix has neither worker outcome.
- This is the same platform premise as Part 2, independent of its Linux
  completion race.

## Change (this change, tests only)

- `tests/server_async.rs`: new file-local `drain_until_managed_draft_refusal`
  helper acknowledges intervening renders while draining to the actual
  `window/showMessage` boundary (the success-only `wait_for_effects_message`
  is not reused as the refusal oracle). All five tests keep their full
  existing Unix outcomes — message-actions still covers both reword and
  squash, and stale-HEAD still exercises the worker's actual stale-state
  validation. On non-Unix each test keeps its public preparation/edit/submit
  coverage (including the synchronous `popView`) and branches only at the
  unsupported launch boundary: it asserts the async `window/showMessage`
  containing "managed commit drafts require Unix", no `editDocument` frame,
  exact unchanged repository state (HEAD/symbolic-ref/index/refs/worktree, no
  `rebase-merge`/`rebase-apply`; the stale case compares against
  `pre_dispatch`, including the external commit), a follow-up `view/resync`
  (stale: `common.refresh` plus the caller render) proving the transport
  still serves, and clean shutdown — without waiting for `editDocument` or a
  worker completion.
- No production, protocol, snapshot, timeout, sleep, or workflow change.

## Linux result (this change)

- `make test-rust FILTER="--test server_async"` → `ok: rust`
  (90 passed, 0 failed; warnings in `build/test-logs/rust.1MxkIp` are
  pre-existing `src/` lints, unrelated to this test-only change).

## Explicitly pending hosted proof (not claimed)

- macOS/Windows CI must still run the corrected binary; Linux cannot
  execute the non-Unix refusal branches (they are compiled but
  `cfg!(unix)`-gated at runtime).
- Next user-triggered native CI covers the server_async binary on all
  three lanes with pass or enumerated failures.
