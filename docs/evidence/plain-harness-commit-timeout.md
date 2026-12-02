# Plain-harness commit-path pump timeout

`ClientPump::until` received one frame per iteration through
`TestServer::recv`, whose per-frame wait is `recv_timeout` = 10 s
(`crates/test-support/src/stdio.rs:279`). A server alive but silent for longer
than that window — for example a commit run still in flight, whose last
observed notification is `Committing…` — panicked at the receive instead of
waiting out the pump's own bound. Logs `rust.xHazaP`, `rust.jMv2aw` and
`rust.IkUazv` show `no response from server within 10s` with
`window/showMessage "Committing…"` and a running `$/progress` begin frame as
the last notifications; the same test passes in isolation (`rust.zk5B0l`). The
class is a harness synchronization gap, not a server behavior change.

## Hardening (this change)

- `crates/test-support/src/client_pump.rs`: `until` now polls
  `TestServer::try_recv_within` for the frames it routes, against the same
  15 s overall deadline. `try_recv_within` treats silence as benign while still
  panicking on framing errors or a closed stream (stdio.rs:407-422), so a slow
  but live server no longer trips the per-frame bound. Frames still go through
  the full pump routing (`step` now delegates to a shared `route` body), so
  rich render acks/resyncs, cancel-on-edit, prompts and notifications are
  unchanged.
- `step` keeps the direct single-frame `recv` bound for callers that want it.

## Bounds unchanged (no lengthening)

- `TestServer::recv_timeout` default is still 10 s (stdio.rs:279); the diff does
  not touch it.
- `ClientPump::until` still uses `Duration::from_secs(15)`; the diff only
  replaces the deadline comparison with the remaining-duration slice.
- Timeout diagnostics still report the last sent frame and the bounded stderr
  tail via `until_timeout_message` (client_pump.rs:336-353).

## Test

`client_pump::tests::until_survives_frame_gap_longer_than_recv_timeout` spawns
a child that emits one valid frame after `sleep 1` with `recv_timeout` set to
50 ms. On the old single-`recv` path it fails with
`no response from server within 50ms` at `client_pump.rs:199` (red run log
`build/test-logs/rust.GFek8r`). With this change the same test passes:
`make test-rust FILTER="-p magit-lsp-test-support --lib"` → `ok: rust`
(`build/test-logs/rust.btvz7d`).

## Suite status on this host

- `make test-rust` (full Rust suite) → `ok: rust` (`build/test-logs/rust.5CBe2I`),
  zero `no response from server` / `pump condition timed out` lines.
- Full `make test` → Rust, Lua and VSCode green; `ui-test` fails only
  `commit-head-operations` (waiting for `Committed` in the Amend case). This is
  pre-existing on this host and unrelated to this change: the same scenario
  fails in logs written before the change (`ui-test.ZdqOTt` 00:32,
  `ui-test.mqAgXU` 05:23, `ui-test.S5nknt` 10:17) and the change touches only
  Rust test-support files, which the native Neovim client does not load.
