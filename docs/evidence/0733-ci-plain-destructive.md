# 07:33Z CI failures Part 5/5 — durable destructive Plain-key refusal (test-only)

Base: `61b3801`. Closes the batch; tick after this part.

## Failure signature (from ticket)

- Main run `48737274974` failed in
  `tests/ui/scenarios/plain-keys-destructive.scn`: the transient screen
  assertion (`expect screen contains "destructive command; use the code
  action"`, old :24) runs after the authoritative repair wait (:23), so the
  refusal text can already be erased from the pane when the screen is polled.
- Oracle: the refusal text is defined in `src/session.rs:75-79`
  (`"destructive command; use the code action"`, required before Git);
  `docs/PLAIN_KEYS.md:20-21` requires the refusal before Git.

## Change (this change, tests only)

- `tests/ui/plain_scenario.lua` (`PlainUI.snapshot`): new
  `destructive_refused` boolean mirroring `stale_feedback` — true when
  `:messages` history contains `destructive command; use the code action`.
  Observes the durable `window/showMessage` route, never reparsed pane text.
- `tests/ui/scenarios/plain-keys-destructive.scn`: replaced the transient
  `expect screen contains` with `wait state destructive_refused == true`
  after the existing `wait state authoritative_match == true`. The
  unchanged-document assertion, the `expect screen not-contains "s  M f.txt"`,
  the `expect no_message /Cannot execute Plain key/` negative, and all
  HEAD/index/worktree Git checks are untouched.
- No harness grammar, production, timing, or protocol change.

## Timing inference vs observations

- Refusal delivery (`src/server/plain.rs:1001-1003`, `show_message(2,
  message)`) returns `Ok(())` out of `execute_plain_key`; the outer worker
  then unconditionally calls `repair_plain_authoritative` (`:871-872`),
  which rewrites the buffer and erases the transient screen text. The old
  screen poll therefore raced the repair; the `:messages` history survives
  it (`plain_scenario.lua:141` precedent), so polling
  `destructive_refused` is race-free by construction.
- Durable history proves delivery directly: the passing run's
  `build/ui/plain-keys-destructive/destructive-refused.json` snapshot has
  `destructive_refused: true`, `authoritative_match: true`, and
  `messages: ["LSP[magit-lsp] destructive command; use the code action"]`.

## Linux result (this change)

- `make ui-file FILE=tests/ui/scenarios/plain-keys-destructive.scn` →
  `ok: build` + `ok: ui-file` (this worktree, 2026-12-11).
- Artifacts: `build/ui/plain-keys-destructive/destructive-refused.{json,screen,ansi}`,
  `build/ui/plain-keys-destructive/cleanup.json`
  (`remaining_owned_pids: []`, `socket_remains: false`, `cleanup_verified:
  true` — no orphan server; `ps` shows no `magit-lsp` server process).

## Explicitly pending hosted proof (not claimed)

- Windows/macOS CI must still run the scenario on hosted runners; Linux
  cannot prove those lanes. No platform verification is claimed here.
