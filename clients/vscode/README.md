# magit-lsp for VS Code

A thin VS Code client for `magit-lsp`. The server owns repository state, view
structure, rendering and actions; this extension only displays the server's
text verbatim, forwards canonical keys and commands, and answers prompts.

Magit-style status, log, diff, branch, rebase and commit views rendered by the
same server binary the Neovim client uses. Version 0.2.0 is available from the
[VS Code Marketplace](https://marketplace.visualstudio.com/items?itemName=BlueDrink9.magit-lsp)
and [Open VSX](https://open-vsx.org/extension/BlueDrink9/magit-lsp); install a
locally packaged VSIX (below) only when testing an unreleased build. See
[client installation](../../docs/CLIENT_INSTALL.md) for server and source
options.

## Requirements

- VS Code 1.85 or newer (or a compatible build such as VSCodium).
- Git on the editor's `PATH` (2.30.8 is the tested recommendation).
- A `magit-lsp` server: the extension uses an explicit path, a matching binary
  on `PATH`, or downloads the pinned managed release. You do not need Rust for
  the managed release.

## Install

From a checkout, package the extension and install the result:

```sh
make vscode-package
code --install-extension build/vscode/magit-lsp-<version>.vsix
```

`make vscode-package` writes `build/vscode/magit-lsp-<version>.vsix` containing
the same bytes a publication would ship, and checks the archive before it is
installed. Install into an isolated profile only when testing the artifact.

The client finds the server without configuration when a matching `magit-lsp` is
on `PATH`. Otherwise set `magit-lsp.server.path` to an absolute executable path:

```json
{
  "magit-lsp.server.path": "/home/you/.local/bin/magit-lsp",
  "magit-lsp.profile": "standard"
}
```

`magit-lsp.server.source` defaults to `auto`: an explicit path first, then a
version-matching binary on `PATH`, then the pinned managed release downloaded
into extension storage. Set it to `system` to use only a path or `PATH` binary
and never download, or to `managed` to use an explicit path when set and
otherwise the pinned managed release. Managed downloads are SHA-256 verified,
cached atomically and reused offline.

## Use

Open the Command Palette and run **Magit: Open Status** (`magit.open`). The
status view shows sections for staged, unstaged and untracked changes, plus
recent commits; press the help key to open the menu, or pick the action you
want from the palettes Magit opens.

`magit-lsp.profile` selects the server keymap profile (`standard` or `vim`).
Every binding the extension contributes is generated from the server's keymap
manifest, so the full key list lives with the keymaps in
[docs/KEYMAPS.md](../../docs/KEYMAPS.md) rather than being duplicated here.

## Bind your own commands

Any server command can be bound in your `keybindings.json` with `magit.invoke`
and its `args.command` ID. The client forwards the ID to the server, which
resolves it in the current view, so a custom binding behaves like a built-in
one:

```json
{
  "key": "g r",
  "command": "magit.invoke",
  "args": { "command": "common.refresh" },
  "when": "magit.active && editorTextFocus && !magit.textMode"
}
```

The `when` clause keeps the binding inside Magit views. Command IDs are the
keys the server already uses for its default keybindings; the generated
`contributes.keybindings` entries in `package.json` show the ID behind each
built-in key.

## Mirror your fold shortcuts

**Magit: Mirror my fold shortcuts** reads your VS Code `keybindings.json`,
finds the editor fold keys you already use, and shows paste-ready
`magit.invoke` entries in a JSONC preview. Choose **Copy to clipboard** to copy
them.

The extension reads your VS Code `keybindings.json` automatically from the
active profile's `User/` directory, so portable and custom `--user-data-dir`
setups work without configuration. Set `magit-lsp.keybindingsPath` only to read
a different file. These editor commands map to server commands:

| Editor command | Magit command |
| --- | --- |
| `editor.fold` | `common.hide-section` |
| `editor.unfold` | `common.show-section` |
| `editor.toggleFold` | `common.toggle-section` |
| `editor.foldAll` | `common.hide-all` |
| `editor.unfoldAll` | `common.show-all` |
| `editor.foldLevel1`–`editor.foldLevel7` | `common.less-detail` |

Each generated entry is scoped with a `magit.active` `when` clause, so it never
changes folding in other editors.

## Settings

| Setting | Default | Purpose |
| --- | --- | --- |
| `magit-lsp.server.source` | `auto` | How the server executable is chosen: `auto`, `system` or `managed`. |
| `magit-lsp.server.path` | `""` | Absolute path to a `magit-lsp` executable; a nonempty value skips `PATH` discovery and download, and an invalid path is reported rather than falling back. |
| `magit-lsp.profile` | `standard` | Server keymap profile: `standard` or `vim`. |
| `magit-lsp.keybindingsPath` | `""` | Override for the `keybindings.json` used by fold-shortcut mirroring; empty uses the active profile's default file. |
| `magit-lsp.menuInDocument` | `false` | Render menu views as server text instead of a QuickPick. |

## Troubleshooting

- **Server not found.** GUI editors often do not inherit your shell's `PATH`,
  so set an absolute `magit-lsp.server.path`.
- **Protocol version mismatch.** The client and server must speak the same
  protocol version; see
  [client installation](../../docs/CLIENT_INSTALL.md#troubleshooting-protocol-version-mismatch).
- **Logs and general failures.** See
  [troubleshooting](../../README.md#troubleshooting) in the project README.

Building, testing and packaging the extension are covered in
[DEVELOPMENT.md](DEVELOPMENT.md).
