# Latest CI Windows path evidence (ad hoc Part 1/2, base `d5b4557`)

## Hosted failure (from the brief)

Hosted Windows CI failed `path::tests::canonical_existing_resolves_but_never_falls_back`:
the test compared `canonical_existing` (which strips the ordinary Windows
verbatim `\\?\` prefix per the `src/path.rs:19-28` contract) against the raw
`std::fs::canonicalize` spelling (which keeps `\\?\C:\…` on Windows). On Linux
both spellings coincide, so the mismatch only surfaces on hosted Windows.

## Change

- `src/path.rs` (`canonical_existing_resolves_but_never_falls_back` only):
  the expected value is now
  `strip_verbatim(std::fs::canonicalize(...))`, i.e. the contract-normalized
  canonical filesystem result. Production resolution, strict missing-path
  failure, and the adjacent `canonical_resolves_to_a_verbatim_free_stable_spelling`
  verbatim-free assertion are unchanged; the missing-path assertions
  (`canonical_existing` errors, `canonical_or_raw` returns the input verbatim)
  remain effective.

## Local verification (Linux)

`make test-rust FILTER="--lib path::tests"` → exit 0 (`ok: rust`, log
`build/test-logs/rust.v10oZC`): lib 7 passed, 0 failed (all `path::tests`).

## Platform note

Windows proof is explicitly pending hosted CI: Linux success cannot exercise
the verbatim-prefix path (`strip_verbatim` is a no-op off Windows). No push
was made from this change; no prior queue item was ticked.
