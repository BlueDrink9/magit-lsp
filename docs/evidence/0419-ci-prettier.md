# 04:19Z CI failures — Prettier launcher (Part 1)

The schema formatter now launches `prettier.cmd` on Windows, because Rust's
`Command::new` does not apply Windows `PATHEXT` lookup to non-`.exe` programs.
Other platforms still launch `prettier`. The existing stdin pipeline, explicit
`.prettierrc.json` config and `--stdin-filepath` are unchanged.

Local verification: `make test-rust FILTER="--test schema"` exited 0
(`ok: rust`; log `build/test-logs/rust.4EdWf8`). No generated files changed.

The Rust `Command::new` platform contract is documented at
<https://doc.rust-lang.org/std/process/struct.Command.html#method.new>; on
Windows, non-`.exe` programs need their extension. The CI workflow's
`prettier --version` PowerShell invocation does not exercise this Rust launcher.
Hosted Windows and macOS proof is deferred to the next hosted run; it is not
claimed here.
