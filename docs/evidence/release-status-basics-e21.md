# Release status-basics E21 — failing-step identification and repair

Base: `a0bd8ee`. Failing run: macOS arm64 release artifact SHA-256
`997ce9ed5270a6f111d577e36c40a8e5c74bcba19974c47f1da114b61c1e8ed5`,
`status-basics [standard 80x24]` → `expect: wait timed out`
(`/tmp/nfunc/_temp/native-functional-neovim.log:39-65`).

## Failing step (VERIFIED from the failure screen)

The failure screen shows `Staged changes (1)` with `M f.txt` fully staged,
`Unstaged changes (1)` with `M g.txt`, and `E21: Cannot make changes,
'modifiable' is off` on the command line. That is byte-for-byte the
post-hunk-stage state (`staged-hunk.screen`): the `s` stage keys were
processed and the staged render was published, yet the following bare `wait`
(`status-basics.scn:53`, after `keys standard: s`) never saw `idle()` true
within 2000 ms. A bare-wait timeout after any other step would show a
different staged/unstaged split, so the timed-out wait is the post-staging
one, not the earlier fold/unstage waits and not the later stash-block waits.

## E21 is expected, not the cause (VERIFIED)

`J` is an intentional native join in both profiles (`status-basics.scn:47`);
the oracle proves refusal by full-document equality (`document: before-edit`
+ `expect document "before-edit" unchanged`), never by message-line
appearance. E21 persists on the command line through every later snapshot
(local `refused-edit.screen` and `staged-hunk.screen` both show it), so its
presence in the failure screen carries no causal information. A hit-enter
prompt blocking RPC is ruled out: the screen shows only E21, no
`Press ENTER` text.

## Why bare idle outlasts the staged render (VERIFIED locally, INFERRED on macOS)

Live probing of the same step (`nvim --headless --server <sock>
--remote-expr` over `magit-lsp.debug` + `magit-lsp.view`) shows the hunk-stage
keys hold `idle()` false with `requests=1, queued=1, progress=1` and a stale
`version/acked` while the Git stage plus its progress token settle; the new
render, ack, and token refresh land together afterward. The failure run
published the staged render (screen proves it) while idle stayed false, so
the bare wait gated on trailing settle (progress end / token presentation),
not on the stage operation's completion. Which trailing component lingered
past 2 s on the hosted runner is INFERRED (no macOS trace survives); RPC
answering versus idle-false cannot be separated from the released log, but
the `wait screen contains` barrier below reads via tmux capture-pane rather
than Neovim RPC, so it is independent of that ambiguity.

## Repair (scenario-local only)

`status-basics.scn:53`: bare `wait` → `wait screen contains
"Staged changes (1)"` (existing `expect` + `snapshot: staged-hunk` kept
verbatim). The text `Staged changes (1)` is reachable only when the server
applied the stage and published the staged render — a dropped or refused `s`
leaves `Staged changes (0)` and times out — so the barrier catches a missing
operation, not just eventual idle. No Lua was added, so no `no_message`
guard applies; no production or shared-harness code changed. The
before-edit document oracle and the stash refresh/fold/expand checks are
untouched.

## Verification (Linux)

- `make ui-file FILE=tests/ui/scenarios/status-basics.scn` → exit 0
  (`ok: build`, `ok: ui-file`); default combo standard 80x24.
- Fresh `staged-hunk.screen`/`.ansi` and `stashes.screen`/`.ansi` rewritten
  under `build/ui/status-basics/`; owned tmux session stopped
  (`tmux -L magit-ui ls` → no socket); no owned `magit-lsp`/Neovim UI
  survivors (remaining `magit-lsp` matches are the unrelated codegraph host).
- Hosted macOS arm64 release-artifact proof is deferred to the orchestrator;
  this Linux pass does not claim macOS equivalence.
