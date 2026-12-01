# SPLIT-WIRE schema tooling verdict (P3): the generator binary stays

Base: `09e58df`. Verdict: do not move `src/bin/generate-schema.rs` or
`scripts/generate_schema.rs` into `magit-lsp-wire`. The remaining schema
inputs are behavior-attached, not plain data:

- `Effect` carries Git-failure behavior via `Effect::from_git_failure`
  (`src/errors.rs:115-117`), which needs `GitFailure`.
- `Menu::base_command` calls into `crate::menus` (`src/menu.rs:63-66`).
- The wire crate documents that `Menu`/`Effect` and their direct users stay
  in the lib (`crates/wire/src/protocol.rs:390-395`); `src/protocol.rs:1-7`
  lists what stays and why.
- Lighter option also rejected: re-pointing imports at wire paths leaves the
  `magit_lsp` lib link in place, so there is no rebuild win.

Moving the binary would therefore drag server behavior into the wire crate,
against its zero-`magit-lsp`-dependency, plain-data constraint. P1+P2 are the
deliverable; this part amends the SPLIT-WIRE completion.

## Timings (`make schema-check`, base `09e58df`)

- Cold (after `cargo clean`): 56.4 s wall (`real 0m56.432s`).
- Warm after a one-line lib-linked edit: 16.3 s wall (`real 0m16.334s`).
- Warm with no changes: 0.19 s wall (`real 0m0.192s`).

## Checks

- `make schema-check` green; `git status --porcelain -- docs/schema/` empty
  (generated artifacts byte-identical).
- Header on `src/bin/generate-schema.rs` states the binary must stay linked
  to `magit_lsp` and cites `src/protocol.rs:1-7`.
