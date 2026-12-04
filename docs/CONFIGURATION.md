# Configuration

## Server

The server reads TOML. Layers, lowest to highest precedence:

1. built-in defaults
2. the shipped profile (`profile = "vim"` — the default — or `"standard"`)
3. the user config, plus its `include`d files
4. the client's `initializationOptions`
5. a per-repository `.magit-lsp.toml` (only keys and display settings, and
   only when the user config sets `trust_repo_config = true`)

The config path is, in order: `--config <path>`, the `MAGIT_LSP_CONFIG`
environment variable, then `<config>/magit-lsp/config.toml` where `<config>` is
`$XDG_CONFIG_HOME` or `~/.config` on Linux and other Unix, `~/Library/Application
Support` on macOS (`dirs`), and `%APPDATA%` on Windows. Both bundled clients'
root commands open this resolved path.

```toml
profile = "vim"                 # "standard" | "vim"
trust_repo_config = false       # allow a repo's .magit-lsp.toml

include = ["keys-work.toml"]    # loaded first; this file overrides them
include_optional = ["local.toml"]  # a missing file is not an error

[keys.common]
confirm = ["Enter"]              # replaces the profile's keys for common.confirm
cancel  = ["Escape", "ctrl+c"]

[keys.status]
stage   = ["s"]
unstage = ["u"]
unbind  = ["x"]                  # remove the profile's binding for x

[keys."commit-message"]
history-prev = { keys = ["[ m"], modes = ["normal"] }

[diff]
context = 3
```

Keys use the [key notation](ARCHITECTURE.md#38-key-notation): `ctrl+e`,
`alt+ArrowDown`, `Enter`, `shift+Tab`, `Space`, `Plus`, and chords such as
`g r`. Includes may be relative to the including file, absolute, `~`-prefixed,
or use `$VAR` / `${VAR}`. Tables merge key by key; arrays replace. Cycles and
missing required includes are reported with the offending file and line.

Configuration is hot reloaded when a loaded file changes or the client sends
`workspace/didChangeConfiguration`. A broken edit keeps the previous config and
shows one message naming the file and line.

The config menu (`e` from status) can also write allowlisted server options to
this resolved user config file: `profile`, `diff.context`,
`sections.default_visibility`, `status.key_hints`, `plain.max_section_lines`,
`actions.title_style`, and `pick.max_items`. It validates each value with the
same parser the loader uses, never writes `.git/config` or a repository
`.magit-lsp.toml`, and reloads so the menu shows the new effective value. See
[KEYMAPS.md §5.4.7](KEYMAPS.md#547-config-menu-supported-subset).

Rich clients (those that negotiate the rich presentation) own keymaps at the
editor level, so in those sessions the `profile` and `status.key_hints` rows
are disabled and show the effective value without being settable: invoking
them reports that the editor manages the setting and writes nothing. Set the
keymap `profile` in the editor's own setup instead, for example through
`initializationOptions`. Plain sessions keep writing all the options above.

Default bindings for both profiles are in [KEYMAPS.md](KEYMAPS.md).

## Logging

The server logs with `tracing` and never writes to stdout, which is the LSP
pipe. Logs go to stderr by default; two environment variables control them:

| Variable | Meaning |
| -------- | ------- |
| `MAGIT_LSP_LOG` | Level filter in `EnvFilter` syntax, e.g. `info`, `magit_lsp=debug`, `trace`. Defaults to `warn`. |
| `MAGIT_LSP_LOG_FILE` | Path of a file to append logs to instead of stderr. |

Every `git` invocation is logged at `debug` (arguments, working directory, exit
code, duration); failures are logged at `warn`. Patch contents passed to
`git apply` are only logged at `trace`.

## Neovim client

`setup()` takes these options:

| Option | Default | Meaning |
| ------ | ------- | ------- |
| `root_dir` | `vim.fn.getcwd()` | Repository to show |
| `cmd` | discovered: `$MAGIT_LSP_BIN`, `target/release`, `target/debug`, `$PATH` | Server command |
| `profile` | `"vim"` | Shipped keymap profile, forwarded as `initializationOptions.profile` |
| `status` | `{ placement = "replace" }` | Status window: replace the current window (`"replace"`), or open a `"vsplit"`, `"split"` or new `"tab"` |
| `fold_keys` | `{}` | Extra fold mirrors, e.g. `{ ['<Tab>'] = 'common.toggle-section' }` |
| `menu` | `{ style = "float" }` | Menu placement: a bottom float (default) or `style = "split"` for `botright {height}split` |

Nothing is hard-coded in the client: every binding comes from the server's
keymap and is applied as buffer-local maps. Server-side configuration (above)
is how you change keys.

**Status buffer.** The status view is a `nofile` buffer named
`magit://status/<repo>`, shown in the current window by default. It is
read-only: native editing keys are refused and `:w` is a no-op. `g r`
refreshes it after changes made outside the editor.

**Text mode.** `ctrl+t` (both shipped profiles) turns the view into plain
editable text: the buffer becomes modifiable and every binding but the toggle
is removed. While it is on, the server queues refreshes. Pressing the key again
replaces the buffer with the server's current text, so stale edits cannot be
undone back into view.

**Folding.** Visibility is owned by the server. The client mirrors the native
fold keys (`za`, `zA`, `zo`, `zO`, `zc`, `zC`, `zR`, `zM`, `zr`, `zm`) to the
matching `common.*` commands and `zj`/`zk` to section navigation. A user
mapping whose right-hand side is a fold command (e.g. `nnoremap <Tab> za`) is
re-mapped too. `fold_keys` covers Lua-function mappings, which cannot be
inspected.

**Visiting a file.** With the default `replace` placement the file opens in
the status window and the status buffer stays listed (`:b`, `:ls` return to
it). With a split or tab placement the file opens in the other window so the
status view stays visible.

**Menus.** Menus are separate `magit://menu.*` buffers. The default is a
bottom floating window: full width, with the height of its rendered lines, up
to the editor height above the status line. `setup({ menu = { style = "split" } })`
uses a bottom split instead. Closing the menu window by hand closes the menu and
returns focus to the previous view.
