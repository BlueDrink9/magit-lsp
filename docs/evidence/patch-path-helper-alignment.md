# Patch-path helper alignment evidence (ad hoc, base `ac79191`)

## Change

- `src/path.rs`: added the strict seam `canonical_existing` (filesystem
  `canonicalize` plus verbatim-prefix stripping, no lexical fallback);
  `canonical` now delegates its success arm to it, fallback arm unchanged.
- `src/commands.rs`: `resolve_patch_path` resolves both the candidate and the
  root through `crate::path::canonical_existing` instead of raw
  `Path::canonicalize`. Refusal strings, their precedence (option-like, then
  candidate, then root), containment (`starts_with` plus `strip_prefix`),
  file/open checks and the repository-relative return are untouched.

## A1 — structural alignment (Linux)

`rg -n "canonicalize|canonical_existing" src/commands.rs` in the resolver
region shows only the two `crate::path::canonical_existing` calls; no raw
`.canonicalize()` remains in `resolve_patch_path`. Successful in-root
relative, absolute and nested inputs still resolve repository-relative
(`patch_path_tests::git_facing_patch_path_is_repository_relative`).

## A4 — verification (Linux)

`make test-rust FILTER="--lib --test patch_apply"` → exit 0 (`ok: rust`,
log `build/test-logs/rust.gdZx5E`):

- lib: 95 passed, 0 failed (includes new `path::tests::
  canonical_existing_resolves_but_never_falls_back`,
  `commands::patch_path_tests::patch_path_refusals_keep_their_strings_and_
  precedence`, and Unix `patch_path_symlinks_resolve_through_the_filesystem`).
- `patch_apply`: 6 passed, 0 failed — preflight/missing/outside refusals and
  their worktree/index non-mutation assertions remain green.

Narrow filters confirm the new tests run: `--lib canonical_existing` → 1
passed (`build/test-logs/rust.cWTTDc`); `--lib patch_path` → 3 passed
(`build/test-logs/rust.L9VgXE`). No behavior change on Linux: the
`canonical` lexical fallback also requires existence on Unix (normpath
`normalize` is `canonicalize` there), so strict-vs-fallback coincide for
missing inputs — verified empirically during development, not assumed.

## Platform note

Windows verbatim-prefix stripping and hosted behavior are unchanged in code
path but proven only by inspection here. Real verbatim/platform proof is
deferred to hosted Windows CI on the user's next push; nothing above claims
it ran locally. No push was made from this change.
