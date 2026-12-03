# Render budgets: measured full-render timings and size limits

> Historical evidence only. Linux-only measurements; macOS and Windows remain
> unmeasured. Timing numbers are informational and are never asserted by a test.
> No-vision evidence policy: [AGENTS.md](../../AGENTS.md#working-conventions).

Base commit: `127faad` (T095, queue line [`TASKS.md:2237`](../../TASKS.md)). Scope:
`tests/render_budgets.rs` and this document only; no render code, limit value or
config default changed.

## Problem

`docs/ARCHITECTURE.md` §3.3 describes a full server-side re-render diffed into
line-range edits, with dirty-subtree (node-level) rendering deferred "[u]ntil
profiling justifies it"
([`docs/ARCHITECTURE.md:119`](../ARCHITECTURE.md#33-rendering-and-incremental-updates-how-magit-does-it)).
T095 must measure the current full render and inventory the size limits so the
T096 gate can be judged from evidence rather than intuition.

## Method

- **What is timed:** one full status-tree build through
  `status_view::build_with_limit` (`src/status_view.rs:1500`) at the resolved
  default section cap. This is the render cost the session pays per full
  re-render; it excludes Git status acquisition, the line-range diff and LSP
  transport.
- **Fixture:** a synthetic `git::Status` with `N` untracked files and no hunks,
  rendered with `Visibility::new()` (every section expanded). One untracked row
  is exactly one rendered line, so the section body is exactly `N` lines.
- **Cap:** `Config::default().plain.max_section_lines` (`src/config.rs:399`),
  asserted as `400` in the test.
- **Sampling:** five timed builds per size, median reported. Each run is an
  in-process `Instant` bracket; the first build warms pages.
- **Above-cap behavior:** the renderer builds the full tree once to measure each
  section, then rebuilds the tree with overflow summaries
  (`src/status_view.rs:1523-1544`). Timings for `N > 400` therefore include the
  discarded full build plus the summarised rebuild, which is what production
  pays today.
- **Environment:** Linux 7.3.6-200.fc44.x86_64 (x86_64), 8 CPUs, `rustc 1.99.1`
  (58cf8f9c3 2026-10-13), debug test binary (`cargo test`), single-threaded test
  harness, otherwise idle machine.
- **Reproduce:** `make test-rust FILTER="--test render_budgets"`. The test
  `full_render_timings_across_graded_fixture_sizes` prints samples and medians
  (use `RUST_TEST_NOCAPTURE=1` for the make digest to show them).

## Measured timings

| Untracked rows (= section body lines) | Cap | Median full-tree render | Sample range |
| ---: | ---: | ---: | ---: |
| 400 (at the cap) | 400 | 1.66 ms | 1.54–2.16 ms |
| 800 | 400 | 5.79 ms | 5.72–6.66 ms |
| 1600 | 400 | 20.28 ms | 20.11–21.53 ms |

Cost grows roughly linearly with total rows, not with rendered rows: the cap
limits what is published and diffed, not what the server builds. At 1600 rows
(4× the cap) a full render is still ~20 ms in a debug build, so a single status
re-render stays well inside interactive latency on this machine.

## Limit inventory

| Limit | Value | Where | Effect |
| --- | ---: | --- | --- |
| `plain.max_section_lines` | 400 (default) | default `src/config.rs:399`; config validation `src/config.rs:999-1007` and `src/config.rs:1382-1402` | Bounds one rendered section body. |
| ↑ plumbing | — | `src/server/plain.rs:112-118` → `src/session.rs:1546-1547` → `src/status_view.rs:1226-1227` | Applies the configured cap to the status view before its first render. |
| ↑ rendering | — | `src/status_view.rs:1523-1544` (full build, overflow map, summarised rebuild); overflow row `src/status_view.rs:1774-1785` | A body over the cap renders `"<N> more lines: expand"` instead of its rows; sections the user explicitly expanded are exempt (`src/status_view.rs:1532-1534`). |
| `UNPUSHED_VISIBLE` | 20 | `src/status_view.rs:232`; applied `src/status_view.rs:2031-2047`; lazy `More` group `src/status_view.rs:2049-2089` | Newest 20 unpushed commits render directly; older ones fold behind `More (<n>)`. |
| `RECENT_LIMIT` | 10 | `src/git.rs:1896`; applied `src/git.rs:1939-1943` | Recent-commits section lists at most 10 rows. |
| `PUSHED_LIMIT` | 20 | `src/git.rs:1899`; applied `src/git.rs:1923-1927` | Pushed-commits read returns at most 20 rows. |
| `UNPULLED_LIMIT` | 20 | `src/git.rs:1902`; applied `src/git.rs:1929-1933` | Unpulled-commits read returns at most 20 rows. |
| Log page size | 100 (default), +100 per `load_more` | default `src/git.rs:616`; `0`-means-100 `src/git.rs:3053-3057`; growth `src/log_view.rs:194-204`; truncation `src/git.rs:3186-3192` | A log view renders one page, never the whole history; `has_more` drives paging. |
| `pick.max_items` | unset (no cap) by default | `src/config.rs:338`; applied `src/config.rs:715-717`; truncation `src/session.rs:2331-2343`; preference resolution `src/server/view_execution.rs:772-798` | Optional cap on a picker's offered items, global or per client. |
| `runner::owned::OUTPUT_LIMIT` | 4 MiB | `src/runner/owned.rs:9`; flags at `src/runner/owned.rs:86-87` | Bounds captured Git/process output; truncation is reported, never silent. |

Adjacent bounds that limit editor buffers and prompts rather than rendered
document size, listed so the inventory is complete:

| Bound | Value | Where |
| --- | ---: | --- |
| `MAX_DRAFT_BYTES` | 1 MiB | `src/editor/draft.rs:20` |
| `MAX_HISTORY_ENTRIES` | 50 | `src/editor/history.rs:7` |
| `MAX_HISTORY_BYTES` | 1 MiB | `src/editor/history.rs:9` |
| Lint `SUMMARY_LIMIT` / `BODY_LIMIT` | 50 / 72 | `src/editor/lint.rs:9-11` |
| Prompt `MAX_FIELD_BYTES` | 4096 | `src/presentation/prompt.rs:18` |

## T096 gate verdict

**Profiling does not justify node-level incremental rendering yet.** A full
status-tree render at four times the default section cap is ~20 ms in a debug
build, and the existing full render plus line-range diff already keeps collapsed
bodies lazy (`docs/ARCHITECTURE.md:125-126`). No measured size shows a render
cost that would threaten interactive latency, so T096 ("Add node-level
incremental rendering only if profiling shows a need",
[`TASKS_PART_SEVEN.md:850`](../../TASKS_PART_SEVEN.md)) stays deferred: the
evidence agrees with §3.3's "deferred until profiling justifies it" and does not
justify it. Revisit if a fixture demonstrates a materially slower render or if
the section cap is raised toward the measured full-body sizes.
