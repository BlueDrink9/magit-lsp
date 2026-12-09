# magit-lsp

[![Licensing: GPL-3.0-only / Apache-2.0](https://img.shields.io/badge/licensing-GPL--3.0--only%20%2F%20Apache--2.0-blue)](LICENSING.md)
[![VS Code Marketplace](https://img.shields.io/visual-studio-marketplace/v/BlueDrink9.magit-lsp)](https://marketplace.visualstudio.com/items?itemName=BlueDrink9.magit-lsp)
[![Open VSX](https://img.shields.io/open-vsx/v/BlueDrink9/magit-lsp)](https://open-vsx.org/extension/BlueDrink9/magit-lsp)

Magit, the powerful and much-loved Git interface, as a language server any editor can use.

**Neovim · VS Code · Helix\*** and anything else with an LSP client

<sub>\* Neovim and VS Code have full native clients. Other editors use the
standard-LSP "plain" levels; see [support levels](docs/CLIENT_SPEC.md#client-implementation-levels).</sub>

<p align="center">
  <img src="docs/img/screenshot-nvim.png" width="49%"
       alt="Neovim showing a Git status view with one file staged by line, and the commit menu open">
  <img src="docs/img/screenshot-vscode.png" width="49%"
       alt="VS Code showing the commit log with a graph and ref decorations, and a commit picker">
  <br>
  <sub>Neovim (left) and VS Code (right). Same server binary; different clients and views.</sub>
</p>

Stage hunks or single lines (select them, or use visual mode), commit, branch,
tag, reset and browse history. It's fully keyboard-driven, with discoverable
menus, and it integrates natively into any LSP-capable editor, even with minimal
plugin support.

> **Status: pre-release.** Core Git workflows are implemented: status, staging
> down to single lines, discard, commit, branches and history. The rest of
> Magit is planned, and every unbuilt menu item is listed greyed out.
> [See what works today and what's planned](docs/parity.md), and
> [how the built features behave](docs/FEATURES.md). Verified on Linux only, currently built for Linux and OSX.

## Workflows it makes easy

- **Stage exactly what you mean.** Whole files, hunks or selected lines, and
  the same in reverse.
- **Find the commit first.** Filter the log by author, date, message, changed
  string or path, and copy commit IDs.
- **Fixups without ceremony.** Fold staged changes into a commit and let the
  rebase happen in one step.
- **Branch surgery.** Spin commits off onto a new branch, or reset a branch to a
  commit you picked from the log, with a confirmation when it would discard
  work.

## Try it

You need Git (2.30.8 is the tested recommended minimum), and Neovim 0.11+ or VS Code 1.85+.

Download the server binary for your platform from the
[latest release](https://github.com/BlueDrink9/magit-lsp/releases/latest), then set up a client:

### Neovim:

To try it without touching your own config, you can run it with a minimal config using `make neovim`

That builds a debug server and starts a throwaway Neovim that loads only this
checkout. To try it from your own config, run Neovim inside a Git repository
and:

```vim
:set runtimepath+=/path/to/magit-lsp/clients/neovim
:lua require('magit-lsp').setup()
```

With lazy.nvim the plugin directory (the checkout root) is on the
`'runtimepath'`, not the client: the spec appends `clients/neovim` itself.
`cmd = { 'Magit' }` loads the plugin on `:Magit`, and `<leader>gg` maps to that
command:

```lua
-- lazy.nvim: the checkout root is not a Neovim runtime.
{
  'BlueDrink9/magit-lsp',
  lazy = true,
  cmd = { 'Magit' },
  config = function(plugin)
    vim.opt.rtp:append(plugin.dir .. '/clients/neovim')
    vim.cmd.source(plugin.dir .. '/clients/neovim/plugin/magit-lsp.lua')
  end,
  keys = {
    { '<leader>gg', '<cmd>Magit<CR>', desc = 'Git status' },
  },
}
```

The `config` hook sources the client's plugin entry so `:Magit` exists;
[client installation](docs/CLIENT_INSTALL.md) has the full spec, whose
`<leader>gs` callback starts status through `setup()`.

To install it properly with native-package and lazy.nvim, see
[client installation](docs/CLIENT_INSTALL.md). Once loaded, `:h magit` covers
the rest.

### VS Code

Try it from source with:

```sh
make vscode-deps
code --new-window --extensionDevelopmentPath="$PWD/clients/vscode" /path/to/repo
```

Source VS Code setup needs Node.js 22+ and pnpm. After `make release`, set `magit-lsp.server.path` to the absolute path of
`target/release/magit-lsp`, then run **Magit: Open Status** from the Command
Palette. A local VSIX is
`make vscode-package`; details are in
[client installation](docs/CLIENT_INSTALL.md).

The server binary is also a small CLI: `magit-lsp keymap` and `magit-lsp parity`
print the keymap manifest and the Magit parity table without an editor, and
`--check` validates a keymap. See [command line](docs/CLI.md).

### First five minutes

Start with the help key (`g ?` in `vim`, `?` in `standard`) to open the help
menu. Every server binding can be rebound in `config.toml`.
An example of keys in the `vim` profile:

| Key | Does |
| --- | --- |
| `Tab` | Expand or collapse the file or section at point |
| `s` / `u` | Stage / unstage the file or hunk at point; in visual mode, the selected lines |
| `Enter` | Open the file at the line under the cursor |
| `c c` | Commit |
| `l l` | Log of the current branch |
| `b` | Branch menu |
| `g ?` | Help menu: every menu, with its key |
| `g r` | Refresh |
| `q` | Close |

Menus show their switches and options and the Git command they build. `-a`
toggles a switch, `=A` sets an option, and `Escape` closes the menu.

## Configuration

The server reads TOML from `~/.config/magit-lsp/config.toml`, or from the path
in `$MAGIT_LSP_CONFIG`. Changes are picked up while it runs.

```toml
profile = "vim"               # "standard" or "vim"

[keys.status]
discard = ["D"]          # move discard binding
unbind  = ["x"]          # remove the profile's binding for x
```

Layers, includes, per-repository config and the Neovim client's `setup()`
options are in [docs/CONFIGURATION.md](docs/CONFIGURATION.md).

Colours come from semantic token roles. The shipped roles and how to recolour
them in Neovim or VS Code are in [docs/THEMING.md](docs/THEMING.md).

## Troubleshooting

- **Logs.** `MAGIT_LSP_LOG=debug MAGIT_LSP_LOG_FILE=/tmp/magit-lsp.log` logs
  every Git invocation. The server never writes to stdout, which is the LSP
  pipe.
- **Neovim.** `:h magit` covers server discovery and protocol-version
  mismatches.
- **VS Code.** GUI editors often don't inherit your shell's `PATH`, so set an
  absolute `magit-lsp.server.path`.
- **Git failures** appear in the editor as a readable message; the raw output
  is kept as detail.
- **Version mismatch.** Keep the client and server from the same checkout or
  release.
- **Still stuck?** [Open an issue](https://github.com/BlueDrink9/magit-lsp/issues).

## Other editors

A new client is small and easy to write, because the server is responsible for almost every piece of complexity, including state, structure, rendering and keys. A client only displays the
text it is sent, forwards input keys, and acknowledges document versions (for staying in sync). In fact, *any* editor with an LSP client can drive the server in "plain mode", through standard code actions, with no custom protocol.
However, adding more client side configuration or plugins allows for richer integration and better key support; the [external client specification](docs/CLIENT_SPEC.md) describes the levels.

A plugin-free Neovim configuration is in the docs. The Helix configuration there
is a reference, not a fully tested client. Typing keys directly in plain mode (no client-side plugin) is
optional and off by default: it is experimental because it is a bit hacky (it
reads text entered into the buffer as key commands). It recovers only implemented,
non-destructive, bound keys — never in prompts, log selection or the commit
message — and accepts only narrow single-key edit shapes
([plain keys](docs/PLAIN_KEYS.md), [client specification](docs/CLIENT_SPEC.md#plain-keys)).

Steel helix, Zed and JetBrains clients are welcome contributions.

### Why not Neogit or Edamagit?

If you only ever use Git from Neovim, use [Neogit](https://github.com/NeogitOrg/neogit).
It covers far more of Magit today. Use that.

Against [Edamagit](https://github.com/kahole/edamagit), the VS Code port, the
differences I care about are:

- **No wait between keys in a chord.** Sequences like `c c` don't pause between
  keys: the server holds the pending chord and acts on the next key.
- **Arguments in the open.** A menu's switches and options, and the Git command
  they build, are part of the menu and update as you toggle them.
- **Scriptable.** User configuration rebinds the server's commands per view
  scope, and `view/invoke` runs them without a keypress.
- **Server-owned commit selection.** Actions and options that need a commit
  open a log to pick one; the choice fills the action or option.

Magit-lsp is currently less complete than either editor client: [the parity reference](docs/parity.md)
lists what is still planned. The design bet is that a feature written in the
server is available to every client, so it only has to be built once.

### Why build it if you only use it for editors with better existing clients?

The real reason magit-lsp exists is that Git is the first backend, not the last:
the server keeps VCS work behind a boundary so another backend can be added
without a plugin per editor ([architecture](docs/ARCHITECTURE.md#319-backend-boundary-and-jj)).
What a new backend reuses, adds and must not break is in
[forking for another VCS](docs/FORKING.md).
The real goal is to create magit for jj; and I don't want to do that for every possible editor.
jj support is not yet built; the boundary keeps future jj support possible without
a jj backend or a speculative wire protocol, and no other VCS implementation is
promised.
Once JJ support lands, SVN or mercurial support would be a welcome pull request.
Depending on the requirements, these might end up as semi-hard forks, but it would be nice to integrate multiple backends into the same codebase, even if there is some limited reuse in terms of defined views and key setups etc.

Inspired by the blog post [Majjit LSP (Alex Kladov)](https://matklad.github.io/2024/12/13/majjit-lsp.html).

## How this was made

Code is 100% written by AI agents, minimal human review. It's probably slop.
That being said, it is slop that works well enough that I use it every day, mostly in VS Code and sometimes in Neovim.
My role was overall design goals and end-product review.
Sonnet 5.5 was the primary driver of the architecture,
agents write the code from a task queue, then whatever gets written is adversarially reviewed by a better agent.

### Models
Planning was mostly Sonnet 5.5, orchestration was a mix of Sol 6 and GLM 5.3, and most of the code came from Luna 6, DeepSeek Flash 4.1, and muse spark 1.3.
Most reviews were Sol 6, Astra 6 or GLM 5.3, with Opus 5.5 consulted briefly on the tricky problems.
Occasional other models were used in various roles along the way.

Bug reports with steps to reproduce are welcome.

## Contributing and license

Contributions are welcome, especially editor integrations; see
[CONTRIBUTORS.md](CONTRIBUTORS.md). The server is GPL-3.0-only; the clients,
protocol definition and listed specifications are Apache-2.0. See
[LICENSING.md](LICENSING.md). Third-party dependencies keep their own licenses.

Inspired by Magit for Emacs. This is an independent implementation and is not
affiliated with the Magit project.
Inspiration, architecture, and patterns have been drawn from Magit and Neogit.

### Donations and contributions (financial or token)

If you find magit-lsp useful, a star or a share demonstrates your appreciation
and keeps me motivated, so please send them my way. If you want to contribute some spare token usage, pointing your
own agents at the task list and opening pull requests is especially welcome!

If you would rather donate, any funds will be directed towards tokens to keep
throwing at the project. You are also welcome to donate openrouter or equivalent credits
equivalent directly if you prefer. Donate via github, or crypto:

    bitcoincash:qp9c4ppt24c2ewzypv0pk0euapcyr92n85y7rhes7v
    monero: 8BjvmhVcCZ5ggHCHp8incULg9Cu8oRLwaUdGJbqTjmW7N16ukPSsoh7KbTJp1cizSK8sNXKoBVPbBePcrumF8w7WES6TL5o
