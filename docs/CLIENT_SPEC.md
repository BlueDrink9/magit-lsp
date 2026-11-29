# External client implementation specification

This guide is for people writing an editor client for magit-lsp. It describes
the wire contract the server implements today: what a client sends, what it
receives, and what it must do with it.

This specification and `src/protocol.rs` are Apache-2.0-licensed; see [LICENSE](LICENSE) and the protocol exception in [LICENSING.md](../LICENSING.md).

## Start here

A client is a thin transport and editor adapter. The server owns Git state,
structure, rendered text, actions and navigation. The client displays the
server's text verbatim, forwards input, and reports which version it has
applied. It never recovers structure by parsing text.

There are two ways to integrate, and the server picks one when the client sends
`initialize`:

| | Plain | Rich |
|---|---|---|
| Wire protocol | Standard LSP only: documents, workspace edits, code actions | Standard LSP plus the custom `view/*` methods |
| Chosen when | `capabilities.experimental.magit` is absent | The client sends the strict rich declaration there |
| Client work | Apply the server's edits, echo them back, call code actions. An editor with a configurable LSP client may need no plugin | A plugin or extension: render and acknowledge, capture keys, handle prompts and effects |
| Levels | 0–3, cumulative | 4 |
| You get | Status, staging and menus in a document; no clipboard or secret-prompt support | Key capture, native menus, prompts and picks, text mode, real-file commit drafts. The bundled Neovim and VS Code clients |

Which to build:

- **Start with Plain** if your editor can configure an LSP client and apply
  workspace edits and code actions. It needs the least code, and the
  plugin-free Neovim configuration is a working example.
- **Build Rich** when you need native key capture, native menus, prompts or
  pickers, the clipboard, or secret prompts.
- **Stopping early is fine.** A client that stops at a lower level keeps
  working; the server omits or disables features above that level rather than
  advertising them.

