# Forking for another VCS

Git is the first backend, not the last. This page describes what a second
backend (for example jj) must reuse, what it has to add, and the constraints
that keep the option open. It is guidance for a future, optional fork; no other
VCS is implemented or promised today. The design rationale is in
[architecture §3.19](ARCHITECTURE.md#319-backend-boundary-and-jj). A docs-only
feasibility spike with the jj CLI-to-seam mapping and a go/no-go verdict is in
[the jj fork spike](evidence/jj-fork-spike.md).

## Where the VCS boundary lives

Git-specific work is confined to three layers. Everything above them is
presentation and transport and must stay VCS-neutral.

- [`src/git.rs`](../src/git.rs) is the Git provider. It runs the `git` CLI,
  validates and parses its output, and exposes typed models for status, refs,
  log, commits and repository operations. This is the only place that knows Git
  command lines and output formats.
- [`crates/patch`](../crates/patch) (`magit-lsp-patch`) is the patch and hunk
  layer. It does line and hunk arithmetic and identifies hunks by path and
  content, with no process invocation and no Git-specific CLI detail. Any
  backend that edits files in hunks can reuse it.
- The providers above them resolve a command or an open view into concrete data
  and tree nodes: [`src/commands.rs`](../src/commands.rs) turns an action into a
  context and effects, `Session::open_provider_view` in
  [`src/session.rs`](../src/session.rs) opens a provider-owned view through the
  normal render and dispatch lifecycle, and the view builders such as
  [`src/status_view.rs`](../src/status_view.rs) and
  [`src/log_view.rs`](../src/log_view.rs) build a `Tree` from resolved data.

Presentation and transport sit above the providers and must not call Git or
parse Git output: [`src/tree.rs`](../src/tree.rs) (node hierarchy and display
metadata), [`src/view.rs`](../src/view.rs) (the common view contract),
[`src/session.rs`](../src/session.rs) (rendering, versions and client acks),
[`src/protocol.rs`](../src/protocol.rs) (wire payloads) and
[`src/server.rs`](../src/server.rs) (LSP transport).

## What a second backend reuses

A new backend keeps the whole client-facing contract and the shared mechanics:

- Views: the document text, structure, folding, navigation and stable node
  identity, described in [the view catalog](VIEWS.md).
- Key bindings: key sequences, menu scopes, argument handling and dispatch in
  [`src/keyhandler.rs`](../src/keyhandler.rs), [`src/keymap.rs`](../src/keymap.rs)
  and [`src/menu.rs`](../src/menu.rs); see [the default keymaps](KEYMAPS.md).
- Protocol: the payloads, request and notification methods, and capability
  negotiation in [`src/protocol.rs`](../src/protocol.rs); see
  [the protocol reference](PROTOCOL.md). Clients already speak it, so a new
  backend needs no client change.
- Sessions, rendering, incremental edits and version acknowledgements in
  [`src/session.rs`](../src/session.rs) and [`src/server.rs`](../src/server.rs).

## What a second backend adds

A new backend is mostly provider code plus the views and commands for concepts
Git does not share:

- Its own provider module, the counterpart of [`src/git.rs`](../src/git.rs),
  keeping that VCS's CLI and domain details local to it.
- New views and data types for VCS-specific concepts, built on the common
  [`View` contract](../src/view.rs) and the `Tree` presentation so they render
  and navigate like every other view.
- Commands and actions that resolve through the new provider and reuse the
  existing effect kinds in [`src/commands.rs`](../src/commands.rs) (open a view,
  prompt, render, message).
- Existing views are reused where the semantics match; a new view is added only
  where the concept genuinely differs. Do not add a view or command merely to
  mirror a Git-specific detail.

## Constraints

- **No protocol break.** Do not add VCS-specific fields or methods to the wire.
  The existing rich protocol and plain-mode standard-LSP behavior
  ([`docs/CLIENT_SPEC.md`](CLIENT_SPEC.md)) stay valid; a backend change lands
  without a protocol version bump or a client-side branch.
- **No hard fork.** Keep one codebase with shared views, key bindings and
  protocol. A second backend is an addition behind the boundary, not a copy of
  the codebase.
- **Keep Git work behind the boundary.** No Git CLI calls, Git output parsing
  or Git-only domain types in presentation, structure or transport. Validate
  Git output once at the provider boundary, then trust the invariant above it.
- **Stable identity.** Resolve hunks and selections by path and content, never
  by rendered index or rendered text; a backend must preserve that identity so
  staging and file operations keep working.
