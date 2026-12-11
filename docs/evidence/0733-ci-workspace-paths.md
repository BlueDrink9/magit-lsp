# 07:33Z CI workspace-path failures (Part 3/5): test oracle correction

## Corrected premise

The brief's production-normalization premise is NOT established. Verified:
workspace discovery already normalizes roots through the shared
`crate::path::canonical` contract (`src/git.rs:2787`), and the ambiguous
`view/open` refusal prints those normalized roots directly
(`src/server/view_execution.rs:199-219`). The mismatch was the test oracle:
`view_open_without_repo_path_refuses_ambiguous_workspaces`
(`tests/server_async/repository.rs:658`) asserted with raw
`std::fs::canonicalize` (`:676`), which on Windows keeps the verbatim
`\\?\` disk/UNC prefix that production strips (`src/path.rs:26-28, :45-75`).
No production edit was made.

## Fix

The test now asserts both ambiguous roots under the shared canonical display
contract (`magit_lsp::path::canonical`), preserving all existing
ambiguity-refusal and no-side-effect assertions (error contains "ambiguous",
no `view/render`/`view/keymap`, refused open allocates no view id).

## Linux verification

- Command: `make test-rust
  FILTER="--test server_async
  repository::view_open_without_repo_path_refuses_ambiguous_workspaces"`
- Result: `test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 89
  filtered out` (log: `build/test-logs/rust.3kiDxw`, tail shows `running 1
  test` / `.` / the ok line above; warnings only, pre-existing dead-code
  lints).
- Reported Windows runs 48737284825 / 48737274974
  (`/tmp/fail6_tag.log`, `/tmp/fail6_main.log`): Windows confirmation is
  explicitly deferred to hosted CI; on Linux `canonical` coincides with
  `std::fs::canonicalize`.
