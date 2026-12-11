# Native-lane failures v2 — StyLua syntax features (Part 1/3)

Base: `0a10024`. Part 1 (native StyLua syntax features): this commit.

## Failure signature (VERIFIED)

- Schema generation pipes Lua through StyLua from `PATH`
  (`scripts/generate_schema.rs:579-588,677-704`).
- The 06:39Z push native lanes failed with LuaJIT rejected and only
  `All`/`Lua51` available (`/tmp/fail5_tag.log:2040`).
- `.stylua.toml:1-5` mandates `syntax = "LuaJIT"`, so a default-features
  StyLua build cannot parse the canonical config.

## Root cause (VERIFIED)

- Upstream StyLua v2.6.0 omits the syntax features from its defaults
  (`https://raw.githubusercontent.com/JohnnyMorganz/StyLua/v2.6.0/Cargo.toml`)
  and gates `LuaVersion::LuaJIT` on the `luajit` feature
  (`https://raw.githubusercontent.com/JohnnyMorganz/StyLua/v2.6.0/src/lib.rs`).
- Cargo `--version` is an exact triplet, not a caret range, and defaults
  alone do not enable optional syntax features
  (`https://doc.rust-lang.org/cargo/commands/cargo-install.html`,
  `--version` and Feature Selection).
- The locked nixpkgs pin (`flake.lock:9`
  `04906337b6d53e8bb0eaf0470ae9f070a4d4eb55`) supplies StyLua 2.6.0 with
  features `lua54`, `luajit`, `luau`
  (`.../pkgs/by-name/st/stylua/package.nix` specifies version 2.6.0 and
  those features; `flake.nix:88` supplies it).
- The verified cause is therefore missing build features, not an
  incompatible release: downgrading StyLua or changing `.stylua.toml`
  syntax is unnecessary, and both are preserved.

## Fix (this change)

- Both native installs now build exactly StyLua 2.6.0 with the locked Nix
  syntax feature set, keeping `--locked` and default features:
  `cargo install stylua --version 2.6.0 --locked --features lua54,luajit,luau`
  (`.github/workflows/ci.yml:204-205,247-248`).
- `docs/FORMATTING.md:61` records the required Cargo feature invocation.
- No `.stylua.toml`, flake input, generated-byte, native `--no-fail-fast`,
  or informational Windows-policy change.

## Behavioral parity guard

- The existing native schema drift suite is the parity guard:
  `tests/schema.rs:54` (`drift_check_reports_every_changed_artifact`)
  calls `write_all` and checks canonical output, exercising config parsing
  and canonical Lua output end to end; the native Test Rust steps already
  run this suite (`.github/workflows/ci.yml:207-208,250-251`).
- No setup-only test is added; this guard is retained rather than
  duplicated.

## Explicitly deferred (not claimed)

- Numeric Nix/native pin-match automation (a checker comparing the locked
  Nix package version/features against the workflow invocation) is
  deferred, not implemented.
- Hosted schema/macOS/Windows success remains CI-deferred: Linux lint
  (`make workflows-check`) validates the workflow, not the hosted
  install or test outcome.
