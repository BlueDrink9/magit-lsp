# Formatting

`make format-check` checks owned working-tree changes without requiring staging.
`make format` formats those files in place. Both cover changed staged, unstaged
and untracked nonignored sources; ignored files are excluded. Legacy formatting
is checked only when a maintained source file changes, so these commands do not
normalize the whole repository.

Install the formatter tools. Rustfmt and StyLua come from the locked development
environment and are resolved from `PATH`; CI runs the format job inside that same
flake shell (`nix develop --no-update-lock-file -c ...`), so the formatter
versions come from `flake.lock` rather than an ad hoc install. The repository
hook is optional:

```sh
nix develop
```

Install the locked JavaScript/TypeScript formatter:

```sh
npm ci --prefix clients/vscode
```

Opt in to the repository hook, or remove it later:

```sh
make hooks-install
make hooks-remove
```

`hooks-install` also activates `.githooks/post-checkout`, which copies the
paths listed in the repo root's `.worktreeinclude` (one path per line, `#`
comments allowed) from the main worktree into every newly created
`git worktree add` checkout. Those paths are normally git-ignored (e.g.
`.opencode`), so keep `.worktreeinclude` in `.git/info/exclude` unless all
clones should share it.

Check or format working-tree sources:

```sh
make format-check
make format
```

After `make format`, review and stage the intended changes again. Formatting
never changes the index, so partial staging remains intact; formatted worktree
content may differ from staged blobs until re-staged.

## Full tracked sweep

Whole-repository formatting is explicit opt-in and runs one formatter at a time.
The sweep selects every tracked regular file the dispatcher owns and skips
`vendor/`, `generated/`, `fixtures/`, `node_modules/` and `target/` trees, text
fixtures and untracked files.

Generated client references (`clients/neovim/lua/magit-lsp/types.lua`,
`clients/neovim/lua/magit-lsp/shared.lua`, `clients/vscode/types/protocol.d.ts` and
`clients/vscode/types/shared-lists.js`) stay eligible in every source-formatting
mode and in the hook. `scripts/generate_schema.rs` owns their bytes:
generation requires StyLua 2.6.0 on `PATH` (native installs:
`cargo install stylua --version 2.6.0 --locked --features lua54,luajit,luau`,
matching the locked Nix syntax feature set) and the locked Prettier from
`make vscode-deps`, and the generator formats each file at creation through its
owning formatter before comparing or writing, so `make schema-check` compares
formatter-canonical output with them exactly. Handwritten Lua,
TypeScript and JavaScript files in the same directories stay eligible, and the
generated references remain covered by schema freshness, linting and type
checking. Correct staleness by regenerating through the schema target; never
hand-edit these files or suppress the freshness check.

```sh
make format-all-list                         # exact tracked files and counts
make format-all-check FORMATTER=rustfmt      # fail-capable full check
make format-all FORMATTER=rustfmt            # rewrite clean working copies
```

`FORMATTER` is `rustfmt`, `stylua` or `prettier`. At this commit, the sweep
covers 177 Rust, 36 Lua and 53
JavaScript/TypeScript files; run `make format-all-list` for the exact current
list. `format-all` refuses to run
when any selected file differs from the index, so it never overwrites unrelated
work; revert only its own output with `git checkout -- <paths>` if needed, then
stage the exact selected paths with `git add -- <paths>`.

Rust formatting is not `cargo fmt --all`: the dispatcher runs `rustfmt` on the
selected inputs with `skip_children=true`, so a sweep stays inside the eligible
set. Prettier is the locked `clients/vscode/node_modules/.bin/prettier` tool.

The pre-commit hook formats staged content through the same dispatcher. It
updates only eligible staged blobs, then brings each eligible staged path's
working copy to formatted form. A working file that still holds exactly what was
staged receives the formatted staged bytes, so a staged-only change leaves no
formatting diff behind. A working file with unstaged or partially staged edits
keeps every byte of its own content and is formatted in place through an isolated
formatter run limited to that file; the hook never copies staged content over
those edits. A staged blob that needed no fix still gets its divergent working
copy formatted. A file the hook cannot write, or a formatter failure, is reported
as a readable per-file note without failing the commit. For a format-only sweep
commit, opt in to a completeness guard:

```sh
MAGIT_FORMAT_SWEEP=rustfmt git commit ...
```

That fixes staged content first, then fails the commit unless every tracked file
owned by that formatter is formatted in the index. Without the variable the hook
behaves exactly as before. Run `make hooks-run` to invoke the actual hook; CI
checks committed changed paths/check-only through the same runner and cannot
write.
