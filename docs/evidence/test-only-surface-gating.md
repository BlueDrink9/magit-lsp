# Test-only surface gating (TASKS "Test-only surface gating")

Ticket: `build/tickets/gate-test-only-cli-args.md`. Queue item: "Gate test-only
CLI arguments behind a debug/test build" (`TASKS.md`, Optional and unscheduled).
Base `19ade49`. Verification is Linux-only.

The shipped server must expose no testing knob: a release-shaped build rejects
the test-only command-line option and ignores the test-only environment
overrides, while debug/test builds keep accepting them so the existing seam
tests stay deterministic.

## Mechanism (one switch, applied uniformly)

- `src/cli.rs:27` — `pub const TEST_ONLY_KNOBS: bool = cfg!(debug_assertions)`.
- `src/cli.rs:116` — `parse_server_args(args, test_only)`; `dispatch` passes
  `TEST_ONLY_KNOBS`, so only a debug/test build parses `--open-promise-ms` (both
  spellings). A release shape falls through to `unknown option ...`, the same
  usage-error path (`Done(2)`, no server) as any other unknown option.
- `src/cli.rs:105` — `test_only_env(name)` returns `None` in a release build;
  every test-only environment override reads through it.
- `USAGE` no longer advertises `--open-promise-ms`, so the help text describes
  no testing knob in either shape.

## Inventory (every src-read knob)

| Surface | Read at | Classification | Release shape |
| --- | --- | --- | --- |
| `--open-promise-ms <ms>` | `src/cli.rs:116-135` | test-only (T122 deferred-open seam; "not a user-facing tuning knob", `docs/evidence/status-view-start-open.md`) | rejected: `unknown option \`--open-promise-ms…\``, not advertised |
| `MAGIT_LSP_DRAFT_DELIVERY_TIMEOUT_MS` | `src/server/plain.rs:1166` | test-only deadline override | ignored |
| `MAGIT_LSP_DRAFT_OPEN_TIMEOUT_MS` | `src/server/plain.rs:1178` | test-only deadline override | ignored |
| `MAGIT_LSP_WATCH_DEBOUNCE_MS` | `src/watcher.rs:53` | test-only timing override (`TASKS.md:148`) | ignored |
| `MAGIT_LSP_WATCH_ARM_GATE` | `src/server.rs` (`ensure_watcher` test seam) | test-only: holds the recursive watcher walk after its start marker so tests prove key/view dispatch arms off the caller thread | ignored |
| `MAGIT_LSP_WIRELOG` | `src/wirelog.rs:124` | shipped diagnostic: the release workflow records wire traffic from the **release** binary (`.github/workflows/release.yml:485`, `native-vscode-artifact-check`) | honored (deliberately not gated) |
| `MAGIT_LSP_LOG`, `MAGIT_LSP_LOG_FILE`, `MAGIT_LSP_CONFIG`, `NO_COLOR`-style user env | `src/logging.rs`, `src/config.rs` | shipped user-facing configuration | honored |
| `MAGIT_LSP_REBASE_PLAN_FILE`, `MAGIT_LSP_EDITOR_SOCKET`/`MAGIT_LSP_EDIT_ID`/`MAGIT_LSP_EDITOR_TOKEN`/`MAGIT_LSP_EDIT_SCOPE`, `MAGIT_LSP_TRACE`, `MAGIT_LSP_SEQUENCE_EDITOR` | `src/rebase_sequence_editor.rs:7`, `src/editor.rs`, `src/runner.rs:153` | internal server↔helper protocol, not user knobs | n/a |
| `MAGIT_LSP_TEST_*` | none read by `src/` (`rg 'MAGIT_LSP_TEST' src crates` is empty) | harness-side test selectors only | n/a |

No other test-only flag or environment name is parsed or read by `src/`.

## Release-shape proof (tests, not a hand-run release binary)

- `tests/server_async.rs:4219` `release_shape_refuses_the_test_only_open_promise_flag`
  — the release shape (`test_only = false`) refuses both `--open-promise-ms 0`
  and `--open-promise-ms=0` with `unknown option ...`; the debug/test shape
  (`TEST_ONLY_KNOBS`, asserted true under `cargo test`) accepts both and yields
  `open_promise_ms = Some(0)`; `--config` still parses in the release shape.
- `tests/server_async.rs:4250` `the_usage_text_never_advertises_the_test_only_flag`
  — `--help` omits `open-promise-ms`.
- `tests/server_async.rs:4263` `an_unknown_server_option_is_a_usage_error_without_a_server`
  — a refused option returns `Done(2)` (non-zero exit) with the message on
  stderr and never a `Server` outcome, i.e. no server start.
- Debug-shape acceptance (A1) is exercised end to end by the existing seam
  tests that spawn the dev server with `--open-promise-ms` (`30000` at
  `tests/server_async.rs:400`, `10000` at `:466`, `0` at `:1470` and `:1608`,
  `tests/server_async/repository.rs:1167`/`:1634`, `tests/server_async/rich.rs:854`).

`cfg!(debug_assertions)` being `false` in a release profile is the standard
library contract (INFERRED for a `--release` build; the gate itself is proven by
the parameterised parser test above, which runs the release branch in the same
`cargo test` binary).

## In-tree passer migration and the artifact lane

- `crates/test-support/src/stdio.rs:60` — `dev_binary_selected()` reports
  whether the spawn resolves the Cargo dev server; `make test-rust-artifact`
  selects a release-shaped binary through `MAGIT_LSP_BIN`, which refuses the
  flag.
- The seven real-pipe tests whose *assertion* depends on the flag (listed above)
  return early when `dev_binary_selected()` is false, so the required release
  lane (`release.yml:145`) does not spawn a server with a flag it must reject.
- The debounce/deadline overrides need no caller change: a release binary
  ignores them, so a pinned value simply has no effect there (its assertions do
  not depend on the value).
- `scripts/open-promise-server.sh` runs `target/debug/magit-lsp` (the dev
  build), so it keeps working unchanged.

## Acceptance

- A1 (test): debug/test build accepts `--open-promise-ms 0` — seam tests above.
- A2 (test): release-shaped build rejects/omits it — parser, usage and
  usage-error tests above.
- A3 (check): inventory above; only `MAGIT_LSP_WIRELOG` stays honored in a
  release build, because it is a shipped diagnostic the release workflow itself
  depends on (recorded, not a test knob).
- A4 (check): `docs/PROTOCOL.md` and `README.md` never documented
  `--open-promise-ms` (`rg 'open-promise' docs/PROTOCOL.md README.md` is empty),
  so no doc change is needed; the flag stays described in the T122 evidence note.
