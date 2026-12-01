# Client implementation levels

This page is the detail behind the [levels summary](CLIENT_SPEC.md#client-implementation-levels)
in the client specification. For each level it says what the client sends and
receives, which standard capabilities it declares and what happens when one is
absent, the recorded exchange, and the tests that prove it.

Levels 0–3 are cumulative Plain capabilities. Level 4 is the rich protocol used
by the bundled clients. A client that stops at Level 1 keeps a working read-only
status document. The server omits or disables features above a client's level
rather than advertising them speculatively.

## How the server decides

The server selects a presentation at `initialize`.

- **Plain or rich.** `negotiate` in `src/presentation/mod.rs` selects
  `Presentation::Plain` exactly when `capabilities.experimental.magit` is
  absent. A present block is validated strictly as rich v1 and selects Level 4.
  `initializationOptions.profile` is not a selector.
- **The Plain level.** It is derived from the standard capabilities the client
  actually declares, not from its name or version. The server extracts them into
  `PlainCapabilities`. The generated
  [capability levels](schema/capability-levels.md) table lists each extracted
  capability and the level it belongs to. It is generated from the capability
  field set and checked against the implemented struct by `tests/schema.rs`.
  The generated [presets](schema/capability-presets.md) show five tested
  declaration sets.
- **`textDocument.foldingRange`** is request-only. The server answers folds once
  the client declares it, so it gates no lower level even though it is grouped
  with the Level 3 extras.
- **Client quirks.** A quirk from [known client behaviors](known-client-behaviors.md#known-client-behaviors)
  can correct one recorded behavior beyond the declaration. The quirk's
  capability override is applied to the negotiated `PlainCapabilities` before
  the level is used.
- **`workspace/executeCommand`.** Actions are offered and run through
  `magit.command` without the client declaring it
  (`tests/plain_actions.rs::code_actions_work_without_execute_command_declaration`).
- **Completion.** `completion` is not implemented. The server advertises no
  `textDocument/completion` provider and registers no handler. The field appears
  only in the `experimental.magit.effective` echo and unlocks no level, and
  unregistered methods fail with `-32601`, so do not depend on completion
  (`tests/plain_core.rs::absent_selector_selects_plain_and_extracts_standard_capabilities`,
  `tests/plain_harness.rs::real_binary_lifecycle_and_current_unsupported_methods_are_honest`).

**Example of a quirk correction.** The recorded trace
`tests/fixtures/lsp_traces/initialize-plain-neovim-0.12.6.json` (Neovim 0.12.6)
declares `workspace.applyEdit` and omits `workspace.workspaceEdit.documentChanges`,
yet Neovim still applies `workspace/applyEdit` edits that use `documentChanges`.
The generated known-client appendix records this as `assume-document-changes`,
with the fake-editor model `neovim-accepts-undeclared-documentChanges`
(`crates/test-support/src/editor_model/mod.rs`), so the server corrects the
declaration. The correction is bounded to the matched client version; do not
generalize from this trace. The same trace also matches `apply-result-unreliable`
(`silent-stale-apply`), which reconciles a silent stale apply result without
changing the derived level.

## Level 0 — Connection, initialization and document synchronization

**Adds:** a session and document synchronization. No custom method is required.

**The client sends:**
- Standard `initialize` with the client's supported capabilities, then
  `initialized` and only standard document notifications.
- `general.positionEncodings` for the encodings it can apply. The server
  answers with one negotiated `positionEncoding`, and every range in both
  directions uses it. Omitted, the server selects `utf-16`.

**The client receives:**
- The standard server capabilities: `documentSymbolProvider`,
  `definitionProvider`, `documentLinkProvider` (no resolve),
  `foldingRangeProvider`, full `semanticTokensProvider`, `codeActionProvider`,
  `executeCommandProvider` for `magit.command`, incremental `textDocumentSync`
  and the negotiated `positionEncoding`.
- Incremental synchronization: `textDocumentSync.change: 2`, `openClose` and
  `save.includeText`. The server accepts ranged or rangeless `didChange`
  sequences and applies each change in order against the preceding result.
  Versions are opaque; do not assume the server's version is yours plus one.

**Capabilities and fallbacks:**
- `general.positionEncodings` absent → `utf-16`.
- An invalid or reversed range is rejected, and the server waits for an
  authoritative repair rather than guessing.
- `textDocument.foldingRange` and `textDocument.semanticTokens` only let the
  client request those providers; they gate nothing on the server.

**Exchange:** [plain-open.jsonl](client-exchanges.md#plain-openjsonl) records the
initialize handshake and the first document edit.

**Tests:**
- `tests/plain_core.rs::absent_selector_selects_plain_and_extracts_standard_capabilities`
  (selector and extracted capabilities)
- `tests/plain_sync.rs`:
  `stdio_advertises_incremental_sync_and_accepts_document_lifecycle`,
  `stdio_defaults_to_utf16_when_no_supported_encoding_is_offered`,
  `sequential_changes_are_atomic_and_encoding_aware`,
  `invalid_unicode_crlf_and_reversed_ranges_require_authoritative_repair`
- `tests/ui/plain_init.lua`: a minimal Plain client using stock Neovim
  capabilities (which include `window.showDocument` support, as relied on by
  the plugin-free configuration it boots)

## Level 1 — Plain read-only

**Adds:** the status document, delivered as a workspace edit.

**The client sends:**
- `textDocument/didOpen` for a presentation file (default name `.magit`,
  configurable through the `presentation_files` list, which defaults to just
  `.magit`).
- An echoing `textDocument/didChange` after applying each server edit.
- The matching `workspace/applyEdit` response.

**The client receives:**
- `workspace/applyEdit` carrying the complete status document (head, staged,
  unstaged and untracked sections, and hunks) as a standard `WorkspaceEdit`.
  With `workspace.workspaceEdit.documentChanges` the edit uses `documentChanges`
  and your current document version; without it the edit uses the legacy
  unversioned `changes` map.
- Answers to the advertised providers for the open document.

**How applying works:**
- Exactly one apply is in flight per document. A matching `didChange` echo is
  recognized by text hash whether it arrives before or after the apply
  response, so it is never mistaken for user input.
- A rejected or divergent edit is retried from authoritative text. Persistent
  format drift suspends further edits with one warning.
- The repository is resolved from the workspace folder or the document's
  parent. Ambiguous candidates produce `window/showMessage` and no render; the
  server never guesses for a mutation. Presentation files are excluded from
  untracked status.

**Capabilities and fallbacks:**

| Capability | Present | Missing |
|---|---|---|
| `workspace.applyEdit` | The server sends the status document as a workspace edit. | `window/showMessage` explains that the document cannot be rendered; the session is inert for it. |
| `workspace.workspaceEdit.documentChanges` | Versioned `documentChanges` edits, refused when your version moved. | Legacy `changes` edits without versions. |
| `general.positionEncodings` | Ranges use the negotiated `utf-8`, `utf-16` or `utf-32`. | `utf-16` is used; encode non-BMP ranges accordingly. |
| `textDocument.foldingRange` | You may request the advertised folds; server folding stays authoritative. | No folding requests; the text is unaffected. |

**Exchange:** [plain-open.jsonl](client-exchanges.md#plain-openjsonl).

**Tests:**
- `tests/plain_harness.rs::plain_did_open_apply_edit_is_pumped_and_echoed`
- `tests/plain_render.rs`:
  `controller_serializes_unicode_last_line_growth_and_shrink_without_eof_retry`,
  `named_workaround_reconciles_silent_stale_success_and_preserves_universal_safety`,
  `binary_profiles_watch_and_repair_divergence_in_both_response_orders`
- `tests/plain_sync.rs::observing_confirms_echoes_and_responses_in_either_order`
- `tests/plain_repo.rs::resolves_none_workspace_document_nested_alias_and_linked_worktree_without_guessing`
- `tests/plain_vis.rs`:
  `bootstrap_applies_default_and_repository_section_limits_to_plain_snapshots`,
  `plain_provider_ranges_honor_negotiated_encoding_for_unicode_and_reject_invalid_columns`

## Level 2 — Plain actions

**Adds:** staging, discarding, menus and selection, as code actions.

**The client sends:**
- `textDocument/codeAction` with a half-open range.
- `workspace/executeCommand` with the command `magit.command` and exactly one
  opaque argument `{command,documentUri,target?,viewGeneration}`.

**The client receives:**
- An array of standard `CodeAction`s. Implemented actions carry a `command`
  whose arguments are opaque. `target` is a tagged union with camelCase `kind`
  (`content`, `view`, `node`, `menuItem`).
- An offered target is re-validated against the current render: a still-current
  content offer executes, and an outdated one is refused without mutation with
  a readable stale-offer message after a refresh.
- Unavailable actions carry a disabled reason only when
  `textDocument.codeAction.disabledSupport` is declared; otherwise they are
  omitted. Planned commands stay disabled or omitted with their roadmap reason.
- The server advertises `magit.command` for `workspace/executeCommand`; the
  client does not need to declare the execute-command capability for action
  invocation to work.

**Capabilities and fallbacks:**
- `textDocument/codeAction` absent → no actions are returned and Plain status
  stays read-only.
- `disabledSupport` present → unavailable and planned actions are included with
  reasons; absent → those entries are omitted.
- `workspace.applyEdit` and `textDocument/codeAction` are both required for
  `status.stage`, `status.unstage` and `status.discard`. Without them those
  actions are unavailable with a readable reason.
- Selections are LSP half-open ranges in the negotiated encoding. The server
  resolves them against the exact snapshot and converts endpoints to its
  inclusive selection, so never parse rendered text for structure.

**Exchange:** [plain-code-action.jsonl](client-exchanges.md#plain-code-actionjsonl).

**Tests:**
- `tests/plain_actions.rs`:
  `action_target_uses_strict_camel_case_wire_fields`,
  `plain_discard_opens_a_document_confirm_and_cancel_changes_nothing`,
  `unavailable_actions_are_omitted_without_disabled_support`,
  `code_actions_work_without_execute_command_declaration`,
  `code_actions_are_unsupported_without_declaration`,
  `scoped_planned_and_unavailable_commands_are_disabled_and_forged_requests_are_refused`
- `tests/plain_select.rs`: `plain_log_select_offers_commit_code_actions`,
  `plain_log_select_confirm_returns_the_caller_menu_with_the_chosen_commit`
- `tests/plain_stack.rs`:
  `commit_menu_and_back_stay_in_plain_document_and_refuse_stale_targets`,
  `plain_menu_switches_use_retained_targets_and_restore_caller`

## Level 3 — Plain extras

**Adds:** prompts, commit-message editing and progress.

**The client sends:**
- `textDocument/didChange` for field and prompt edits.
- Code actions for the rendered Submit and Cancel rows.

**Prompts.** Document prompts (`confirm`, `text`, `choice`, `multiChoice`) are
rendered as rows and fields in the same Plain document. Type into a field, then
invoke the offered action. The server reconciles the field text against its own
document and repairs edits outside fields. Prompts need no capability beyond
Level 0 document sync. Secret prompts are unsupported: they cancel cleanly with
a readable message (`tests/plain_core.rs::plain_secret_prompt_refusal_uses_the_readable_constant`),
and credential-dependent work fails readably.

**Commit drafts:**
- `window.showDocument.support` present → the draft opens through
  `window/showDocument`, after any pre-opened buffer is replaced by a versioned
  apply edit.
- Absent → the server sends manual instructions naming the `COMMIT_EDITMSG`
  path together with the Confirm and Abort actions. You can still open that file
  yourself, send `didOpen` and `didChange`, and invoke the offered Confirm and
  Abort code actions. The manual path sends neither `applyEdit` nor
  `showDocument`. The instruction names the exact file URI and reads
  "Open {uri} to edit {title}, then use the Confirm commit or Abort commit code
  action".
- Saved-file close confirms the disk bytes. Explicit Abort uses the run-aware
  command and restores the status document only after its exact acknowledgement;
  a failed Abort retains the editable draft.

**Progress.**
- `window.workDoneProgress` present → the server runs
  `window/workDoneProgress/create` and `$/progress` begin, report and end for
  mutations.
- Absent → no progress notifications. The operation still runs and outcomes
  arrive as messages.

**Exchanges:** [plain-document-prompt.jsonl](client-exchanges.md#plain-document-promptjsonl),
[commit-edit-confirm.jsonl](client-exchanges.md#commit-edit-confirmjsonl) and
[commit-edit-abort.jsonl](client-exchanges.md#commit-edit-abortjsonl).

**Per-command availability.** [plain-support.md](plain-support.md) is generated
and checked by `tests/plain_support.rs::plain_support_registry_behavior`.
Regenerate it with
`UPDATE_PLAIN_SUPPORT=1 make test-rust FILTER="--test plain_support"`; the
staleness test fails when the checked-in file drifts. Do not hand-edit it. It
is the per-command, per-level answer to "which commands work at which level".

**Tests:**
- `tests/plain_prompt.rs`:
  `confirm_renders_title_detail_blank_and_custom_yes_no_rows`,
  `text_renders_one_prefilled_field_and_submit_cancel_rows`,
  `choice_answers_by_item_default_custom_or_cancel`,
  `multi_choice_items_toggle_and_done_answers_the_selection`
- `tests/plain_draft.rs`:
  `open_plain_commit_buffer_is_replaced_before_show_document`,
  `manual_plain_commit_instructions_have_no_apply_edit`,
  `saved_file_close_commits_the_disk_text`,
  `stale_explicit_confirm_is_refused_and_keeps_the_draft_pending`,
  `explicit_abort_creates_no_commit_and_restores_the_status_view`
- `tests/plain_harness.rs`:
  `plain_commit_editor_manual_instructions_cancel_pending_git_run`,
  `live_binary_progress_requests_are_serviced_while_command_runs`

## Level 4 — Rich protocol

**Adds:** native key capture, menus, prompts and picks, text mode, and the
real-file commit draft.

**The declaration.** The bundled Neovim and VS Code clients send the strict
rich declaration: `capabilities.experimental.magit` with `v: 1`, `keys`
(`dynamic` or `static`), `modifiers` (`full` or `basic`), `layout`, `effects`,
`prompts` and the optional `pick` block. Its presence selects rich instead of
Plain. Unknown fields and unsupported values are rejected. The accepted value
sets and which client type declares what are listed under [rich declaration
values](CLIENT_SPEC.md#rich-declaration-values).

`modifiers: "basic"` filtering is implemented. It retains a chord only when
every step lacks an explicit `shift` or `meta`, except the portable lone
`shift+Tab` backtab, and removes an unsupported whole chord rather than the
command. It affects keymap delivery and captured keys only, never command
availability through menus or direct invocation.

**Sends and receives.** The rich lifecycle: `view/open`, `view/render`,
`view/rendered`, `view/resync`, `view/close`, `view/invoke`, `view/key`,
`view/setMode`, `view/resize`, `view/promptRespond` and `view/pickRespond`, plus
the `view/keymap`, `view/prompt`, `view/pick` and `view/effects` notifications.
It adds dynamic or static key delivery, captured input, menus, native prompts
and picks, text mode, and the real-file commit draft. All payloads, ordering
rules and failure handling are specified in the client specification; they are
not repeated here:

- [Capability map](CLIENT_SPEC.md#capability-map-customrender),
  [Methods and lifecycle](CLIENT_SPEC.md#methods-and-lifecycle) and
  [Descriptors, URIs and view lifetime](CLIENT_SPEC.md#descriptors-uris-and-view-lifetime):
  the declaration, the full message set, and view identity.
- [Input, navigation and presentation](CLIENT_SPEC.md#input-navigation-and-presentation)
  and [Prompts, effects and progress](CLIENT_SPEC.md#prompts-effects-and-progress):
  keys, modes, folding, prompts, effects and work-done progress.
- [Current real-file commit editing](CLIENT_SPEC.md#current-real-file-commit-editing):
  the draft, confirmation and abort contract.

**Capabilities and fallbacks:**
- An absent `effects`, `prompts` or `layout` entry never receives undeclared
  optional payloads. The server turns an undeclared optional effect or prompt
  into a readable warning message and an undeclared placement into `main`,
  while `cfg(test)` builds reject the emission outright.
- `keys` controls dynamic versus static delivery; static does not replace key
  capture.
- A client that omits `editDocument` cannot receive commit drafts and must not
  enable commit commands. One that omits `visitFile` must not route visit
  actions.
- The core `view/open`, render and acknowledge, and key and invoke traffic has
  no capability fallback. Without it the rich presentation is unusable.

**Exchange:** [rich-lifecycle.jsonl](client-exchanges.md#rich-lifecyclejsonl).

**Tests:**
- UI scenarios in `tests/ui/scenarios/`: `status-basics.scn`,
  `common-navigation.scn`, `hunk-body-fold.scn`, `process-log.scn`,
  `log-select.scn`, `log-view.scn`, `commit-message-editor.scn`,
  `commit-confirm.scn`, `commit-real-file.scn`, `option-prompt.scn`,
  `multiple-views.scn`, `text-mode-roundtrip.scn`
- `tests/keymap.rs::basic_modifiers_keep_portable_backtab_and_drop_other_shift_or_meta_chords`
  (basic modifier filtering)
- `tests/plain_harness.rs`:
  `recorded_presets_and_named_profiles_bind_declarations_and_registry_behaviors`,
  `rich_server_render_ack_and_stale_resync_preserve_caller_reply`
- `tests/plain_core.rs`: `runtime_unsupported_effect_is_a_readable_message`,
  `unsupported_view_placement_falls_back_to_main_without_changing_descriptor`
- `tests/examples.rs::plain_examples_replay_against_the_real_binary`, which
  replays every recorded exchange, including `rich-lifecycle.jsonl`
