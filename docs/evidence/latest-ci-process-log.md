# Latest CI process-log tokens evidence (ad hoc Part 2/2, base `34bd093`)

Part 1/2 is `docs/evidence/latest-ci-windows-path.md` (Windows
`canonical_existing` expectation, committed as `34bd093` on top of the ticket
base `d5b4557`).

## Hosted failure (from the brief)

Hosted macOS CI failed `stderr_tokens_survive_semantic_token_encoding`
(`tests/process_log.rs:19`): the test recorded two stderr records into the
process-global ring and asserted the decoded `semantic_tokens::encode` output
holds exactly 2 global `error`/`warning` tokens. The process log view renders
the whole process-global ring, not just the current repository
(`src/process_log.rs:40-42`), and the ring is process-global
(`src/runner.rs:134-137`) while `TestSession::new` only stores the repo path
(`crates/test-support/src/session.rs:89-115`; `src/session.rs:1287-1304`), so a
sibling record in the same test binary (e.g. the concurrent real hook error
from `a_failed_commit_renders_its_arguments_exit_and_stderr_in_the_process_log`,
`tests/process_log.rs:183-215`) contributes extra `error`/`warning` tokens and
the unscoped count is invalid by construction. Locally the suite passes when
scheduling hides the sibling; on hosted macOS the extra token surfaced.

## Change

- `tests/process_log.rs` (`stderr_tokens_survive_semantic_token_encoding`
  only): the test captures its two owned record IDs from
  `runner::global_log().record` (which returns the ID), records a deterministic
  unrelated failed record (`unrelated noise` stderr), and scopes the decoded
  token assertions to the owned `process-log:record:<id>` node ranges
  (`src/process_log.rs:86-99` derives nodes from record IDs; `:121-124`
  records their line ranges). Exact encoded line/start/length assertions for
  both owned stderr messages and the `ErrorMsg`/`WarningMsg` role mappings are
  retained; no global clear and no fixed global count is introduced. The noise
  record's own error span is asserted present in the unscoped decode, so the
  old `assert_eq!(stderr.len(), 2)` fails even when this test runs alone.

## Local verification (Linux)

`make test-rust FILTER="--test process_log"` → exit 0 (`ok: rust`, log
`build/test-logs/rust.QTulNl`): 5 passed / 0 failed with normal concurrency.
`make test-rust FILTER="--test process_log -- --exact stderr_tokens_survive_semantic_token_encoding"`
→ exit 0 (`ok: rust`, log `build/test-logs/rust.EmfKUH`): 1 passed / 4
filtered out, so the scoped assertions hold with no sibling records present.

## Platform note

macOS proof is explicitly pending hosted CI: the race is scheduling-dependent
and Linux cannot force the sibling interleave. No push was made from this
change; no prior queue item was ticked.
