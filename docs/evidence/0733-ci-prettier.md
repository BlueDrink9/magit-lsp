# 07:33Z CI failures — Part 1: Prettier provisioning on native lanes

Base: `c799f27`. Part 1/5 (native Prettier 3.9.10): this commit.
Do not tick: batch completion is recorded by a later part.

## Root cause (VERIFIED)

- `scripts/generate_schema.rs:625-642` resolves `prettier` from `PATH` and
  fails readably when it is absent
  (`cannot run prettier from PATH (provided by the flake dev shell)`).
- `flake.nix:89` supplies Prettier only inside the Nix dev shell; the native
  macOS/Windows lanes deliberately run outside Nix
  (`.github/workflows/ci.yml:200-203`), so neither lane had it.
- The existing `Install StyLua 2.6.0` step does not supply Prettier.
- Pin oracle: `clients/vscode/package.json:57` pins `prettier` to `3.9.10`;
  the user brief mandates that exact pin on both native lanes.

## Mechanism (this change)

- Both `native-test` (macOS) and `windows-test` jobs now, after the StyLua
  step and before Test Rust:
  1. provision Node via `actions/setup-node@949feb2413d6458794dcd2491c4babbbce0c15c1`
     (`v7.1.0`, `node-version: '24'`) — the same pin already used in
     `release.yml:448` and `publish.yml:66`, consistent with existing
     workflow policy;
  2. run `npm install -g prettier@3.9.10` followed by `prettier --version`
     so the exact pin is asserted on-PATH in the installing step itself,
     where `run_prettier` resolves it.
- Explicit Node provisioning (rather than the runner image's preinstalled
  Node/npm): the image version is unpinned and outside this repo's control,
  so the install runs against a known toolchain, matching how
  release/publish lanes pin Node. No reliance on runner-image Node remains.
- Why a global npm install (rather than `make vscode-deps` or `npx`): the
  native lanes run outside `nix develop` and never install
  `clients/vscode/node_modules`, and the generator invokes the bare
  `prettier` binary from `PATH`, so only a global install on `PATH`
  satisfies the lookup without generator changes.
- Preserved: Linux flake route (untouched Linux jobs), pinned StyLua step,
  job gating (`needs`, `continue-on-error` on Windows only), top-level
  `permissions: contents: read`, and the new steps use the runner default
  shell like the adjacent steps (`npm`/`prettier` resolve under both
  macOS `bash` and Windows `pwsh`).

## Linux verification

- `make workflows-check WORKFLOW_FILES=.github/workflows/ci.yml` → exit 0
  (`ok: workflows-check`; scoped actionlint + shell lint).
- Linux flake route intact: host `prettier --version` → `3.9.10`
  (`/opt/env/default/bin/prettier`); no Linux job was modified.
- Log path: `make` target log under `build/test-logs/` per Makefile
  convention (digest `ok: workflows-check`).

## Hosted execution (explicitly deferred)

- Windows (`windows-2025`) and macOS (`macos-26`) install success cannot
  execute on Linux; success is proven only by hosted CI on the tag/main
  reruns (reported failures: tag run 48737284825, main run 48737274974).
- No local emulation of the native lanes was attempted.
