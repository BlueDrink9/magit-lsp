# Open questions

## 9. Open questions

1. **Config editing:** The client should provide a root command for editing its
   config file. The macOS config directory choice is resolved in
   [Architecture §3.18](ARCHITECTURE.md#318-configuration): `dirs` /
   `~/Library/Application Support`. The earlier `~/.config` via `etcetera`
   proposal is superseded; runtime behavior remains unverified.
2. **Escape behavior:** Escape cancels most views. Commit-message and rebase
   buffers may need client-specific exit behavior; retain this caveat.
3. **VSCode menu default:** QuickPick (proposed) vs. text document in a lower
   editor group. Revisit after the Phase 2 spike.
4. **Per-repo config trust:** is `.magit-lsp.toml` worth the risk surface?
   Currently limited to keys and display, behind `trust_repo_config`.
5. **Minimum supported Git version** (decide by running IMM-1 tests on old
   versions).
6. **Full-line background tinting:** wanted; T094 owns the feature.
7. **LSP 3.18 `workspace/textDocumentContent`** adoption when clients support it.
8. **Fold keys in VSCode** for users with customised `editor.toggleFold`:
   the "mirror my shortcuts" command (proposed) vs. any better mechanism found
   during the spike.
9. **Support expectations for external clients' optional effects** (moved from
   the client specification): define them; decide whether any future
   method-level capability discovery is needed (none currently).
10. **Interoperability for indistinguishable close vs teardown** (moved from
   the client specification): document expectations for clients that cannot
   distinguish intentional close from teardown.
11. **Multi-view placement lifecycle guidance** (moved from the client
   specification): decide whether it needs stronger client lifecycle guidance.
   These are not current negotiation mechanisms.
12. **Rich position and width units** (T124 research): the display units of `view/resize` cols/rows and of the cursor column in `view/key` and `view/invoke`, how wide characters count, and line-ending and trailing-newline handling in render text. Zero-based line/column, the 80-by-24 default viewport and newline-joined render lines are specified; the rest is unverified.
13. **Several clients on one repository** (T124 research): how simultaneous rich clients on one repository share or isolate sessions, locks and publications. One session per repository root and view-identity routing are specified.
14. **Minimal status-and-stage-only rich allowlist** (T124 research): the exact command set. The per-command required-effects mechanism is implemented but the minimal set is not fixed.
15. **Crash and restart behavior** (T124 research): what survives a server crash, stale views after a restart, resync after reconnect, and pending prompts across either. Clean shutdown, disconnect release, `view/resync` and stale-version refusal are specified.
16. **Version compatibility promise** (T124 research): what bumps `protocolVersion`, and what compatibility the Apache-2.0 protocol grant promises beyond the license text. Strict v1 negotiation and the separate package-version warning are specified.
17. **Conformance against an external client** (T124 research): whether the example replay or the UI scenario suite can run against a third-party client rather than the bundled clients and the real binary.
