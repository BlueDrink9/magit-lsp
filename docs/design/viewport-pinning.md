# Viewport pinning, Plain viewport size and menu visibility (UI-VIEWPORT-PINNING)

Research note for UI-STATUS-KEY-HINTS (`81fc759`): can the status
key-hint line (node `status:hint`, `src/status_view.rs:1002-1003`) reuse an
existing capability, or does pinning it need a project extension?
Research only; no protocol, server or client code changes.
Evidence baseline `40e458e`.

## 1. There is no standard pinned-line or breadcrumb request

LSP 3.17 defines no `breadcrumb`, `sticky`, `pinned` or `viewport`
feature. The Rust `lsp-types` crate, which mirrors the 3.17 MetaModel,
contains no module or request by any of those names (verified by
source grep at the current base). Pinning therefore cannot be a
standard request today.

What the server does advertise is `documentSymbolProvider` and
`foldingRangeProvider` (`src/server.rs:2088-2095`), served from the
server-owned tree (`src/tree.rs:404-435`; `src/server/requests.rs:412`
and `:491`). Tree symbols are sections (`NAMESPACE`), files (`FILE`)
and hunks (`METHOD`) (`src/tree.rs:404-408`); the key-hint line is a
plain node, not a symbol. VS Code breadcrumbs and sticky scroll are
editor features fed by `textDocument/documentSymbol`: they can pin
symbol ranges, never an arbitrary line-0 hint the symbol list does
not contain. `documentSymbolProvider` must therefore not be prescribed
as pinning, and sticky scroll (which follows symbol ranges) cannot pin
the hint line either.

## 2. What the adapters can do without parsing server text

Both adapters honor the thin-client contract: the server owns text,
clients render it verbatim.

- Neovim. The adapter has no `winbar` or other pinned-line mechanism
  (no `winbar` reference anywhere under `clients/neovim/lua/magit-lsp/`).
  Views are placed whole in the current window, a vertical split, or a
  centered float (`clients/neovim/lua/magit-lsp/view.lua:47-49,516-554`);
  menus use the float (default) or split style
  (`clients/neovim/lua/magit-lsp/menu.lua:11-16`). Feeding rendered
  line-0 text into `winbar` would be parsing display text back into
  structure and is out of bounds.
- VS Code. The extension registers only a virtual-document content
  provider, commands and semantic tokens
  (`clients/vscode/lib/session.js:163,289`); no breadcrumb, sticky,
  inlay, lens or hover provider is registered. Menus are native
  QuickPicks by default, with an opt-in `menuInDocument` setting that
  renders them in the document instead
  (`clients/vscode/lib/views.js:48-49,119`;
  `clients/vscode/lib/commands.js:108-115`). Neither path pins a
  server-rendered line.

So neither adapter pins today, and neither can without a new
server-driven affordance or an editor-specific mechanism fed by
structure (symbols), not by rendered text.

## 3. Plain: no enforced viewport; menus replace the document

- No declared or enforced viewport size. Plain declares no viewport or
  resize capability (`docs/CLIENT_SPEC.md:43-51,69-84,108,178-189`):
  `view/resize` (`{viewId,cols,rows}`) is a rich-only optional piece
  (`docs/CLIENT_SPEC.md:108,182-189`). The server opens its private
  logical Plain view with the internal default of 80x24
  (`src/server/plain.rs:111-116`; `src/view.rs:129-137`), which affects
  wrapping only and is not client-enforced
  (`docs/CLIENT_SPEC.md:382-383`).
- In-document menus replace the active logical view. Each render is
  routed to the same stable Plain document by view id and applied as
  one `workspace/applyEdit`
  (`src/server/plain.rs:1429-1512`, via `send_plain_edit` at `:1512`).
  There is no bottom- or caret-relative placement: menu scopes have no
  visibility mechanism of their own. The only reveal attached to an
  edit is for log selection, where a server-owned heading-to-cursor
  range rides a `window/showDocument` selection — and only when the
  client declares `showDocument`
  (`src/server/plain.rs:1485-1500,1605-1615`).

## 4. Recommendation: a project extension

The hint line (`81fc759`) cannot pin itself with any existing
capability: `ViewRender` carries `view_id/version/base_version/
text/edits/cursor/mode/pending/menu` and no pinned/header field
(`src/protocol.rs:202-221`); `documentSymbol`/sticky-scroll cannot
address a non-symbol line (§1); `winbar` is unused and text-derived
(§2). Pinning needs a project extension, e.g. a dedicated render
affordance marking the hint line as pinned/sticky.

Coordinate the no-cursor Plain fallback: rich clients report cursor
location project-specifically (`view/key` payload,
`src/protocol.rs:174-180`), but Plain has no cursor reporting, so the
extension must define what a pinned hint means there (scope-neutral
rendering or omission) rather than guessing scope.
