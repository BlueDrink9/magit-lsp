# Command line

With no subcommand `magit-lsp` runs the LSP server on stdio, so editors can
spawn it directly. `--config <path>` selects a config file for that server, and
`--version` / `--help` print and exit.

Two helper modes are internal to the editor bridge and never speak LSP:

- `--editor-helper <path>` is Git's `GIT_EDITOR`: it sends the file to the
  running server and blocks until the client confirms or cancels.
- `--askpass <prompt>` is Git's `core.askPass` credential helper: it forwards
  the prompt (SSH passphrases, HTTPS tokens) to the running server and prints
  the answer on stdout. The secret is never written to any log.

## `keymap`

Prints the static keymap manifest — every profile × scope × binding — and never
speaks LSP, so its output goes to stdout:

```sh
magit-lsp keymap --format json|vscode|neovim|markdown [--profile standard|vim] [--config <path>] [--check]
```

- `json` is the full manifest (`{profiles: [{profile, scopes: [{scope, bindings}]}]}`).
- `vscode` is an array of `contributes.keybindings` entries targeting
  `magit.key`, with `args.key` as the canonical key and a `when` clause such as
  `magit.active && magit.scope == 'status' && !magit.textMode`. It includes a
  second entry for `common.toggle-text-mode` guarded by `magit.textMode`, so
  text mode can be left. Capture mode is dynamic (`type` registration) and has
  no static entries. Generate VS Code keybindings with `--profile`; without it
  both profiles are emitted.
- `neovim` is a list of `{lhs, command, modes, scope}` in Neovim notation.
- `markdown` is one table per profile and scope.

Without `--profile` every shipped profile is emitted. `--check` validates the
merged keymap (conflicts, unknown commands, unparsable keys and profile
coverage) and prints `OK`, or exits non-zero with `file:line` messages. Combine
it with `--format`: the check runs first and output follows only when valid.

Generated VS Code keys are checked against a deny-list of workbench shortcuts
(`ctrl+p`, `ctrl+w`, `ctrl+tab`, `F1`, …). The deliberate overrides live in
`src/manifest.rs` with reasons: `ctrl+t` (`common.toggle-text-mode`), `ctrl+c`
(`common.cancel` passes through to copy when nothing is cancelable), and
`ctrl+s`/`ctrl+r`, which are scoped to menu views.

## `parity`

Prints the Magit command parity table: every switch, option and action of every
dispatch menu, with its Magit key, our command id, status and roadmap item.

```sh
magit-lsp parity [--format markdown|json]
cargo xtask parity            # the same command through the cargo alias
```

The generated result is [parity.md](parity.md).
