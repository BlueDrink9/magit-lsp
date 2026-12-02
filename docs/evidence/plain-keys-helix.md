# Plain keys: Helix manual checklist

Manual, text-only checklist for the experimental Plain-key path in Helix. It
records what to do and what the server-owned document must show; it is not an
automated Helix suite and does not claim Helix support. This checklist was
authored, not executed, in the T038 change: no Helix binary was invoked here and
`make helix-smoke` is not part of the ticket verification. Rows stay unchecked
until a person runs them on the installed `hx`.

Prior Helix provenance: [`plain-keys-edit-shapes.md`](./plain-keys-edit-shapes.md)
retains one historical Helix 25.07.1 version-1 didChange containing a
one-character insert at 0:0
([`harness-reassessment-inputs-08.md`](./harness-reassessment-inputs-08.md)).
That capture proves only the single-insert shape. Selection-replace pairing and
undo are reconstructed profiles, not Helix observations. Follow the
[no-vision policy](../../AGENTS.md#working-conventions): evidence is the
`.magit` buffer text, `:messages`, Git state and the server log; never images.

## Setup

1. Use a disposable repository with two unstaged files and known content (for
   example the `two-hunk-siblings` fixture layout).
2. Attach Helix through the generic TOML in
   [the client spec](../CLIENT_SPEC.md#generic-helix-reference-configuration);
   do not load a Helix-specific adapter.
3. Open `.magit`. The server-rendered status shows the `Keys:` header row; the
   default is `Keys: off (built-in)`.
4. Record `git rev-parse HEAD`, `git write-tree` and copies of the worktree
   files before each check.
5. To arm a document, select the `Keys: off ...` row and run the code action
   **Keys: on/off** (or toggle it back off for the off check). An edit to the
   header row is repaired, never armed.

## Checklist

| Check | Steps | Pass when | Result |
| --- | --- | --- | --- |
| Keys off and toggle | With `Keys: off`, type `s` at a file row. Toggle to `Keys: on (document)` and inspect the header. | Off: the typed character disappears and HEAD, index and worktree are byte-identical. On: the header reads `Keys: on (document)` and survives a view-stack round trip. | [ ] not run |
| Single-key stage | Keys on. Put the cursor at the start of an unstaged file row and insert the single character `s`. | Exactly that file appears under `Staged changes (1)`; `git diff --cached --name-only` lists only that path; the worktree file is unchanged; the typed `s` is gone. | [ ] not run |
| Selection-replace pairing | Keys on. Select the whole unstaged file row (line selection), delete the selection, then insert the single character `s` at the same start before the timeout. | The paired selection stages exactly that row. A paste, a multi-character insert, or an insertion at a different start is refused and the row is restored. | [ ] not run |
| Lone deletion restore after timeout | Keys on. Delete a file row's text without following it with a key. Wait longer than `plain.keys.pair_timeout_ms` (default 250 ms), then type any single character at the deletion start. | The document first shows the accepted pending deletion; after the timeout the next edit is refused, the authoritative row is restored, and Git is unchanged. There is no timer-driven restore: the repair is delivered with the next notification. | [ ] not run |
| Destructive key | Keys on. Type a key bound to a destructive command (for example a discard key) on a changed row. | `:messages` shows one line, `destructive command; use the code action`; the row is repaired; HEAD, index and worktree are unchanged. The action remains reachable only through the code action. | [ ] not run |

## Recording results

For each run keep the final `.magit` text, `:messages`, the exact
`git rev-parse HEAD`, `git write-tree`, `git status --porcelain=v1` and the
server log. Mark a row pass only when both the document and Git observations
match; otherwise record the observed text and leave the row failed. This
checklist does not replace the Rust regressions in
`tests/plain_keys_safety.rs` / `tests/plain_keys_e2e.rs` or the plain-Neovim
scenarios in `tests/ui/scenarios/plain-keys-*.scn`.
