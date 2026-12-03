| Magit command | Magit key | magit-lsp command | Status | Menu |
| --- | --- | --- | --- | --- |
| `-` | `-a` | `-` | Implemented | commit |
| `-` | `-e` | `-` | Implemented | commit |
| `-` | `-v` | `-` | Implemented | commit |
| `-` | `-n` | `-` | Implemented | commit |
| `-` | `-R` | `-` | Implemented | commit |
| `-` | `-s` | `-` | Implemented | commit |
| `-` | `=A` | `-` | Implemented | commit |
| `-` | `=D` | `-` | Implemented | commit |
| `-` | `=S` | `-` | Implemented | commit |
| `-` | `=C` | `-` | Implemented | commit |
| `-` | `=c` | `-` | Implemented | commit |
| `magit-commit-create` | `c c` | `commit.create` | Implemented | commit |
| `magit-commit-extend` | `c e` | `commit.extend` | Implemented | commit |
| `magit-commit-amend` | `c a` | `commit.amend` | Implemented | commit |
| `magit-commit-reword` | `c w` | `commit.reword` | Implemented | commit |
| `magit-commit-reshelve` | `c d` | `commit.reshelve` | Planned R-4.1 | commit |
| `magit-commit-fixup` | `c f` | `commit.fixup` | Implemented | commit |
| `magit-commit-squash` | `c s` | `commit.squash` | Implemented | commit |
| `magit-commit-alter` | `c A` | `commit.alter` | Planned R-4.1 | commit |
| `magit-commit-augment` | `c n` | `commit.augment` | Planned R-4.1 | commit |
| `magit-commit-revise` | `c W` | `commit.revise` | Planned R-4.1 | commit |
| `magit-commit-instant-fixup` | `c F` | `commit.instant-fixup` | Implemented | commit |
| `magit-commit-instant-squash` | `c S` | `commit.instant-squash` | Implemented | commit |
| `magit-rebase-reword-commit` | `c R` | `commit.reword-past` | Implemented | commit |
| `magit-commit-autofixup` | `c x` | `commit.autofixup` | Planned R-4.1 | commit |
| `magit-commit-absorb-modules` | `c X` | `commit.absorb-modules` | Planned R-4.1 | commit |
| `magit-commit-absorb` | `c b` | `commit.absorb` | Implemented | commit |
| `-` | `?` | `open.dispatch` | Implemented | commit |
| `-` | `-m` | `-` | Implemented | branch |
| `-` | `-r` | `-` | Implemented | branch |
| `magit-branch.<branch>.description` | `b d` | `branch.configure-description` | Implemented | branch |
| `-` | `b u` | `branch.configure-upstream` | Implemented | branch |
| `-` | `b R` | `branch.configure-rebase` | Implemented | branch |
| `-` | `b p` | `branch.configure-pushremote` | Implemented | branch |
| `magit-update-default-branch` | `b B` | `branch.update-default` | Planned R-6.1 | branch |
| `magit-checkout` | `b b` | `branch.checkout` | Implemented | branch |
| `magit-branch-checkout` | `b l` | `branch.checkout-local` | Implemented | branch |
| `magit-branch-orphan` | `b o` | `branch.orphan` | Planned R-6.1 | branch |
| `magit-checkout-remote-ref` | `b r` | `branch.checkout-remote` | Implemented | branch |
| `magit-branch-and-checkout` | `b c` | `branch.create-and-checkout` | Implemented | branch |
| `magit-branch-spinoff` | `b s` | `branch.spinoff` | Implemented | branch |
| `magit-worktree-checkout` | `b w` | `branch.worktree-checkout` | Planned R-6.1 | branch |
| `magit-branch-create` | `b n` | `branch.create` | Implemented | branch |
| `magit-branch-spinout` | `b S` | `branch.spinout` | Implemented | branch |
| `magit-worktree-branch` | `b W` | `branch.worktree-create` | Planned R-6.1 | branch |
| `magit-branch-configure` | `b C` | `branch.configure` | Implemented | branch |
| `magit-branch-rename` | `b m` | `branch.rename` | Implemented | branch |
| `magit-branch-reset` | `b x` | `branch.reset` | Implemented | branch |
| `magit-branch-delete` | `b k` | `branch.delete` | Implemented | branch |
| `magit-branch-shelve` | `b h` | `branch.shelve` | Planned R-6.1 | branch |
| `magit-branch-unshelve` | `b H` | `branch.unshelve` | Planned R-6.1 | branch |
| `-` | `?` | `open.dispatch` | Implemented | branch |
| `-` | `-p` | `-` | Implemented | fetch |
| `-` | `-t` | `-` | Implemented | fetch |
| `-` | `-u` | `-` | Implemented | fetch |
| `-` | `-F` | `-` | Implemented | fetch |
| `magit-fetch-from-pushremote` | `f p` | `fetch.from-pushremote` | Implemented | fetch |
| `magit-fetch-from-upstream` | `f u` | `fetch.from-upstream` | Implemented | fetch |
| `magit-fetch-other` | `f e` | `fetch.other` | Planned R-6.2 | fetch |
| `magit-fetch-all` | `f a` | `fetch.all` | Implemented | fetch |
| `magit-fetch-branch` | `f o` | `fetch.branch` | Planned R-6.2 | fetch |
| `magit-fetch-refspec` | `f r` | `fetch.refspec` | Planned R-6.2 | fetch |
| `magit-fetch-modules` | `f m` | `fetch.modules` | Planned R-6.2 | fetch |
| `magit-branch-configure` | `f C` | `fetch.configure` | Planned R-6.2 | fetch |
| `-` | `?` | `open.dispatch` | Implemented | fetch |
| `-` | `-f` | `-` | Implemented | pull |
| `-` | `=r` | `-` | Implemented | pull |
| `-` | `-A` | `-` | Implemented | pull |
| `-` | `-F` | `-` | Implemented | pull |
| `magit-pull-from-pushremote` | `F p` | `pull.from-pushremote` | Implemented | pull |
| `magit-pull-from-upstream` | `F u` | `pull.from-upstream` | Implemented | pull |
| `magit-pull-branch` | `F e` | `pull.other` | Implemented | pull |
| `magit-pull-into-upstream` | `F U` | `pull.into-upstream` | Planned R-6.2 | pull |
| `magit-fetch-all-no-prune` | `F f` | `pull.fetch-remotes` | Implemented | pull |
| `magit-fetch-all-prune` | `F F` | `pull.fetch-remotes-prune` | Implemented | pull |
| `-` | `?` | `open.dispatch` | Implemented | pull |
| `-` | `-f` | `-` | Implemented | push |
| `-` | `-F` | `-` | Implemented | push |
| `-` | `-h` | `-` | Implemented | push |
| `-` | `-n` | `-` | Implemented | push |
| `-` | `-u` | `-` | Implemented | push |
| `-` | `-T` | `-` | Implemented | push |
| `-` | `-t` | `-` | Implemented | push |
| `-` | `=o` | `-` | Implemented | push |
| `magit-push-current-to-pushremote` | `P p` | `push.to-pushremote` | Implemented | push |
| `magit-push-current-to-upstream` | `P u` | `push.to-upstream` | Implemented | push |
| `magit-push-current` | `P e` | `push.current` | Planned R-6.2 | push |
| `magit-push-other` | `P o` | `push.other` | Implemented | push |
| `magit-push-refspecs` | `P r` | `push.refspecs` | Planned R-6.2 | push |
| `magit-push-matching` | `P m` | `push.matching` | Planned R-6.2 | push |
| `magit-push-tag` | `P T` | `push.tag` | Planned R-6.2 | push |
| `magit-push-tags` | `P t` | `push.tags` | Planned R-6.2 | push |
| `magit-push-notes-ref` | `P n` | `push.notes-ref` | Planned R-6.2 | push |
| `magit-branch-configure` | `P C` | `push.configure` | Planned R-6.2 | push |
| `-` | `?` | `open.dispatch` | Implemented | push |
| `-` | `-f` | `-` | Implemented | merge |
| `-` | `-n` | `-` | Implemented | merge |
| `-` | `=s` | `-` | Implemented | merge |
| `-` | `=X` | `-` | Implemented | merge |
| `-` | `-b` | `-` | Implemented | merge |
| `-` | `-w` | `-` | Implemented | merge |
| `-` | `=a` | `-` | Implemented | merge |
| `-` | `-S` | `-` | Implemented | merge |
| `-` | `-s` | `-` | Implemented | merge |
| `magit-merge-plain` | `m m` | `merge.plain` | Implemented | merge |
| `magit-merge-editmsg` | `m e` | `merge.editmsg` | Planned R-7.1 | merge |
| `magit-merge-nocommit` | `m n` | `merge.nocommit` | Planned R-7.1 | merge |
| `magit-merge-absorb` | `m a` | `merge.absorb` | Planned R-7.1 | merge |
| `magit-merge-preview` | `m p` | `merge.preview` | Planned R-7.1 | merge |
| `magit-merge-squash` | `m s` | `merge.squash` | Planned R-7.1 | merge |
| `magit-merge-dissolve` | `m d` | `merge.dissolve` | Planned R-7.1 | merge |
| `magit-merge-abort` | `m A` | `merge.abort` | Implemented | merge |
| `magit-git-mergetool` | `m t` | `merge.mergetool` | Implemented | merge |
| `-` | `?` | `open.dispatch` | Implemented | merge |
| `-` | `r` | `notes.read` | Implemented | notes |
| `-` | `a` | `notes.add` | Implemented | notes |
| `magit-notes-edit` | `e` | `notes.edit` | Implemented | notes |
| `magit-notes-remove` | `k` | `notes.remove` | Implemented | notes |
| `-` | `?` | `open.dispatch` | Implemented | notes |
| `-` | `-k` | `-` | Implemented | rebase |
| `-` | `-p` | `-` | Implemented | rebase |
| `-` | `-r` | `-` | Implemented | rebase |
| `-` | `-u` | `-` | Implemented | rebase |
| `-` | `=s` | `-` | Implemented | rebase |
| `-` | `=X` | `-` | Implemented | rebase |
| `-` | `=a` | `-` | Implemented | rebase |
| `-` | `-f` | `-` | Implemented | rebase |
| `-` | `-d` | `-` | Implemented | rebase |
| `-` | `-t` | `-` | Implemented | rebase |
| `-` | `-A` | `-` | Implemented | rebase |
| `-` | `-S` | `-` | Implemented | rebase |
| `-` | `-i` | `-` | Implemented | rebase |
| `-` | `-h` | `-` | Implemented | rebase |
| `-` | `=x` | `-` | Implemented | rebase |
| `-` | `-g` | `-` | Implemented | rebase |
| `-` | `-s` | `-` | Implemented | rebase |
| `magit-rebase-onto-pushremote` | `r p` | `rebase.onto-pushremote` | Planned R-7.3 | rebase |
| `magit-rebase-onto-upstream` | `r u` | `rebase.onto-upstream` | Planned R-7.3 | rebase |
| `magit-rebase-branch` | `r e` | `rebase.elsewhere` | Planned R-7.3 | rebase |
| `magit-rebase-interactive` | `r i` | `rebase.interactive` | Implemented | rebase |
| `magit-rebase-subset` | `r s` | `rebase.subset` | Planned R-7.3 | rebase |
| `magit-rebase-edit-commit` | `r m` | `rebase.edit-commit` | Planned R-7.3 | rebase |
| `magit-rebase-reword-commit` | `r w` | `rebase.reword-commit` | Planned R-7.3 | rebase |
| `magit-rebase-remove-commit` | `r k` | `rebase.remove-commit` | Planned R-7.3 | rebase |
| `magit-rebase-autosquash` | `r f` | `rebase.autosquash` | Planned R-7.3 | rebase |
| `magit-reshelve-since` | `r t` | `rebase.change-dates` | Planned R-7.3 | rebase |
| `magit-rebase-edit-todo` | `r T` | `rebase.edit-todo` | Implemented | rebase |
| `magit-rebase-continue` | `r r` | `rebase.continue` | Implemented | rebase |
| `magit-rebase-skip` | `r K` | `rebase.skip` | Implemented | rebase |
| `magit-rebase-abort` | `r a` | `rebase.abort` | Implemented | rebase |
| `-` | `?` | `open.dispatch` | Implemented | rebase |
| `-` | `-u` | `-` | Implemented | stash |
| `-` | `-a` | `-` | Implemented | stash |
| `magit-stash-both` | `z z` | `stash.both` | Planned R-6.5 | stash |
| `magit-stash-index` | `z i` | `stash.index` | Planned R-6.5 | stash |
| `magit-stash-worktree` | `z w` | `stash.worktree` | Planned R-6.5 | stash |
| `magit-stash-keep-index` | `z x` | `stash.keep-index` | Planned R-6.5 | stash |
| `magit-stash-push` | `z P` | `stash.push` | Planned R-6.5 | stash |
| `magit-snapshot-both` | `z Z` | `stash.snapshot-both` | Planned R-6.5 | stash |
| `magit-snapshot-index` | `z I` | `stash.snapshot-index` | Planned R-6.5 | stash |
| `magit-snapshot-worktree` | `z W` | `stash.snapshot-worktree` | Planned R-6.5 | stash |
| `magit-wip-commit` | `z r` | `stash.wip-commit` | Planned R-6.5 | stash |
| `magit-stash-apply` | `z a` | `stash.apply` | Implemented | stash |
| `magit-stash-pop` | `z p` | `stash.pop` | Implemented | stash |
| `magit-stash-drop` | `z k` | `stash.drop` | Implemented | stash |
| `magit-stash-list` | `z l` | `stash.list` | Implemented | stash |
| `magit-stash-show` | `z v` | `stash.show` | Implemented | stash |
| `magit-stash-branch` | `z b` | `stash.branch` | Implemented | stash |
| `magit-stash-branch-here` | `z B` | `stash.branch-here` | Planned R-6.5 | stash |
| `magit-stash-format-patch` | `z f` | `stash.format-patch` | Planned R-6.5 | stash |
| `-` | `?` | `open.dispatch` | Implemented | stash |
| `-` | `-f` | `-` | Implemented | tag |
| `-` | `-e` | `-` | Implemented | tag |
| `-` | `-a` | `-` | Implemented | tag |
| `-` | `-s` | `-` | Implemented | tag |
| `-` | `=u` | `-` | Implemented | tag |
| `magit-tag-create` | `t t` | `tag.create` | Implemented | tag |
| `magit-tag-release` | `t r` | `tag.release` | Planned R-6.3 | tag |
| `magit-tag-delete` | `t k` | `tag.delete` | Implemented | tag |
| `magit-tag-prune` | `t p` | `tag.prune` | Planned R-6.3 | tag |
| `-` | `?` | `open.dispatch` | Implemented | tag |
| `magit-branch-reset` | `X b` | `reset.branch` | Implemented | reset |
| `magit-file-checkout` | `X f` | `reset.file` | Planned R-6.3 | reset |
| `magit-reset-mixed` | `X m` | `reset.mixed` | Implemented | reset |
| `magit-reset-soft` | `X s` | `reset.soft` | Implemented | reset |
| `magit-reset-hard` | `X h` | `reset.hard` | Implemented | reset |
| `magit-reset-keep` | `X k` | `reset.keep` | Implemented | reset |
| `magit-reset-index` | `X i` | `reset.index` | Planned R-6.3 | reset |
| `magit-reset-worktree` | `X w` | `reset.worktree` | Planned R-6.3 | reset |
| `-` | `?` | `open.dispatch` | Implemented | reset |
| `-` | `=m` | `-` | Implemented | cherry-pick |
| `-` | `=s` | `-` | Implemented | cherry-pick |
| `-` | `-F` | `-` | Implemented | cherry-pick |
| `-` | `-x` | `-` | Implemented | cherry-pick |
| `-` | `-e` | `-` | Implemented | cherry-pick |
| `-` | `-g` | `-` | Implemented | cherry-pick |
| `-` | `-s` | `-` | Implemented | cherry-pick |
| `magit-cherry-copy` | `A A` | `cherry-pick.pick` | Planned R-7.2 | cherry-pick |
| `magit-cherry-apply` | `A a` | `cherry-pick.apply` | Planned R-7.2 | cherry-pick |
| `magit-cherry-harvest` | `A h` | `cherry-pick.harvest` | Planned R-7.2 | cherry-pick |
| `magit-merge-squash` | `A m` | `cherry-pick.squash` | Planned R-7.2 | cherry-pick |
| `magit-cherry-donate` | `A d` | `cherry-pick.donate` | Planned R-7.2 | cherry-pick |
| `magit-cherry-spinout` | `A n` | `cherry-pick.spinout` | Planned R-7.2 | cherry-pick |
| `magit-cherry-spinoff` | `A s` | `cherry-pick.spinoff` | Planned R-7.2 | cherry-pick |
| `-` | `?` | `open.dispatch` | Implemented | cherry-pick |
| `-` | `=m` | `-` | Implemented | revert |
| `-` | `-e` | `-` | Implemented | revert |
| `-` | `-E` | `-` | Implemented | revert |
| `-` | `=s` | `-` | Implemented | revert |
| `-` | `-g` | `-` | Implemented | revert |
| `-` | `-s` | `-` | Implemented | revert |
| `magit-revert-and-commit` | `V V` | `revert.commit` | Planned R-7.2 | revert |
| `magit-revert-no-commit` | `V v` | `revert.changes` | Planned R-7.2 | revert |
| `-` | `?` | `open.dispatch` | Implemented | revert |
| `-` | `-n` | `-` | Implemented | bisect |
| `-` | `-p` | `-` | Implemented | bisect |
| `-` | `=o` | `-` | Implemented | bisect |
| `-` | `=n` | `-` | Implemented | bisect |
| `magit-bisect-start` | `B B` | `bisect.start` | Planned R-8.2 | bisect |
| `magit-bisect-run` | `B s` | `bisect.run` | Planned R-8.2 | bisect |
| `magit-bisect-good` | `B g` | `bisect.good` | Planned R-8.2 | bisect |
| `magit-bisect-mark` | `B m` | `bisect.mark` | Planned R-8.2 | bisect |
| `magit-bisect-skip` | `B k` | `bisect.skip` | Planned R-8.2 | bisect |
| `magit-bisect-reset` | `B r` | `bisect.reset` | Planned R-8.2 | bisect |
| `-` | `?` | `open.dispatch` | Implemented | bisect |
| `-` | `-f` | `-` | Implemented | remote |
| `-` | `=u` | `-` | Implemented | remote |
| `-` | `=U` | `-` | Implemented | remote |
| `-` | `=s` | `-` | Implemented | remote |
| `-` | `=S` | `-` | Implemented | remote |
| `-` | `=O` | `-` | Implemented | remote |
| `-` | `=h` | `-` | Implemented | remote |
| `magit-remote-add` | `M a` | `remote.add` | Implemented | remote |
| `magit-remote-rename` | `M r` | `remote.rename` | Implemented | remote |
| `magit-remote-remove` | `M k` | `remote.remove` | Implemented | remote |
| `magit-remote-configure` | `M C` | `remote.configure` | Implemented | remote |
| `magit-remote-prune` | `M p` | `remote.prune` | Implemented | remote |
| `magit-remote-prune-refspecs` | `M P` | `remote.prune-refspecs` | Planned R-6.3 | remote |
| `magit-remote-unshallow` | `M z` | `remote.unshallow` | Planned R-6.3 | remote |
| `magit-update-default-branch` | `M d u` | `remote.update-default` | Planned R-6.3 | remote |
| `-` | `?` | `open.dispatch` | Implemented | remote |
| `-` | `-f` | `-` | Implemented | submodule |
| `-` | `-r` | `-` | Implemented | submodule |
| `-` | `-N` | `-` | Implemented | submodule |
| `-` | `-C` | `-` | Implemented | submodule |
| `-` | `-R` | `-` | Implemented | submodule |
| `-` | `-M` | `-` | Implemented | submodule |
| `-` | `-U` | `-` | Implemented | submodule |
| `magit-submodule-add` | `o a` | `submodule.add` | Implemented | submodule |
| `magit-submodule-register` | `o r` | `submodule.register` | Implemented | submodule |
| `magit-submodule-populate` | `o p` | `submodule.populate` | Implemented | submodule |
| `magit-submodule-update` | `o u` | `submodule.update` | Implemented | submodule |
| `magit-submodule-synchronize` | `o s` | `submodule.synchronize` | Implemented | submodule |
| `magit-submodule-unpopulate` | `o d` | `submodule.unpopulate` | Implemented | submodule |
| `magit-submodule-remove` | `o k` | `submodule.remove` | Implemented | submodule |
| `magit-list-submodules` | `o l` | `submodule.list` | Implemented | submodule |
| `magit-fetch-modules` | `o f` | `submodule.fetch` | Implemented | submodule |
| `-` | `?` | `open.dispatch` | Implemented | submodule |
| `magit-worktree-checkout` | `Z b` | `worktree.checkout` | Planned R-8.2 | worktree |
| `magit-worktree-branch` | `Z c` | `worktree.create` | Planned R-8.2 | worktree |
| `magit-worktree-move` | `Z m` | `worktree.move` | Planned R-8.2 | worktree |
| `magit-worktree-delete` | `Z k` | `worktree.delete` | Planned R-8.2 | worktree |
| `magit-worktree-status` | `Z g` | `worktree.visit` | Planned R-8.2 | worktree |
| `-` | `?` | `open.dispatch` | Implemented | worktree |
| `magit-gitignore-in-topdir` | `i t` | `ignore.topdir` | Implemented | ignore |
| `magit-gitignore-in-subdir` | `i s` | `ignore.subdir` | Implemented | ignore |
| `magit-gitignore-in-gitdir` | `i p` | `ignore.gitdir` | Implemented | ignore |
| `magit-gitignore-on-system` | `i g` | `ignore.system` | Implemented | ignore |
| `magit-skip-worktree` | `i w` | `ignore.skip-worktree` | Implemented | ignore |
| `magit-no-skip-worktree` | `i W` | `ignore.no-skip-worktree` | Implemented | ignore |
| `magit-assume-unchanged` | `i u` | `ignore.assume-unchanged` | Implemented | ignore |
| `magit-no-assume-unchanged` | `i U` | `ignore.no-assume-unchanged` | Implemented | ignore |
| `-` | `?` | `open.dispatch` | Implemented | ignore |
| `-` | `=n` | `-` | Implemented | log |
| `-` | `=a` | `-` | Implemented | log |
| `-` | `=s` | `-` | Implemented | log |
| `-` | `=u` | `-` | Implemented | log |
| `-` | `=g` | `-` | Implemented | log |
| `-` | `=S` | `-` | Implemented | log |
| `-` | `=G` | `-` | Implemented | log |
| `-` | `=f` | `-` | Implemented | log |
| `-` | `-i` | `-` | Implemented | log |
| `-` | `-I` | `-` | Implemented | log |
| `-` | `=M` | `-` | Implemented | log |
| `-` | `=m` | `-` | Implemented | log |
| `-` | `=p` | `-` | Implemented | log |
| `-` | `-D` | `-` | Implemented | log |
| `-` | `-f` | `-` | Implemented | log |
| `-` | `-r` | `-` | Implemented | log |
| `-` | `-g` | `-` | Implemented | log |
| `-` | `-c` | `-` | Implemented | log |
| `-` | `-d` | `-` | Implemented | log |
| `-` | `-S` | `-` | Implemented | log |
| `-` | `-h` | `-` | Implemented | log |
| `-` | `-p` | `-` | Implemented | log |
| `-` | `-s` | `-` | Implemented | log |
| `magit-log-current` | `l l` | `log.current` | Implemented | log |
| `magit-log-other` | `l o` | `log.other` | Planned R-5.1 | log |
| `magit-log-head` | `l h` | `log.head` | Planned R-5.1 | log |
| `magit-log-related` | `l u` | `log.related` | Planned R-5.1 | log |
| `magit-log-select` | `l c` | `log.select-and-copy` | Implemented | log |
| `magit-log-branches` | `l L` | `log.local-branches` | Implemented | log |
| `magit-log-all-branches` | `l b` | `log.all-branches` | Implemented | log |
| `magit-log-all` | `l a` | `log.all-references` | Implemented | log |
| `magit-log-reflog` | `l R` | `log.reflog-objects` | Planned R-5.1 | log |
| `magit-log-matching-branches` | `l B` | `log.matching-branches` | Planned R-5.1 | log |
| `magit-log-matching-tags` | `l T` | `log.matching-tags` | Planned R-5.1 | log |
| `magit-log-merged` | `l m` | `log.merged` | Planned R-5.1 | log |
| `magit-reflog-current` | `l r` | `log.reflog-current` | Planned R-5.1 | log |
| `magit-reflog-other` | `l O` | `log.reflog-other` | Planned R-5.1 | log |
| `magit-reflog-head` | `l H` | `log.reflog-head` | Planned R-5.1 | log |
| `magit-wip-log-index` | `l i` | `log.wiplog-index` | Planned R-5.1 | log |
| `magit-wip-log-worktree` | `l w` | `log.wiplog-worktree` | Planned R-5.1 | log |
| `magit-shortlog` | `l s` | `log.shortlog` | Planned R-5.1 | log |
| `-` | `?` | `open.dispatch` | Implemented | log |
| `-` | `-b` | `-` | Implemented | diff |
| `-` | `-w` | `-` | Implemented | diff |
| `-` | `-D` | `-` | Implemented | diff |
| `-` | `-W` | `-` | Implemented | diff |
| `-` | `=a` | `-` | Implemented | diff |
| `-` | `=m` | `-` | Implemented | diff |
| `-` | `-M` | `-` | Implemented | diff |
| `-` | `-C` | `-` | Implemented | diff |
| `-` | `-H` | `-` | Implemented | diff |
| `-` | `-R` | `-` | Implemented | diff |
| `-` | `=c` | `-` | Implemented | diff |
| `-` | `-S` | `-` | Implemented | diff |
| `-` | `-s` | `-` | Implemented | diff |
| `magit-diff-dwim` | `d d` | `diff.dwim` | Planned R-5.2 | diff |
| `magit-diff-range` | `d r` | `diff.range` | Planned R-5.2 | diff |
| `magit-diff-paths` | `d p` | `diff.paths` | Planned R-5.2 | diff |
| `magit-diff-unstaged` | `d u` | `diff.unstaged` | Planned R-5.2 | diff |
| `magit-diff-staged` | `d s` | `diff.staged` | Planned R-5.2 | diff |
| `magit-diff-working-tree` | `d w` | `diff.worktree` | Planned R-5.2 | diff |
| `magit-show-commit` | `d c` | `diff.show-commit` | Planned R-5.2 | diff |
| `magit-stash-show` | `d t` | `diff.show-stash` | Planned R-5.2 | diff |
| `-` | `?` | `open.dispatch` | Implemented | diff |
| `-` | `-3` | `-` | Implemented | patch-apply |
| `-` | `-R` | `-` | Implemented | patch-apply |
| `-` | `=p` | `-` | Implemented | patch-apply |
| `-` | `-c` | `-` | Implemented | patch-apply |
| `-` | `-k` | `-` | Implemented | patch-apply |
| `-` | `-b` | `-` | Implemented | patch-apply |
| `-` | `-d` | `-` | Implemented | patch-apply |
| `-` | `-t` | `-` | Implemented | patch-apply |
| `-` | `-g` | `-` | Implemented | patch-apply |
| `-` | `-s` | `-` | Implemented | patch-apply |
| `magit-am-apply-maildir` | `w m` | `patch.apply-maildir` | Planned R-8.2 | patch-apply |
| `magit-am-apply-patches` | `w w` | `patch.apply-patches` | Planned R-8.2 | patch-apply |
| `magit-patch-apply` | `w a` | `patch.apply-plain` | Implemented | patch-apply |
| `-` | `?` | `open.dispatch` | Implemented | patch-apply |
| `magit-patch-create` | `W c` | `patch.create` | Planned R-8.2 | patch-create |
| `magit-am` | `W w` | `open.patch-apply` | Implemented | patch-create |
| `magit-patch-apply` | `W a` | `patch.apply-plain` | Implemented | patch-create |
| `magit-patch-save` | `W s` | `patch.save` | Planned R-8.2 | patch-create |
| `magit-request-pull` | `W r` | `patch.request-pull` | Planned R-8.2 | patch-create |
| `-` | `?` | `open.dispatch` | Implemented | patch-create |
| `magit-blame` | `b` | `blame.start` | Planned R-8.1 | blame |
| `magit-blame-removal` | `r` | `blame.removal` | Planned R-8.1 | blame |
| `magit-blame-reverse` | `f` | `blame.reverse` | Planned R-8.1 | blame |
| `magit-blame-echo` | `e` | `blame.echo` | Planned R-8.1 | blame |
| `magit-blame-next-chunk` | `n` | `blame.next-chunk` | Planned R-8.1 | blame |
| `magit-blame-next-chunk-same-commit` | `N` | `blame.next-chunk-same-commit` | Planned R-8.1 | blame |
| `magit-blame-previous-chunk` | `p` | `blame.previous-chunk` | Planned R-8.1 | blame |
| `magit-blame-previous-chunk-same-commit` | `P` | `blame.previous-chunk-same-commit` | Planned R-8.1 | blame |
| `magit-blame-cycle-style` | `c` | `blame.cycle-style` | Planned R-8.1 | blame |
| `-` | `?` | `open.dispatch` | Implemented | blame |
| `-` | `-l` | `-` | Implemented | config |
| `-` | `-g` | `-` | Implemented | config |
| `-` | `-f` | `-` | Implemented | config |
| `-` | `=f` | `-` | Implemented | config |
| `-` | `n` | `config.set-user-name` | Implemented | config |
| `-` | `e` | `config.set-user-email` | Implemented | config |
| `-` | `r` | `config.set-pull-rebase` | Implemented | config |
| `-` | `p` | `config.set-push-default` | Implemented | config |
| `-` | `P` | `config.set-server-profile` | Implemented | config |
| `-` | `c` | `config.set-server-diff-context` | Implemented | config |
| `-` | `v` | `config.set-server-section-visibility` | Implemented | config |
| `-` | `k` | `config.set-server-key-hints` | Implemented | config |
| `-` | `m` | `config.set-server-plain-max-lines` | Implemented | config |
| `-` | `t` | `config.set-server-title-style` | Implemented | config |
| `-` | `i` | `config.set-server-pick-max-items` | Implemented | config |
| `-` | `?` | `open.dispatch` | Implemented | config |
