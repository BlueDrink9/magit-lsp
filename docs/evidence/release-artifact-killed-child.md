# Release-artifact lane: killed-child aggregate-count failure

The release workflow's artifact lanes run the `server_async` suite against the
shipped release binary. On all three artifact lanes the corrected killed-child
regression
`status_open_refresh_wait_reports_killed_git_child_as_acquisition_failure`
(`tests/server_async.rs`) failed at the aggregate-count assertion
(`:2124`, `1` vs `0`): the failure render arrived first, and a later logged
`status` invocation — not the killed child surviving — produced the count.

## Diagnosis

- VERIFIED — the kill fixture only self-kills the first matching invocation,
  before its subcommand echo; successors run the real Git
  (`crates/test-support/src/fake_git.rs:167-177`).
- VERIFIED — `invocation_count()` counts all logged matching subcommands, not
  killed children (`crates/test-support/src/fake_git.rs:432-440`), so a later
  real `status` run raises it regardless of the killed child.
- VERIFIED — release ignores the `MAGIT_LSP_WATCH_DEBOUNCE_MS` override
  (`src/cli.rs:103-110`, `src/watcher.rs:51-58`); the default is 250 ms
  (`src/watcher.rs:34-39`). The default 60000 ms harness debounce is explicitly
  dev-only (`crates/test-support/src/stdio.rs:189-198,237-245`). This is a real
  release/debug timing difference, not optimizer corruption.
- VERIFIED — watcher changes reach refresh-all (`src/server.rs:861-886`), a
  refresh can queue a successor before failure handling
  (`src/server/view_execution.rs:411-416,337-347`), and the failed view can be
  refreshed (`src/session.rs:3190-3192`, `src/status_view.rs:1242-1245`).
  A killed child that died before its echo never enters the gate, so no count
  assertion can identify it; only the pid-paired parent-side spawn-before-
  SIGKILL-reap evidence does.
- VERIFIED — acquisition failure stays interactive
  (`src/server/view_execution.rs:416-433`), so a deliberate follow-up refresh
  is a legitimate probe of the corrected oracle.
- INFERRED — a watcher follow-up accounts for the extra `status` on the
  artifact lanes; the supplied panic alone does not identify its trigger.
  The failure render was received before the count assertion, so the reported
  `1` is a later logged invocation.

## Correction (test-only, no production change)

The regression keeps the failure-promptness, no-gate-entry and pid-paired
spawn/reap assertions, replaces the absolute absence counts with causal
assertions, and adds a deliberate `common.refresh` follow-up (existing
`view/invoke` pattern) proving the view stays usable: a healthy render with
no loading/error text showing a file written before the refresh, plus a
surviving real `status` log entry.

## Verification (base `aa0eb2b`, Linux)

- Artifact: `/home/william/src/magit-lsp/target/release/magit-lsp`,
  sha256 `466280c6c59079288d80397a8990099c5ff8b89a97928c5c2ef6e3a49ca8eb45`
  (built 2026-12-09, predates this change; the test change does not alter the
  binary, so the artifact stays valid for the corrected regression).
- Focused, artifact target: `make test-rust-artifact
  MAGIT_LSP_BIN=/home/william/src/magit-lsp/target/release/magit-lsp
  FILTER="--test server_async
  status_open_refresh_wait_reports_killed_git_child_as_acquisition_failure"`
  → exit 0 (`ok: rust-artifact`).
- Full file, artifact target: same target with `FILTER="--test server_async"`
  → 89 passed, 1 failed. The failure is
  `rich::rich_server_folds_and_acknowledged_provider_across_visibility_and_refresh`
  (a version-string mismatch), unrelated to this change: it passes against a
  fresh debug build, so the stale pre-change artifact is at fault, not the
  test correction.
- Full-file fallback, debug target: `make test-rust FILTER="--test server_async"`
  → exit 0 (`ok: rust`; 90 passed / 0 failed), covering the corrected
  regression on current source.

No regression was skipped, and no macOS/Windows claim is made from Linux: the
non-Unix branches of this test do not exist (the test is `#[cfg(unix)]`), and
host-platform artifact behavior remains for CI.
