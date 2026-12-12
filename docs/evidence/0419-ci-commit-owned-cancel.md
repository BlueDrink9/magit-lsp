# 04:19Z CI failure clusters — commit-owned cancellation (Part 3)

The supplied `/tmp/fail10.log:2788-2792` reports E5108, “expected one cancellation lifecycle,” followed by hit-enter. That verifies the Lua assertion failed in that run; it does not establish whether the exact token had missing/duplicate events or whether bounded `progress_events` evicted them. The supplied evidence contains no complete-trace token counts, so eviction/race remains an inference rather than a diagnosis.

The scenario now waits for the observed token to leave client progress state and for readable Git failure feedback, then independently checks unchanged HEAD and hook TERM. It validates counts from the complete, flushed JSONL trace and saves the per-token count record. No production, client-debug or harness behavior was changed.

Local Linux verification: `make ui-file FILE=tests/ui/scenarios/commit-owned-cancel.scn` passed (`ok: build`, `ok: ui-file`). Retained text evidence is `build/ui/commit-owned-cancel/standard-80x24/cancelled.screen` (unchanged `0a27906` HEAD, staged change retained, readable `` `git commit` failed. ``) and `next-commit.screen` (working tree clean, successful `After progress cancellation` commit). `cancel-counts.txt` records `token=magit-lsp/mutation/6 begin=1 report=1 end=1`; the helper also asserts the unique report is `Cancelling…`, non-cancellable, and the full trace's feedback record contains the readable failure. The scenario's Git barriers assert unchanged HEAD and hook TERM; its subsequent commit assertion passes. The scenario runner owns session cleanup.

Hosted Linux rerun is deferred. Windows, macOS, and release proof are explicitly deferred; no cross-platform or hosted result is claimed.
