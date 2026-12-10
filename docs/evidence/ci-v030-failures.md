# CI v0.3.0 push failures — Parts 1/2 + 2/2 record

Base: `f50c2f9`. Part 1 (CI lanes): `19b364e`
(`ci: provision locked vscode-deps before formatter-consuming jobs`).

## Part 2/2 — absorb tests on Windows/macOS (this change)

- `tests/commands.rs`: `mod absorb` is now `#[cfg(unix)]`, matching the
  existing per-test Unix gates (e.g. `mode_only_change_after_render_is_rejected_without_staging`).
  The unconditional module pulled the Unix-only absorb fixture helpers into
  the Windows `commands` target, which failed to compile there
  (`/tmp/fail.log:576`).
- `tests/commands/absorb.rs`: the `PermissionsExt` import is `#[cfg(unix)]`;
  the missing-`git-absorb` child `PATH` now mirrors every parent-`PATH`
  executable **except** `git-absorb` (first directory wins) instead of
  exposing only `git` and `sh`. Git's auxiliary shell helpers — including
  the `basename`/`sed`/`uname` used by Homebrew's `git-submodule` on macOS
  (`/tmp/fail.log:1303-1304`) — keep resolving, while the
  `git_absorb_available` probe (`src/git.rs:1390-1398`) still finds no
  candidate. `PATH` changes stay child-only; no test installs `git-absorb`;
  no production Git code changed.
- `rg -n 'cfg\(unix\)' tests/commands.rs tests/commands/absorb.rs` shows the
  gates (`mod absorb`, the import, all four absorb tests).

## Verification (Linux)

- `make test-rust FILTER="--test commands"` → exit 0,
  `test result: ok. 146 passed; 0 failed` (log `build/test-logs/rust.edbfPZ`).
- `make test-rust FILTER="--test commands absorb"` → exit 0,
  `test result: ok. 4 passed; 0 failed; 142 filtered out`
  (log `build/test-logs/rust.lWmSfB`): present, missing-guidance, failure and
  non-executable probe tests all pass, including the rewritten
  `absorb_without_git_absorb_warns_with_install_guidance` (status opens,
  both commands warn with the install URL, refresh still happens, unrelated
  `common.refresh` stays clean).
- Remaining warnings in both logs are pre-existing and outside this change
  (`src/session/commands.rs` unused import, `src/server/view_execution.rs`
  unused variable, `src/session.rs` unneeded `mut`, generator dead code).

## Not verified here (native-platform risk)

- Windows compile of the `commands` target is established by gate inspection
  only; actual Windows compile proof awaits a future hosted CI run
  (Windows lane is informational, `.github/workflows/ci.yml`).
- macOS `git submodule` helper resolution under the mirrored child `PATH`
  is reasoned from the failure log, not executed on macOS; Linux-local runs
  cannot claim native macOS/Windows pass. No hosted status claim is made.
