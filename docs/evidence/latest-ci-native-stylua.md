# Latest CI native-lane failures — Part 1: StyLua provisioning (this change)

Base: `5f00d1d`. Part 1 (native StyLua + no-fail-fast): this commit.

## Root cause (VERIFIED)

- `scripts/generate_schema.rs:579-599` resolves `stylua` from `PATH` and
  fails readably when it is absent
  (`cannot run stylua from PATH (install StyLua 2.6.0)`).
- `flake.nix:88` supplies StyLua only inside the Nix dev shell; the native
  macOS/Windows lanes deliberately run outside Nix (`ci.yml:177-188`), so
  neither lane had it.
- `cargo test` fails fast by default, so the older macOS run stopped at the
  `process_log` failure (`/tmp/fail_old.log:3356-3381`) before ever reaching
  the `schema` binary. With `process_log` fixed, the current macOS run
  reaches `schema` and fails ten drift tests on the missing binary
  (`/tmp/fail3.log:3873-3919`; failures itemized at `:3922-3936`:
  `catalog_is_committed_and_participates_in_drift_detection`,
  `drift_check_reports_every_changed_artifact`,
  `luals_annotation_drift_is_reported`,
  `shared_client_lists_participate_in_drift_detection`,
  `shared_lists_participate_in_drift_detection`,
  `standalone_capability_levels_detect_tamper_and_missing_file`,
  `standalone_payload_tables_detect_tamper_and_missing_file`,
  `standalone_worked_exchanges_detect_tamper_and_missing_file`,
  `typescript_declaration_drift_is_reported`,
  `worked_exchange_unexpected_numeric_parts_are_stale_and_removed`).

## Pin alignment (VERIFIED)

- Mandate: `docs/FORMATTING.md:61` requires StyLua 2.6.0 on `PATH` for
  schema generation; locked nixpkgs `04906337b6d53e8bb0eaf0470ae9f070a4d4eb55`
  (`flake.lock:9`) whose `pkgs/by-name/st/stylua/package.nix` specifies 2.6.0.
- This change installs exactly `stylua --version 2.6.0 --locked` from
  crates.io on both native jobs. No formatter version is weakened and no
  generated client file is touched.

## Installation / PATH mechanism (inspected, hosted proof pending)

- Both `native-test` and `windows-test` run
  `cargo install stylua --version 2.6.0 --locked` immediately after
  `dtolnay/rust-toolchain@stable` and before Test Rust (`ci.yml:200-208`,
  `:243-251`). The step assumes no host binary: fresh hosted runners have
  none, and `cargo install` provides it.
- `cargo install` places the binary in `CARGO_HOME/bin`
  (`/Users/runner/.cargo` on macOS per `/tmp/fail3.log:3925-3927`), which the
  toolchain action keeps on `PATH` for subsequent steps, so the existing
  `run_stylua` `PATH` lookup resolves without test or generator changes.
  crates.io source build is the same invocation on both runners, so there is
  no per-OS URL or shell split (the step uses the runner default shell, as
  the adjacent Test Rust step does).
- `make workflows-check WORKFLOW_FILES=.github/workflows/ci.yml` passes
  (scoped actionlint + shell lint); Linux cannot execute the macOS/Windows
  hosted steps, so install success is proven only by user-triggered CI.

## Fail-fast masking and pending coverage (explicitly not green)

- Both native Test Rust steps now append `--no-fail-fast` (`ci.yml:208`,
  `:251`), so a failing integration binary no longer conceals the later
  ones. Local workspace unmasking belongs to Part 3's named Make target.
- Later native-workspace coverage stays unverified: the failing `schema`
  binary stopped the macOS run before the alphabetically later binaries
  (semantic tokens through wirelog per the orchestrator report) executed.
  Treat them as unexecuted, not passing.
- Out of Part 1 scope (later parts): the single `ui-test`
  `commit-head-operations` failure
  (`/tmp/fail3.log:3996-4048`: expected `Unstaged changes (0)`, got
  `Unstaged changes (1)` with `M f.txt`) and the three informational Windows
  `plain_harness` failures (`/tmp/fail3.log:1800-1830`:
  `plain_gate_background_refresh_preserves_todo_offer_without_rich_notifications`,
  `plain_gate_rebase_conflict_is_readable_and_abort_restores_exact_state`,
  `plain_gate_rebase_selected_base_edited_todo_continue_and_cancel`).
