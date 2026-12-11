# Test-oracle smell sweep (base `a0bd8ee` + later fixes, assessed at `c0f3754`)

Ad hoc assessment only: survey Rust tests, UI scenarios and schema checks for
oracles that assert incidentals instead of contracts. No production edits. The
six incident families named in the ticket were all repaired by later test-only
fixes before this sweep; each is recorded below as already-addressed, not
re-litigated. No new verified defect was found in the bounded first area
(`tests/server_async/repository.rs`), so per the ticket no test edit was made
and no follow-up tickets were created (none verified).

## Searched paths and patterns

- `tests/server_async/repository.rs` (full read, ~2900 lines): `rg -n
  "invocation_count|to_string_lossy|sleep|recv_timeout|Duration::from|len\(\) ==
  |== 0|contains\("`; `rg -n "strip_verbatim|canonical"`.
- Wider Rust: `rg -n "invocation_count|notifications\.len\(\)|stderr.*len|
  process_log.*len|== 0" tests/*.rs tests/server_async/*.rs`; sleeps/retries
  across `tests/*.rs tests/server_async/*.rs`.
- Schema: `rg -n "assert" tests/schema.rs`.
- UI scenarios: transient-assertion scan (`expect screen|wait text|expect
  style`); targeted read of `plain-keys-destructive.scn`,
  `status-basics.scn`.
- Premise checker: `scripts/check_test_premises.py` (Windows-portability and
  UI-mutation-before-settle rules).

Unreviewed coverage: non-`repository.rs` files under `tests/server_async/`
(`rich.rs` helpers only, skimmed), `tests/ui/scenarios/` beyond the two named
files (pattern scan only), and `crates/` test-support premises (checker-trusted).

## Triage: recent-flaker neighbors first

1. **Canonical paths — ADDRESSED.** `view_open_without_repo_path_refuses_
   ambiguous_workspaces` now asserts the refusal names
   `magit_lsp::path::canonical` display strings (`repository.rs:675-681`,
   fix `969c86a`). Remaining `to_string_lossy()` uses in `repository.rs`
   feed only `status_uri()` (server-owned URI encoder), never string
   comparison — VERIFIED, retain.
2. **Durable refusal/messages — ADDRESSED.** `plain-keys-destructive.scn:23-24`
   waits on durable `authoritative_match` / `destructive_refused` state, not
   the transient screen (fix `03e0725`). `status-basics.scn` gained a
   post-stage content barrier (fix `d375489`). VERIFIED, retain.
3. **Release/debug timing and owned counts — ADDRESSED.** Killed-child test
   keeps prompt-failure plus pid-paired spawn/reap and follow-up usability
   assertions, no absolute `invocation_count() == 0` (fix `6f14289`).
   `tests/process_log.rs:22-118` captures record IDs, injects deterministic
   unrelated noise, and scopes exact token assertions to owned ranges (fix
   `5f00d1d`). VERIFIED, retain.
4. **Platform bridge — ADDRESSED.** `plain_harness` rebase gates assert the
   Windows editor-bridge refusal on non-Unix and keep Unix oracles (fix
   `8e10532`); `strip_verbatim` normalizes canonical comparisons
   (`src/path.rs:52-80`); premise checker rule 2 guards fixture names. The
   `repository.rs` loading-text assertion (`:1180-1187`) and menu snapshots
   (`menu-140.txt`/`menu-60.txt`) assert exact wire/rendered-text contracts —
   exactness is the contract here, not a smell — VERIFIED, retain.

## Wider sweep: candidates found, none verified

- `tests/status_render.rs:474-508,559-572,676-712` — `diff_invocation_count`
  before/after deltas (`before`, `before + 1`) scoped to one fixture file.
  Incidental dependency: none global; the delta asserts the documented
  render-caching contract (closed render fetches nothing; section open fetches
  once; later renders reuse). INFERRED retain — owned-delta, not global count.
- `tests/plain_harness.rs:1774-1800` — `chaos`/`gate.invocation_count()`
  equals 1/2 against test-owned seeded gates. Contract: the gate's own
  generation accounting, causal by construction. INFERRED retain.
- `tests/plain_harness.rs:2232` — `notifications.len()` used only as a skip
  baseline before searching later messages for the durable refusal. This is
  the ownership-scoping precedent, not an absolute-count oracle. VERIFIED
  retain.
- `tests/server_async/repository.rs:286` (`sleep 50ms` split-write pacing),
  `:346,:428` (3s bounded `recv_timeout` while a `GatedGit` gate is provably
  closed), `:2317,:2775-2801` (deadline-bounded 20ms polls with failure
  asserts). Each wait is bounded and paired with a causal gate or deadline
  assertion — no `retries`, no lengthened timeouts as fix. INFERRED retain.
- `tests/schema.rs` — exact `assert_eq!` on generated schema titles, variants
  and property sets. Contract source is the generator output itself; exact
  wire/schema values must not be classified as smells for being exact.
  VERIFIED retain.
- `tests/ui/scenarios/*.scn` (pattern scan) — no remaining transient-screen
  refusal/content assertions found beyond the two already-fixed files.
  INFERRED, no finding; full scenario review is unreviewed coverage (deferred).

## Disposition

- A1 inventory: done above. A2: no defect proven in
  `tests/server_async/repository.rs` — no test edit made, per the ticket.
- A3: no verified UI/schema/other-Rust/artifact-only defect — no follow-up
  tickets created.
- Limits: Linux results only; Windows/macOS and release-artifact behavior are
  CI-covered, not claimed here.
