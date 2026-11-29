# Features

The generated [parity reference](parity.md) is the authoritative list of what
is built and what is planned. This page describes how the built parts behave.
Default keys are in [KEYMAPS.md](KEYMAPS.md).

## Status view

A branch header plus `Staged changes`, `Unstaged changes` and `Untracked files`
sections with counts. Each file expands into its hunks and diff lines, and a
clean tree reads `Working tree clean`. The buffer is colourised (sections, file
statuses, `+`/`-` lines), and sections and files fold. Navigation targets
(sections, files, hunks) come from the server, so jumping between them works
the same in every client.

## Staging and discard

Stage or unstage a whole file, a whole hunk, or a selected range of lines.
Discard works at the same three levels after a destructive confirmation.
Discarded content is not saved to a private ref; commit or stash anything you
may want back.

## Menus

Menus are rendered by the server. `c` from status opens the commit menu:
switches (`-a`), options (`=A`) and actions (`c`) are handled by the server, and
the argument preview (`git commit --all`) updates as switches change.
`Escape`, `ctrl+c` or `q` closes a menu; `ctrl+s` / `ctrl+r` save or reset the
current arguments. Every action that is not built yet is listed as `Planned`
and reports its roadmap item when pressed.

The branch, tag, remote and reset menus have supported subsets, listed in
[KEYMAPS.md §5.4](KEYMAPS.md#54-menu-scopes-menu): branch create, rename,
configure, delete, describe, reset and spin off/out; tag create and delete;
remote add, rename, configure, remove and prune; and mixed, soft, hard and keep
resets (hard reset asks first when the working tree is dirty).

## Commit

`c c` with a staged change starts `git commit` and opens the message through
the [editor bridge](ARCHITECTURE.md#310-editor-bridge-open-gits-editor-inside-the-users-editor).
Saving checkpoints the draft; finishing or closing the buffer submits it, and
the abort key cancels. The server keeps up to 50 submitted messages (1 MiB) per
repository in memory, including failed commits. Credential prompts from Git
(SSH passphrases, HTTPS tokens) go through the same bridge.

## Log

`l l` opens the current-branch log. It uses the editor's own navigation and
search and loads older commits with `+`. The log menu filters by author, date,
message, changed string or path, and toggles graph and ref decorations. `c` in
the log menu opens a select-and-copy picker: `Enter` copies the selected commit
ID, `Escape` or `q` cancels.

## Auto-refresh

A file watcher on the worktree (ignoring noisy `.git` internals) refreshes open
status views when tracked files or the index change, so changes made outside
the editor appear without `g r`. Events are debounced, and while `index.lock`
exists the refresh is deferred and retried.

## Copy and visit

`common.copy-value` (`ctrl+shift+c` in `standard`, `y y` in `vim`) copies the
file path, hunk patch, diff line or section title at point to the system
clipboard. `Enter` opens the real file at the new-side line of the item under
the cursor.

## Text mode

`ctrl+t` turns the view into plain editable text and back. Edits are never sent
to or parsed by the server, and leaving text mode restores the server's text.
In VS Code the virtual status document is read-only, so text mode shows the
server's text but does not allow editing.

## Errors

Common Git failures (rejected pushes, missing files, conflicts) show a
plain-language summary and a hint. Raw Git output stays available as detail
when no specific explanation applies.

## Plain keys

Typing keys directly in the status view, for clients that cannot bind code
actions to keys, is experimental and off by default. See
[PLAIN_KEYS.md](PLAIN_KEYS.md) and the generated
[plain command support](plain-support.md).