Terms such as *view*, *acknowledgement* and *effect* are defined in the
[glossary](#glossary).

## Client implementation levels

Levels 0–3 are cumulative Plain capabilities. Level 4 is the rich protocol.

| Level | Name | The client must | The user gets |
|---|---|---|---|
| 0 | Connect and sync | Send `initialize` without `experimental.magit`, then `initialized` and standard document notifications. Optionally offer `general.positionEncodings` | A session and the standard providers; no status document yet |
| 1 | Read-only status | Level 0, plus declare `workspace.applyEdit`; `didOpen` a presentation file; apply each server edit and echo it as `didChange`; answer the apply request | A read-only status document |
| 2 | Actions | Level 1, plus declare `textDocument/codeAction`; request code actions and run them with `workspace/executeCommand` `magit.command` | Stage, unstage, discard, menus and log selection in the document |
| 3 | Extras | Level 2, plus edit prompt fields with `didChange`. Optionally declare `window.showDocument` and `window.workDoneProgress` | Prompts, commit-message editing (native, or manual without `showDocument`), progress |
| 4 | Rich protocol | Send the strict rich declaration and implement the `view/*` lifecycle | Everything in this guide. Used by the bundled clients |

How the level is decided:

- The server selects Plain exactly when `capabilities.experimental.magit` is
  absent. A present block is validated strictly as rich v1 and selects Level 4.
- A Plain client's level comes from the standard capabilities it actually
  declares, not from its name or version.
- A rich rejection is a hard failure. There is no fallback to Plain.

Detail, fallbacks and the tests that prove each level are in
[client implementation levels](client-implementation-levels.md). Generated
references: [which standard capability gates which level](schema/capability-levels.md),
[what you get for what you declare](schema/capability-presets.md) (five tested
declaration sets), and [known client behaviors](known-client-behaviors.md).

## Getting started

### Plain

1. Launch `magit-lsp` with no arguments; it speaks LSP on stdio
   ([command line](CLI.md)).
2. Send `initialize` without `capabilities.experimental.magit`. Declare at
   least `workspace.applyEdit` and `textDocument.codeAction`. Everything else is
   optional.
3. After `initialized`, send `didOpen` for a presentation file (default name
   `.magit`) in the repository. Apply the `workspace/applyEdit` the server
   sends, which carries the status document. Echo it with `didChange` and answer
   the apply request. This is Level 1.
4. Request code actions in the document and run them with
   `workspace/executeCommand` and the command `magit.command`. This is Level 2.
5. Optionally declare `window.showDocument` (commit drafts open natively) and
   `window.workDoneProgress` (progress notifications). This is Level 3.

Examples: the [plugin-free Neovim configuration](CLIENT_INSTALL.md#neovim-plugin-free-plain-lsp)
(`tests/ui/plain_init.lua` boots it with test instrumentation), the
[Helix reference configuration](client-helix-reference.md#generic-helix-reference-configuration),
and the recorded exchange [plain-open.jsonl](client-exchanges.md#plain-openjsonl).

### Rich

Each step links to its reference section. Do only the steps your client needs.

1. **Lifecycle.** Implement the standard lifecycle and only the standard
   providers the server actually advertises ([Methods](#methods-and-lifecycle)).
2. **Declare.** Send `capabilities.experimental.magit` with `v: 1` and your key,
   modifier, layout, effect and prompt preferences. Require the matching
   `protocolVersion` in the result and treat a rejection as fatal.
3. **Open and render.** Send `view/open` for status. Keep the descriptor and its
   opaque URI. Apply renders verbatim, acknowledge only after applying, and
   resync on any loss ([Descriptors](#descriptors-uris-and-view-lifetime)).
4. **Send input.** Choose dynamic or static key delivery and document its
   capture limits. Forward structured cursor, inclusive selection, editor mode
   and the displayed version ([Input](#input-navigation-and-presentation)).
5. **Handle prompts and effects.** Implement the prompt kinds and effects that
   your enabled commands can produce ([Prompts and effects](#prompts-effects-and-progress)).
6. **Add optional pieces** only where needed: resize, text mode, extra
   placements.
7. **Commit editing.** Open the real Git file, sync it in full, confirm or abort
   exactly, and recover from a rejected close
   ([Commit editing](#current-real-file-commit-editing)).

Start from the recorded exchange [rich-lifecycle.jsonl](client-exchanges.md#rich-lifecyclejsonl)
and the [worked exchanges](client-exchanges.md#worked-exchanges). Payload
schemas are in [client payloads](client-payloads.md#core-payload-quick-reference).

## Concepts

- **The server owns the document.** Text, structure, cursor context and
  navigation come from the server's tree. A client never derives structure from
  the text it displays.
- **Views.** A view is a server-owned document with an identity. The client
  keeps the descriptor and decides which buffer, panel or window shows it
  ([Descriptors](#descriptors-uris-and-view-lifetime)).
- **Versions and acknowledgements.** Every render has a version. The client
  applies it, then acknowledges that exact version. Incremental edits are only
  valid against the version the client acknowledged; anything else is resolved
  by a full resync ([render order](#render-and-acknowledgement-order)).
- **Input.** Keys are sent as canonical key steps with structured context, never
  as text positions parsed from the display
  ([Input](#input-navigation-and-presentation)).
- **Prompts and effects.** The server asks questions and requests actions
  (open a file, copy text, edit a draft) through prompts and effects. A client
  implements the ones its enabled commands can produce
  ([Prompts and effects](#prompts-effects-and-progress)).
- **Text mode.** A disposable plain-text copy for editing and copying. It is not
  a Git edit and never reaches the server's tree.

## Capability map (`customRender`)

The rich protocol has a small required core and a set of optional workflows. A
client that forwards unrestricted input must implement the dependencies of
every operation it can reach.

| Feature | Requirement | What the client does | Bundled-client reference and limits |
|---|---|---|---|
| Lifecycle, `initialize`, status `view/open`, render, apply, acknowledge, resync | Core | Required for any useful session | Neovim `view.lua`, `keymap.lua`, `keys.lua`; VS Code `render.js`, `views.js`, `requests.js`, `commands.js` |
| Structured `view/key` or `view/invoke` with exact displayed cursor, selection and version | Core | Required for navigation and status stage/unstage. Never parse text for structure | Same files |
| Prompt and effect handling | Required when enabling operations that produce them | Reduced clients can allowlist directly invoked supported commands and avoid unrestricted key or menu forwarding. Hiding UI entries alone is not exclusion | |
| Dynamic `view/keymap` | Optional alternative | `static` can replace it, with the limits described under Input | Neovim is dynamic; VS Code is static |
| Resize and `view/setMode` | Useful | Width-sensitive layout and text mode; not a prerequisite for core status | |
| Commit editing | Optional workflow; required for commit-message editing | Real Git file, full sync, exact synchronized confirmation or saved-file close, explicit abort and recovery. Exclude producing commands if unsupported | Neovim `edit.lua`; VS Code `drafts.js`, `edit.js`. Message-history recall is not provided (tracked as R-EDIT-HISTORY in [TASKS](../TASKS.md)) |
| Log selection and commit picker | Optional workflow | Rendered log, selection mode, structured exact-acknowledged commit node. No generic choice picker substitutes | Server resolves the selection; the client forwards input and displays the view |
| Process log | Optional workflow | Separate process-log commands and views; do not link process-log views to message payloads | |
| File visiting | Optional | Handle the `visitFile` effect and open the resolved URI and location. Not a client-side Git lookup | |
| Visual selections | Optional | Send inclusive selection lines with cursor, mode and displayed version | Editor-specific; the server handles patch selection |
| Companion and split views | Optional, workflow-dependent | Support multiple descriptor lifetimes and placement effects. Placement is a hint. A single replaceable window does not automatically preserve simultaneous view lifetimes | Placement fallback is client-specific |

These are client-specific, not parity guarantees. Consult the sources listed
under [notes for implementers](#notes-for-implementers) and `src/session.rs`
for actual behavior.

## Methods and lifecycle

Direction is relative to the language server. Custom capabilities are client
preferences, not arbitrary-method negotiation.

**Undeclared optional behavior.** In production, an undeclared optional effect
becomes a warning-message effect, an undeclared non-main view placement falls
back to `main` without changing the view descriptor identity, and an undeclared
prompt becomes a warning effect. `cfg(test)` library builds assert at emission
time before these fallbacks; `allows_prompt` remains a non-panicking preflight
check. No declaration keeps the legacy unrestricted behavior.

| Method | Direction / JSON-RPC kind | Result or purpose |
|---|---|---|
| `initialize` | client → server request (standard) | `capabilities.experimental.magit` declares rich v1; absence selects Plain. The declaration carries `v` (selected session version; only `1`) and optional `minimumVersion` (oldest usable session version; defaults to `v`, must be a positive integer not above `v`). Key preferences are `keys` (`dynamic` or `static`) and `modifiers` (`full` or `basic`) inside that block, beside `layout`, `effects`, `prompts` and the optional `pick` block. The result advertises `capabilities.experimental.magit.protocolVersion` (currently `1`). Profile remains in initialization options. |
| `initialized` | client → server notification | Standard lifecycle. |
| `shutdown` / `exit` | client → server request / notification | Standard lifecycle; pending drafts and processes are cancelled on connection shutdown or disconnect. |
| `workspace/didChangeConfiguration` | client → server notification | Triggers configuration reload; do not assume its settings payload is ingested. |
| `view/open` | client → server request | `{kind,args?,placement?,viewport}` → `ViewDescriptor`; the status repository is in `args.repo_path`. |
| `view/close` | client → server request | `{viewId}`; closes a view. |
| `view/invoke` | client → server request | Command and optional args, cursor, selection and version → `{effects}`. |
| `view/key` | client → server request | One canonical key step plus editor mode, cursor, selection? and version → `{effects}`. |
| `view/render` | server → client notification | Full `{version,text}`, incremental `{version,baseVersion,edits}`, or metadata-only `{version,mode,pending?,menu?}`. Metadata-only preserves content and version while applying metadata and acknowledging application. |
| `view/rendered` | client → server notification | Acknowledges the exact applied `{viewId,version}`. |
| `view/resync` | client → server request | `{viewId}` → current full render; replace local content. |
| `view/resize` | client → server notification | `{viewId,cols,rows}`. |
| `view/setMode` | client → server request | `{viewId,mode}` → effects. |
| `view/keymap` | server → client notification | Complete replacement bindings for the scope, with capture, mode, pending and live keys. Normal notices use the view render version; draft keymaps use 0. This is separate bookkeeping, not a render acknowledgement or a guaranteed newly incremented counter. Static delivery does not require pushes. |
| `view/prompt` | server → client notification | Prompt request data; answer through `view/promptRespond`. |
| `view/promptRespond` | client → server request | `{promptId,cancelled,value?}`; the result is currently a generic JSON value. |
| `view/effects` | server → client notification | Asynchronous effects, for example a draft editor opened after an action returned. |
| `textDocument/didOpen`, `didChange`, `didClose` | client → server notifications | Full-sync commit file stream; ordinary `didClose` confirms saved disk bytes (VS Code exception under [commit editing](#current-real-file-commit-editing)). |
| `workspace/executeCommand` | client → server request | `magit.command` with one run-aware semantic `common.confirm` argument; see [commit editing](#current-real-file-commit-editing). |
| `window/workDoneProgress/create` | server → client request | `{token}`; answer the matching JSON-RPC request ID (the server currently does not await the response). |
| `$/progress` | server → client notification | `{token,value}`; value kinds are `begin`, `report` and `end`. |
| `window/workDoneProgress/cancel` | client → server notification | `{token}`; cancels the matching active operation. |
| `window/showMessage` | server → client notification | `{type,message}` standard LSP message. |

The lifecycle also includes `view/pick` (server → client) and `view/pickRespond`
(client → server) for the optional `pick` capability. Their payloads are not
yet described in this guide.

### Version handshake

- The server strictly accepts `v = 1`. It accepts an optional `minimumVersion`
  when it is a positive integer not above `v`. It rejects any other declaration
  with a readable initialize error, before creating a session or opening a rich
  view.
- It advertises `capabilities.experimental.magit.protocolVersion = 1` as the
  version of every accepted rich session.
- Neovim declares `v = 1` and `minimumVersion = 1`, and requires a matching
  positive-integer advertisement before opening views or sending rich traffic.
  VS Code declares the same, and in its `client.start()` success path requires
  the same matching advertisement before registering semantic tokens, opening
  views or sending rich traffic.
- A missing, malformed or different advertisement produces a readable
  required/advertised-version error and stops the transport. An initialize
  rejection reports the server's explanation and stops the transport, without
  retry or downgrade.
- Treat an initialize rejection as a hard failure; there is no fallback to
  Plain. The package-version warning is separate.

### Standard providers

- **Advertised and implemented:** `textDocument/documentSymbol` (document
  outline), `textDocument/definition` (tree-backed definition and navigation),
  `textDocument/documentLink` (links; no resolve), `textDocument/foldingRange`
  and `textDocument/semanticTokens/full` (full only; no range or delta).
- **Shared by both presentations:** those providers, plus advertised code
  actions, the `magit.command` execute command, and document synchronization.
  Plain code actions and commands are implemented semantic-action dispatch, not
  future targets.
- **Not implemented:** completion, hover, references, rename, diagnostics,
  formatting, document-link resolve, and semantic-token range or delta. Plain
  completion candidates and broader Git and workflow providers remain target
  work. Optional providers are not prerequisites for basic status and staging.
- **Lookups:** requests identify a document by URI. Positional lookups use the
  acknowledged tree, falling back to the current tree before the first
  acknowledgement, and return `null` in text mode.
- **Synchronization:** commit draft documents use full sync
  `{openClose:true, change:1}`. For the Plain presentation see
  [Level 0](client-implementation-levels.md#level-0--connection-initialization-and-document-synchronization).
- **Semantic tokens:** the legend includes custom `tokenTypeGroups`.
- Source: the server capability construction in `src/server.rs`.

## Descriptors, URIs and view lifetime

`ViewDescriptor` carries server-issued identity, kind, URI, title, placement,
mode, scope and capture state (`src/view.rs`).

- Treat the URI as opaque. Retain the descriptor and associate it with the
  server view ID.
- Placement is a hint, not a command to create a particular native layout.
- `view/close` closes one view. Push and pop effects describe stack behavior,
  but clients still decide concrete buffers, panels and windows.
- Do not assume that replacing one window handles every lifetime or companion
  workflow. A single-window client may replace the visible presentation, but it
  must retain prior view identities and restore or focus them on pop. Optional
  splits do not remove push, pop and focus lifetime bookkeeping.

### Render and acknowledgement order

1. On open, retain the descriptor and await and apply the initial render. Render
   and keymap notifications have separate bookkeeping. Ordinary keymap notices
   use the view render version, while draft keymaps use 0. A keymap notification
   is a complete replacement, not a render acknowledgement or a guaranteed newly
   incremented counter.
2. Apply a full render by replacing all text. No `baseVersion` is required for a
   full render.
3. If `text` is present, it takes precedence: replace all text regardless of
   edits. Otherwise apply edits only if local content is exactly `baseVersion`.
   Line ranges are half-open `[startLine,endLine)`. The current producer emits
   zero or one prefix/suffix replacement. Both bundled clients apply supplied
   edits bottom-up by descending `startLine`; ordering semantics for arbitrary
   multiple or overlapping edits are not defined.
4. Render text lines verbatim. A metadata-only render has neither `text` nor
   `edits`: preserve text and version, apply its mode, pending, menu and cursor
   metadata, then acknowledge application. Apply metadata that accompanies
   content renders as well. Only after application send `view/rendered` for that
   version.
5. The server retains only the current and the last acknowledged trees.
   Positional commands must name the displayed version; stale or omitted
   positional versions are refused. Commit selection confirm and toggle-mark
   require the exact acknowledged version. Non-positional commands ignore
   version.
6. If a base is unavailable, an update is lost, or local state cannot be proven
   to match, request `view/resync`, replace content with the returned full
   render, then acknowledge. Never acknowledge before application.

Selections use inclusive document line endpoints (`startLine` through
`endLine`); line edits use exclusive ends. The cursor is zero-based. Pass
structured cursor, selection and editor mode; never derive them by parsing
display lines (`src/protocol.rs`, `src/tree.rs`, `src/session.rs`).

## Input, navigation and presentation

### Keys

- Canonical keys use `[modifier+]*key`, with lowercase modifiers in `ctrl`,
  `alt`, `shift`, `meta` order and W3C key names. Chord steps are sent
  individually.
- `dynamic` delivery consumes complete `view/keymap` replacements atomically.
  `static` ships generated mappings and requires synchronization with scope,
  mode and capture.
- Delivery and modifier preferences do not negotiate client feature support or
  suppress server commands and menu entries. Binding status is not a capability
  gate.
- Terminal modifier loss, VS Code layout, IME and dead-key limits, and reserved
  editor shortcuts constrain capture. Do not intercept native behavior outside
  the active view or editor focus.

### Reduced clients

A client can safely exclude unsupported workflows only by restricting all
invocation paths to an explicit, documented allowlist of directly invoked
supported commands, and by not forwarding unrestricted keys or menus. Merely
hiding buttons or menu entries is insufficient if other input can still invoke
them. A client that forwards unrestricted input must implement the dependencies
of every reachable operation, or state that this reduced mode is not safely
supported. There is no automatic disabling.

### Menus

Menu actions that operate on documents target the nearest applicable non-menu
ancestor, skipping stacked menus. This includes the dispatch menu's text-mode
toggle: menus above the target close, and mode render and keymap discovery
identify the owning document. Without an applicable document ancestor, the
action reports "Not available in this view" and leaves the menu intact.
View-local operations (cancel and quit, dispatch help, and menu argument save
and reset) remain on the invoking view. This is server-side command routing;
wire payloads are unchanged.

### Text mode

- Text mode is disposable local plain-text editing and copying, not a Git edit
  or a managed draft. Local changes are not sent to the server tree,
  synchronized to Git, or preserved when the server replaces the document.
  Interactive mode is read-only server-rendered display.
- On entry the server sends a metadata-only render at the unchanged
  content and version. Preserve the text, apply the mode, and acknowledge it. Do
  not require a native `view/setMode` control: mode changes produced by enabled
  server keys still arrive in render metadata and must be honored.
- In text mode capture is off and only `common.toggle-text-mode` remains bound.
  Other `view/invoke` and `view/key` commands are refused with a readable
  informational hint, and positional standard-provider requests return `null`.
  Refresh requests are deferred until exit.
- On exit the server applies any queued refresh and sends a full replacement,
  because locally edited text has no shared diff base. Discard the local edits
  and restore read-only interactive display. Never send those edits as
  `didChange` content of a commit draft.
- Neovim makes the existing buffer modifiable and restores its undo level on
  entry, then clears undo history and locks it on exit (`buffer.lua`). VS Code's
  virtual content provider remains read-only and queues refreshes
  (`session.js`); do not claim editable text mode there. Editable text mode is
  not a mandatory capability.

### Navigation and styling

Server navigation uses tree metadata; native cursor movement and search may
remain available where capture permits. Fold behavior is client-specific and
coordinated with server folding, not inferred from text. Styling may use
semantic tokens where actually advertised; do not require a particular theme or
color.

## Prompts, effects and progress

### Progress and messages

- For core key and stage operations the server sends
  `window/workDoneProgress/create` with a token, then `$/progress` `begin`
  (currently title `Git`, operation in `message`, cancellable true), reports as
  needed, and finally `end`.
- Current quirk: initialize inserts `capabilities.window.workDoneProgress: true`
  into its result, and the server sends create followed immediately by begin
  without waiting for the create response or negotiating client support
  (`src/server.rs`). A client using an LSP library should let it service
  standard requests and notifications. A manual transport must correlate and
  answer create by its JSON-RPC ID and dispatch notifications in both
  directions.
- `window/showMessage` is server → client `{type,message}`, used for startup and
  configuration errors.
- Cancellation is a client → server `window/workDoneProgress/cancel`
  notification carrying the active `{token}`. For example, after receiving
  begin, send
  `{"jsonrpc":"2.0","method":"window/workDoneProgress/cancel","params":{"token":"magit-lsp/mutation/1"}}`.
  The server reports `$/progress` with
  `value:{"kind":"report","message":"Cancelling…","cancellable":false}` and a
  separate informational effect, but keeps the operation reservation until its
  owner reaches terminal end. End alone does not state success. Operation
  outcomes and errors arrive separately through effects.
- Keep servicing prompt responses and progress-cancel notifications while an
  operation is outstanding; do not queue them behind its completion. A rich
  progress UI is optional; correctly servicing this protocol traffic is not.

### Prompts

Prompt kinds are `confirm` (boolean), `text` (string), `choice` (`{id}` or
`{custom}`) and `multiChoice` (`{ids:[...]}`). All responses include
`cancelled`; cancellation has no value requirement. Honor labels, defaults,
choice item IDs, and secret masking and no-history behavior where applicable
(`src/protocol.rs`, Neovim `prompt.lua`, VS Code `prompt.js`). If an unsupported
prompt arrives, answer with `cancelled:true`.

### Effects

Effects serialize with camelCase `type` discriminators, for example `pushView`,
`popView`, `focusView`, `visitFile`, `editDocument`, `passThrough`, `clipboard`,
`message` and `quit`; not Rust enum variant names. Messages carry level and
text, and optionally hint and detail. Visit-file uses a resolved file URI and a
zero-based location. Rendering is not an effect. Implement each effect used by
enabled commands, with readable errors.

## Current real-file commit editing

The server hands the client a real Git file to edit. The client syncs it in
full, then confirms or aborts it explicitly.

### The effect

`{type:"editDocument",runId,uri,text,version:1,kind:"commit-message",title,mode:"realFile",scope:"commit-message"}`.

- Open the exact canonical `file:` URI in a permanent native editor, not a
  virtual provider.
- Use one full-sync stream: bounded UTF-8, 1 MiB, strictly increasing i32
  versions. Version 1 is for new runs; recovery reuses the pending run's
  accepted snapshot and version.
- Send one full-text change per `didChange`, never a second custom text
  channel. Native save writes the file and stays editing.

### Confirming

- **Explicit confirmation.** After flushing the exact latest text, send
  `workspace/executeCommand {command:"magit.command",arguments:[{command:"common.confirm",runId,uri,version,source:"synchronized"}]}`.
  The server validates that version and writes it safely.
- **Saved-file close.** Use `source:"saved-file"` instead. The server reads the
  saved disk bytes and never substitutes unsaved `didChange` text.
- A successful response is `{type:"confirmed",runId,uri,version}`. Git success
  is reported separately.
- Only these draft confirmation and Abort semantic commands are registered here,
  not the full Plain dispatcher.

### Closing the editor

- Ordinary `didClose` confirms saved disk bytes by accepted assumption, despite
  standard LSP's lack of run identity and reliability guarantees.
- VS Code identifies itself in `clientInfo`; its `didClose` is detach-only. Its
  adapter confirms only on an actual closed event for an owned last matching URI
  tab across all groups, using the run-aware semantic saved-file command. Focus
  changes, non-last tab closure, deactivation or disconnect, and language
  changes do not confirm. No synthetic `didClose` or capability negotiation is
  used.
- Native dirty-close behavior: Save saves then confirms; Discard-unsaved
  confirms the prior saved bytes; Cancel retains the editor.

### Aborting

Explicit Abort sends
`workspace/executeCommand {command:"magit.command",arguments:[{command:"common.cancel",runId,uri,version}]}`
for the exact synchronized draft version. Success returns
`{type:"aborted",runId,uri,version}`. On rejection, or a missing or mismatched
acknowledgement, retain the editable draft; only the exact acknowledgement ends
it.

### Failure and recovery

- Helper target, path, owner and run validation errors, exact-version errors,
  and read or write failures retain the helper. Registry locking arbitrates
  terminal and abort decisions once.
- Native safe-save replacement in the pinned directory is permitted. Symlinks,
  hardlinks, foreign owners and unrelated paths are rejected. Git owns
  effective-empty, template and cleanup semantics.
- A rejected sync produces a readable message effect and retains local edits. A
  rejected ordinary close re-presents the same pending run and accepted
  text and version: retain local text, restore an editable buffer with its sync
  and keymaps, and allow repair and retry without releasing the helper.
- The bounded in-memory per-repository history (50 entries, 1 MiB aggregate
  UTF-8, exact consecutive dedup, oldest eviction) retains eligible saved
  submissions and best-effort saved text on abort, never `didSave` alone.
- No `draft/*` wire methods, draft-error notification or managed provider exist.
- Recovery is best effort, not crash durability. The bridge is Unix-only. See
  [the editor bridge design](ARCHITECTURE.md#310-editor-bridge-open-gits-editor-inside-the-users-editor).

### Unsupported effects

If an unsupported `editDocument` arrives, explicitly abort its owning run with
`common.cancel` and `{runId}` rather than leaving Git suspended. Correlate
semantic responses by their JSON-RPC request IDs. Errors must remain readable
and must not resurrect terminal runs.

## Notes for implementers

| Client | Behavior and limits |
|---|---|
| Neovim | Dynamic keymaps and buffer-local capture (`clients/neovim/lua/magit-lsp/init.lua`, `view.lua`). The modifier declaration is GUI and terminal specific; do not promise `full` unconditionally. |
| VS Code | Static contributed bindings plus focus guards (`clients/vscode/lib/session.js`). Presents main and bottom layouts and menus with QuickPick; pass-through replay and placement are limited (`views.js`, `menus.js`, `effects.js`). |
| Plain | A standard document and code-action client; no clipboard or secret-prompt support. Optional capabilities degrade as documented in [client implementation levels](client-implementation-levels.md). The [plugin-free Neovim configuration](CLIENT_INSTALL.md#neovim-plugin-free-plain-lsp) is the minimal reference client. |

Where to look in the source: `src/protocol.rs` (wire types and serialization),
`src/server.rs` (dispatch and lifecycle), `src/view.rs` (descriptor),
`src/session.rs` (render and acknowledgement retention). Neovim:
`clients/neovim/lua/magit-lsp/` `init.lua`, `view.lua`, `buffer.lua`,
`requests.lua`, `keymap.lua`, `keys.lua`, `prompt.lua`, `effects.lua`,
`edit.lua`. VS Code: `clients/vscode/lib/` `session.js`, `requests.js`,
`render.js`, `views.js`, `commands.js`, `prompt.js`, `effects.js`, `drafts.js`,
`edit.js`. Re-check these as contracts evolve.

Behaviors recorded per known client: [known client behaviors](known-client-behaviors.md).
Unresolved design questions are in [OPEN_QUESTIONS.md](OPEN_QUESTIONS.md).

## Glossary

| Term | Meaning |
|---|---|
| Plain | The presentation selected when `capabilities.experimental.magit` is absent. Standard LSP only; Levels 0–3 |
| Rich | The presentation selected by the strict rich declaration. The custom `view/*` protocol; Level 4. `customRender` in section names refers to its capability surface |
| Core | The rich features required for any useful session: lifecycle, render and acknowledgement, and structured key or invoke traffic |
| Level | A cumulative set of client capabilities, derived from what the client declares |
| View | A server-owned document with identity, rendered as text plus a structure tree |
| Descriptor | The server-issued `ViewDescriptor` the client retains for a view |
| Acknowledgement | `view/rendered` for the exact version a client has applied |
| Resync | `view/resync`: replace local content with a full render after any loss |
| Effect | A server request for the client to do something (open a file, copy text, edit a draft) |
| Prompt | A question the server asks the user through the client |
| Presentation file | The file (default `.magit`) a Plain client opens to receive the status document |
