# Plain-key edit-shape traces

JSONL records preserve `textDocument/didChange` payload content and versions; only the machine-specific file URI is redacted. Each fixture is replayed in order through the plain harness's FakeEditor notification seam.

Provenance is per file:

- `batched-changes.jsonl` is the **only captured** fixture. It is the Plain Neovim native `NATIVE-DIVERGENCE` didChange from `make plain-neovim` (version 7; two ordered edits). It is a captured batched change within the native test flow, not an observation of a user selection or paste action.
- `selection-replace-pair.jsonl`, `selection-replace-single.jsonl`, `rangeless-full-text.jsonl`, `paste-multichar.jsonl`, `undo-after-repair.jsonl` are **reconstructed profiles**, not editor observations. They stand in for the missing actions: delete-then-one-char-insert pair (selection replace by line), ranged one-character replace (selection replace by character and paste one character), rangeless full text, multi-character paste, and undo after repair. Redo and rapid typing are not captured and remain reconstructed.
- The retained Helix single insert (one-character ranged insertion at 0:0, version 1) is documented at `docs/evidence/harness-reassessment-inputs-08.md:1091-1097`. It is provenance only and is **not** relabeled as a fixture or a new capture.

The profile test replays each fixture's ordered notification records and versions; shape classification is test-only and is not a production key classifier.
