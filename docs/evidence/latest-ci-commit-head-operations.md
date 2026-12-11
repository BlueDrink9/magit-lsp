# Part 2 evidence — `commit-head-operations` `--all` Extend wait (2026-12-11)

## CI failure (reference: `/tmp/fail3.log:3996-4022`)

- `--- commit-head-operations [standard 80x24] FAILED`
- Reason: `wait timed out for screen text 'Unstaged changes (0)'` (scenario
  `wait screen contains`, 2 s bound).
- Captured screen: status view with pre-Extend tree — `Staged changes (0)`,
  `Unstaged changes (1)` (`M f.txt`, `+tracked all`), `Untracked files (1)`,
  `Head: f2013a9 main Native HEAD baseline`.
- Bottom cmdline row shows
  `:lua assert(not require('magit-lsp.view').current().document)`.

## Proven facts (VERIFIED)

1. The runner returns immediately on a failed screen wait
   (`scripts/ui_lib/scenario.py:1137-1149`), so in CI statements after the
   failed wait (snapshot, the `:lua` keys, the exact Git oracle) never ran.
   No Git oracle and no Lua result exist for the CI `--all` hop.
2. The cmdline text is **not** a Lua assertion error: the CI log and screen
   contain no `E5108`, no `Error executing lua`, no traceback — only the
   typed text. The scenario's binding no-Lua-error gate
   (`expect no_message /E5108|Error executing lua|unexpected draft/`) runs
   later and passes in every green run.
3. The text is unexecuted/stale terminal content, not an open cmdline: in
   green runs the identical `:lua` row (typed by the earlier staged-Extend
   hop) is visible in `extend-tracked-all.screen` while later normal-mode
   keys (`-`, `e`, menu opens) demonstrably dispatch — an genuinely open
   cmdline would swallow them as text. Same for a lingering `:q` row seen
   in `extend-staged-no-editor.screen` while `c`/`e` still dispatch.
4. Local `make ui-file FILE=tests/ui/scenarios/commit-head-operations.scn`
   on the pre-correction tree PASSED (standard 80x24) but wrote
   `reset-author-evidence.json` with every check green — the CI failure did
   not reproduce locally. Classification: flake (synchronization race), not
   a reproducible regression.

## Failing hop and correction

Failing hop: after `keys: e` (Extend with `--all` armed), the post-commit
status render did not show `Unstaged changes (0)` within the 2 s text poll —
with the pre-Extend tree still visible. Consistent with the key arriving on
a stale view version (keys capture view/version at press time,
`clients/neovim/lua/magit-lsp/view.lua:1163-1183`; the server gates stale
origins) or the async effect application (`view.lua:1187-1200`) plus
`git commit --all --amend` + refresh outlasting the poll. A fresh local run
then failed the same way one hop earlier (staged Extend, `Staged changes
(0)` wait), confirming the race is in the shared key→render path, not in
`--all` semantics.

Correction (scenario only, no oracle weakened, no timeout inflated, no
harness/server change): bounded render/ack barriers with existing
primitives at both Extend hops —

- staged hop: `wait` → `wait settled` before `keys: e`; added `wait
  settled` after it (drains async effect application before the text wait);
- `--all` hop: `wait` → `wait settled` after `keys: - a`, plus menu-option
  barrier `wait screen contains "(--all)  [x]"` proving the toggle armed
  before `e` is pressed; added `wait settled` after `keys: e`.

## Verification (A1/A2)

- `make ui-file FILE=tests/ui/scenarios/commit-head-operations.scn` →
  `ok: ui-file`, twice after correction:
  - run `20261211-061402-8875f230420efeaa` → PASS (standard 80x24)
  - run `20261211-061444-838f4cbdebe841c3` → PASS (standard 80x24)
- `grep -rn E5108|Error executing lua` over the run's `.screen`/`.ansi`
  artifacts → no hits.
- One intermediate post-correction run failed at the staged hop with the
  same pre-action-tree signature, then passed after the staged hop got the
  same barrier treatment — a green rerun alone is not root-cause proof;
  the barriers above are the correction, the reruns only the check.

## Open inference (INFERRED, needs reticket if pursued)

The keystroke-level race (stale-version refusal vs. >2 s server round-trip
vs. pty input-queue delay leaving stale cmdline rows in captures) cannot be
separated from scenario-level evidence. No server/harness change was made;
if a wire-level verdict is wanted, reticket with live `view/key`
request/response + ack-version tracing around the Extend hops.
