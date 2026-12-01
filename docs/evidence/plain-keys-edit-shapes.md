# Plain-key edit-shape evidence

## Capture boundary

`make plain-neovim` passed on 2026-11-18 (`ok: build`, `ok: plain-neovim`). The native scenario runs ordinary Neovim typing followed by undo and verifies the authoritative server repair. The actual Neovim log packet for the native insertion/undo sequence is a single versioned `textDocument/didChange`, version 7, containing two ordered edits (insert `NATIVE-DIVERGENCE`, then delete that text). It is retained in `tests/fixtures/lsp_traces/plain_keys/batched-changes.jsonl` with only the temporary file URI redacted. It is **not** evidence for a user selection/paste action; it is a captured batched change within the native test flow.

Helix provenance: `docs/evidence/harness-reassessment-inputs-08.md:1091-1097` retains an actual Helix 25.07.1 version-1 didChange with a one-character insert at 0:0. The capture is retained there verbatim and not relabeled as fresh capture.

The fixture profiles are test-only structural inputs. Exactly one fixture, `batched-changes.jsonl`, is captured; every other fixture is a reconstructed profile whose contents are not claimed as observed editor output. The native Neovim target does not capture all individual editor actions as isolated traces. No scripted native Helix capture exists beyond the retained historical single insert.

## Editor/action matrix

`Captured` means an actual editor didChange record exists for that action. `Reconstructed` means the fixture is a test-only structural input standing in for the action; no editor observation of that action exists.

| Action/shape | Plain Neovim | Helix | Fixture / status |
|---|---|---|---|
| Single insert of one character | Reconstructed (not captured as an isolated fixture; the native typing flow emits a batched two-edit packet) | Captured: one-character ranged insertion at 0:0, version 1 (provenance only, not a fixture) | Neovim: reconstructed. Helix: captured historical trace at `docs/evidence/harness-reassessment-inputs-08.md:1091-1097`; this is the single-insert shape. |
| Selection replace by character | Reconstructed | Reconstructed | `selection-replace-single.jsonl` (reconstructed) |
| Selection replace by line | Reconstructed | Reconstructed | `selection-replace-pair.jsonl` (reconstructed); the pair shape is an explicit design candidate only |
| Paste one character | Reconstructed | Reconstructed | `selection-replace-single.jsonl` (reconstructed) |
| Paste several characters | Reconstructed | Reconstructed | `paste-multichar.jsonl` (reconstructed) |
| Rapid typing | Reconstructed (the native `batched-changes` packet is a two-ordered-edit payload, not proof of rapid typing) | Reconstructed | `batched-changes.jsonl` is the captured native packet but is not a rapid-typing observation; rapid typing remains reconstructed |
| Undo after server repair | Reconstructed (the native target exercises insert/undo plus repair but captures no isolated undo packet) | Reconstructed | `undo-after-repair.jsonl` (reconstructed) |
| Redo after server repair | Reconstructed (never exercised or captured) | Reconstructed | `undo-after-repair.jsonl` stands in for the undo/redo-after-repair shape |
| Delete then one-character insert at the same start in the next notification | Reconstructed | Reconstructed | `selection-replace-pair.jsonl` (reconstructed); neither editor's capture of this pair is available |

## Structural shape audit

The only accepted descriptions are: (1) a single insert; (2) one ranged replace by one character; (3) delete then a one-character insert at the same start in the next notification. The test-only profile audit classifies `selection-replace-pair` as (3), `selection-replace-single` as (2), and `rangeless-full-text`, `batched-changes`, `paste-multichar`, and `undo-after-repair` as **Other / not accepted**. The single-insert form is also directly classified by the harness test, using the retained Helix provenance description. This audit does not implement the T035 classifier or make a production-policy decision.
