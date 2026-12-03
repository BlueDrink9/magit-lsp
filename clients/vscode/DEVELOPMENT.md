# Developing the VS Code client

Developer documentation for the `clients/vscode` extension. The user-facing
page (install, use, custom command bindings and fold mirroring) is
[README.md](README.md). The server installation options are in
[client installation](../../docs/CLIENT_INSTALL.md).

## Requirements

- VS Code 1.85 or newer (or a compatible build such as VSCodium).
- A Rust toolchain to build the `magit-lsp` server.
- Node.js 22 or newer for the client test suites, with pnpm for the
  repository's `make` targets.

## Build the server

From the repository root:

```sh
make build                 # or: cargo build
./target/debug/magit-lsp keymap --check   # smoke-test the binary
```

## Run it from source

1. Build the server (above).
2. Open this repository in VS Code.
3. Press <kbd>F5</kbd>. `.vscode/launch.json` starts an Extension Development
   Host with `clients/vscode` loaded and this repository as the workspace.
4. In the new window run **Magit: Open Status** from the command palette.

By default `magit-lsp.server.source` is `auto`: the extension uses an explicit
`magit-lsp.server.path`, then a version-compatible `magit-lsp` on `PATH`, then
the pinned release downloaded into extension storage. Point it at a built binary
in your workspace or user settings:

```json
{
  "magit-lsp.server.path": "/home/you/src/magit-lsp/target/debug/magit-lsp",
  "magit-lsp.profile": "standard"
}
```

Set `magit-lsp.server.source` to `system` to use only an explicit path or a
`PATH` binary and never download, or to `managed` to use an explicit path when
set and otherwise the pinned managed release.

`magit-lsp.profile` selects the server keymap profile (`standard` or `vim`).
The client requests static key delivery: the server sends rendered text and
view metadata; every contributed keybinding forwards a canonical server command
or key.

## Package the extension

From the repository root:

```sh
make dist                 # server build plus the VSIX
make vscode-package       # the VSIX alone
```

`make dist` is the single aggregate entry point: it runs `make build` and then
packages the extension. `make build` remains cargo-only and offline; only the
packaging step needs pnpm.

Packaging writes `build/vscode/magit-lsp-<version>.vsix` and checks the
archive's entries before it succeeds. From `clients/vscode`, the raw `vsce`
command is equivalent:

```sh
npx --yes @vscode/vsce package
```

The extension ships unbundled, so the VSIX contains many `.js` files:

- `extension.js` and every `lib/*.js` file are included verbatim; there is no
  bundler step.
- `vsce` packs production `node_modules`: the two direct runtime dependencies
  (`jsonc-parser`, `vscode-languageclient`) plus their transitive protocol and
  JSON-RPC packages (`vscode-jsonrpc`, `vscode-languageserver-protocol`,
  `vscode-languageserver-types`, `semver`), each shipping its own compiled
  `lib/**/*.js`. That, not application code, is the bulk of the file count.
- `.vscodeignore` excludes dev-only files (`test/`, `scripts/`, `types/*.d.ts`,
  `DEVELOPMENT.md`, `NOTES.md`, `jsconfig.json`, `knip.json`, lockfiles) along
  with repository files such as `.gitignore`.

`vsce` discovers dependencies through `npm list`, which cannot read pnpm's
isolated symlinks, so the Make target installs with pnpm's hoisted linker
first. It installs `pnpm-lock.yaml` with `--frozen-lockfile`; the lockfile and
the pinned toolchain (the flake's `pnpm_10`, and the release pipeline's pnpm
`10.13.1` recorded in `scripts/download_vsix_candidate.py`) are what make the
VSIX reproducible.

Install a built VSIX with `code --install-extension <path-to-vsix>`, or use
`make vscode-vsix-install` to install it into an isolated profile and launch the
real extension.

## Tests

The default suite needs no editor and runs the real server over stdio:

```sh
make vscode-test
```

That target builds the server, runs the Node unit tests and the node
integration test, then checks the generated keybinding manifest for drift.
The same commands individually, from the repository root:

```sh
npm --prefix clients/vscode ci                  # once, installs locked deps
npm --prefix clients/vscode run test:unit       # pure helper tests
npm --prefix clients/vscode run test:integration
node clients/vscode/scripts/gen-keybindings.mjs --check
```

The integration test activates `extension.js` against a fake `vscode` module
and the real `target/debug/magit-lsp` binary. It opens the status view, checks
the displayed text is the server's render, presses `g` and waits for the
server's refreshed render, selects a row in the commit menu QuickPick, and
answers the resulting confirm prompt. It never parses rendered text to recover
structure.

An optional real-editor suite under `test/e2e/` launches a unique Extension
Development Host (never your own window) and drives the actual UI:

```sh
npm --prefix clients/vscode run test:e2e
```

It is skipped with a message when no `code`/`codium` binary or display is
available. Set `MAGIT_VSCODE_BIN` to choose the editor binary.

## Keybinding manifest workflow

`clients/vscode/package.json`'s `contributes.keybindings` is generated from the
server's manifest; do not hand-edit it. After adding or changing a server
command or default key:

```sh
cargo run -- keymap --format vscode --profile standard   # inspect the manifest
node clients/vscode/scripts/gen-keybindings.mjs          # rewrite package.json
node clients/vscode/scripts/gen-keybindings.mjs --check  # verify no drift
```

`--check` exits non-zero when `package.json` is stale; `make vscode-test` and
CI run it. Set `MAGIT_LSP_BIN` to use an existing binary instead of `cargo run`.

## Layout

- `extension.js` — activation entry point.
- `lib/session.js` — language client and extension wiring.
- `lib/views.js` — view lifecycle, virtual documents and cursor placement.
- `lib/menus.js` — menu QuickPicks and ordered key forwarding.
- `lib/requests.js` — `view/open`, `view/key`, `view/invoke`, renders, prompts.
- `lib/effects.js` — server effects (messages, clipboard, view stack, edits).
- `lib/edits.js` — Git-owned edit documents.
- `lib/commands.js` — contributed commands, status opening and fold mirroring.
- `lib/store.js` — state shared by the modules above.
- `lib/context.js`, `lib/render.js`, `lib/menu.js`, `lib/prompt.js`,
  `lib/foldkeys.js`, `lib/edit.js`, `lib/semantic.js` — pure helpers.
- `test/` — Node unit tests, fake editor modules and the node integration test.
- `test/e2e/` — optional real-editor suite.
