# Theming and colour

Magit-lsp colours its views with LSP **semantic tokens**. The server assigns
each piece of text a token type (a *role*); clients map that role onto their own
theme. The server never sends colours, and clients never read or recolour the
rendered text themselves, so views follow the active colour scheme in both
editors.

## Shipped token roles

The server advertises exactly these eleven token types, in this legend order.
This is the whole shipped role set: the server emits no other token type, and a
role absent from this table does not appear on the wire. The authoritative
table is [`src/semantic_roles.json`](../src/semantic_roles.json).

| Role | Where it appears | Neovim group | VS Code scope |
| --- | --- | --- | --- |
| `heading` | Section, menu and log titles | `Title` | `entity.name.section` |
| `muted` | Counts, metadata and disabled menu rows | `Comment` | `comment` |
| `added` | Added lines and content | `Added` | `markup.inserted.diff` |
| `removed` | Removed lines and content | `Removed` | `markup.deleted.diff` |
| `changed` | Modified lines and renames | `Changed` | `markup.changed` |
| `path` | File paths | `Directory` | `entity.name.filename` |
| `identifier` | Commit hashes | `Identifier` | `entity.name` |
| `ref` | Refs (branches, tags) | `Identifier` | `entity.name.tag` |
| `key` | Menu keys | `Keyword` | `keyword.other` |
| `warning` | Process-log warnings | `WarningMsg` | `message.warning` |
| `error` | Process-log errors | `ErrorMsg` | `message.error` |

The server advertises the names in
`semanticTokensProvider.legend.tokenTypes` and repeats the role-to-group
suggestion in the non-standard `legend.tokenTypeGroups`, so a client needs no
token table of its own. Tokens style the text they cover; they do not paint
whole lines.

Whole-line colour is a separate, opt-in client channel. The server answers
`magit/lineTints` with one `{line, kind}` entry per rendered line its tree marks
as an added (`+`) or removed (`-`) diff line, where `kind` is `"added"` or
`"removed"`; context, header and other lines never appear. The entries derive
from the tree's added/removed diff tokens, not from the rendered text. The
foreground token roles above and their wire encoding are unchanged, so a client
may paint the tinted lines with a background of its choice (the Neovim client's
opt-in `line_tints` option) while the token links keep colouring the text.

## Neovim

The client defines every token type as an `@lsp.type.<role>.magit-lsp`
highlight group and links it to the suggested group. Links use
`default = true`, so a user definition wins and a colour scheme still applies:

```lua
vim.api.nvim_set_hl(0, "@lsp.type.added.magit-lsp", { link = "DiffAdded", default = true })
vim.api.nvim_set_hl(0, "@lsp.type.path.magit-lsp", { link = "Comment", default = true })
```

Define overrides with `default = true` and a `link` to the group your scheme
already colours. Do not set `fg`/`bg` directly: a concrete colour ignores the
colour scheme and breaks when it changes. The client re-creates its links on
`:colorscheme`, and `default = true` leaves your definitions intact.

### Whole-line tints

`setup({ line_tints = true })` opts into the server's full-line diff tint; it is
off by default. When enabled, the client asks for `magit/lineTints` after each
acknowledged render, clears its previous tint extmarks and paints one whole-line
highlight per returned line. Context and header lines stay uncoloured, and a
render never leaves a stale tint behind. The foreground token links above are
untouched: the tint only adds a background.

The tint groups link the native diff faces with `default = true`:

| Kind | Neovim group | Links to |
| --- | --- | --- |
| `added` | `MagitLspTintAdded` | `DiffAdded` |
| `removed` | `MagitLspTintRemoved` | `DiffDelete` |

Define a group of the same name to override it; the client re-applies its
`default = true` links on `:colorscheme`, so your definition still wins.

```lua
vim.api.nvim_set_hl(0, "MagitLspTintAdded", { link = "MyAddedTint" })
```

### Modifiers

Token modifiers are applied above the role, so their groups only add
attributes. The client links each modifier group as follows.

| Modifier | Meaning | Neovim group |
| --- | --- | --- |
| `staged` | Content is staged | `Bold` |
| `selected` | Row is the active log selection | `Visual` |
| `planned` | Menu action is not implemented yet | `Comment` |
| `disabled` | Menu action cannot run in this state | `Comment` |
| `bold` | Emphasis | `Bold` |

Override a modifier group the same way:

```lua
vim.api.nvim_set_hl(0, "@lsp.mod.selected.magit-lsp", { link = "Search", default = true })
```

## VS Code

The extension contributes `semanticTokenTypes` and a `semanticTokenScopes`
entry for the `magit` language, mapping each role to the TextMate scope in the
table above. Any theme that colours those scopes colours the views, and a theme
that supports semantic tokens styles the role directly.

Override one role for just these views in `settings.json` by giving the token
type and the `magit` language:

```json
"editor.semanticTokenColorCustomizations": {
  "rules": {
    "added:magit": { "foreground": "#4ec9b0" },
    "removed:magit": { "foreground": "#ce9178" }
  }
}
```

A theme or workspace can instead recolour the TextMate scopes the extension
maps to, which affects every view that uses them:

```json
"editor.tokenColorCustomizations": {
  "textMateRules": [
    { "scope": "markup.inserted", "settings": { "foreground": "#4ec9b0" } }
  ]
}
```

## What the server owns

Which role a piece of text gets is decided by the server. Clients map roles to
their theme and must not derive colour from rendered text; that keeps every
view consistent, keeps colour out of the wire payload, and lets both clients
share one role table.
