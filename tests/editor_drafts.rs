//! Commit document core checks.
#![cfg(unix)]

use magit_lsp::editor::draft::{Draft, DraftContext, MAX_DRAFT_BYTES};
use magit_lsp::editor::{Reply, COMMIT_MESSAGE_KIND};
use magit_lsp::file_uri::uri_from_path;
use magit_lsp::git::GitRepo;
use magit_lsp::protocol::DraftFinishReason::{Confirm, NormalClose};
use magit_lsp::server::CommitDiffView;
use magit_lsp::tree::NodeKind;
use magit_lsp::view::{Ctx, View};
use magit_lsp_test_support as fixtures;
use magit_lsp_test_support::client_pump;
use magit_lsp_test_support::client_pump::Transcript;
use magit_lsp_test_support::editor_model;
use magit_lsp_test_support::editor_model::presets::{profile_model, NamedProfile};
use magit_lsp_test_support::fake_editor;
use magit_lsp_test_support::stdio;
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};
use tempfile::TempDir;

const TEMPLATE: &str = "\n# initial template\n# café 🦀\n";

struct Access {
    owner: String,
    run: String,
    uri: String,
    repository: PathBuf,
}

impl Access {
    fn new(draft: &Draft) -> Self {
        Self {
            owner: "connection-one".into(),
            run: draft.run_id().into(),
            uri: draft.uri().into(),
            repository: draft.repository().into(),
        }
    }

    fn context(&self) -> DraftContext<'_> {
        DraftContext {
            owner: &self.owner,
            run_id: &self.run,
            uri: &self.uri,
            repository: &self.repository,
        }
    }
}

struct Fixture {
    _dir: TempDir,
    repo: GitRepo,
    target: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q"]);
        let repo = GitRepo::open(dir.path()).unwrap();
        let target = repo.commit_message_path().unwrap();
        fs::write(&target, TEMPLATE).unwrap();
        Self {
            _dir: dir,
            repo,
            target,
        }
    }

    fn awaiting(&self) -> (Draft, Access) {
        let draft = Draft::new(&self.repo, "connection-one").unwrap();
        let access = Access::new(&draft);
        (draft, access)
    }

    fn joined(&self) -> (Draft, Access) {
        let (mut draft, access) = self.awaiting();
        let token = draft.helper_token().to_string();
        draft
            .accept_helper(access.context(), &token, COMMIT_MESSAGE_KIND, &self.target)
            .unwrap();
        (draft, access)
    }

    fn opened(&self) -> (Draft, Access) {
        let (mut draft, access) = self.joined();
        draft
            .did_open(access.context(), 1, TEMPLATE.as_bytes())
            .unwrap();
        (draft, access)
    }
}

fn git(path: &Path, args: &[&str]) {
    let output = Command::new("git")
        .arg("-C")
        .arg(path)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git fixture setup failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn snapshots(draft: &Draft) -> (String, i32, String, i32, String, bool) {
    (
        draft.initial().unwrap().into(),
        draft.live().unwrap().version(),
        draft.live().unwrap().text().into(),
        draft.saved().unwrap().version(),
        draft.saved().unwrap().text().into(),
        draft.is_terminal(),
    )
}

#[test]
fn opaque_run_uri_and_helper_are_distinct_and_repository_bound() {
    let first = Fixture::new();
    let second = Fixture::new();
    let (draft, access) = first.awaiting();
    let (other, _) = second.awaiting();
    assert_ne!(draft.run_id(), other.run_id());
    assert_ne!(draft.helper_token(), other.helper_token());
    assert_ne!(draft.run_id(), draft.helper_token());
    assert_eq!(
        draft.uri(),
        uri_from_path(&first.target)
            .expect("native path has a file URI")
            .as_str()
    );
    assert!(draft
        .uri()
        .contains(&first.repo.root().to_string_lossy().to_string()));
    assert_eq!(
        draft.repository(),
        fs::canonicalize(first.repo.root()).unwrap()
    );
    assert_ne!(draft.repository(), other.repository());
    assert_eq!(access.run.len(), 64);
}

#[test]
fn initial_live_saved_are_exact_and_save_never_writes_or_resolves() {
    let fixture = Fixture::new();
    let (mut draft, access) = fixture.opened();
    assert_eq!(draft.initial(), Some(TEMPLATE));
    assert_eq!(draft.live().unwrap().text(), TEMPLATE);
    assert_eq!(draft.saved().unwrap().text(), TEMPLATE);
    let text = "  exact café 🦀\r\n\n# comment retained\nno final newline";
    draft
        .did_change(access.context(), 7, text.as_bytes())
        .unwrap();
    assert_eq!(draft.saved().unwrap().version(), 1);
    assert_eq!(draft.save(access.context(), 7).unwrap(), 7);
    draft
        .did_change(access.context(), 20, b"later unsaved text")
        .unwrap();
    assert_eq!(draft.initial(), Some(TEMPLATE));
    assert_eq!(draft.saved().unwrap().text(), text);
    assert_eq!(draft.saved().unwrap().version(), 7);
    assert_eq!(draft.live().unwrap().version(), 20);
    assert!(!draft.is_terminal());
    assert_eq!(fs::read_to_string(&fixture.target).unwrap(), TEMPLATE);
    fs::write(&fixture.target, text).unwrap();
    assert_eq!(
        draft.finish(access.context(), 7, NormalClose).unwrap(),
        Reply::Ok
    );
    assert_eq!(fs::read_to_string(&fixture.target).unwrap(), text);
    assert!(draft.is_terminal());
}

#[test]
fn first_open_requires_exact_initial_version_and_text() {
    let fixture = Fixture::new();
    let (mut draft, access) = fixture.joined();
    let before = snapshots(&draft);
    let version = -1;
    assert!(draft
        .did_open(access.context(), version, TEMPLATE.as_bytes())
        .is_err());
    assert!(draft
        .did_open(access.context(), 1, b"different template")
        .is_err());
    assert!(draft
        .did_change(access.context(), 2, b"not yet opened")
        .is_err());
    assert_eq!(snapshots(&draft), before);
    draft
        .did_open(access.context(), 1, TEMPLATE.as_bytes())
        .unwrap();
    assert!(draft
        .did_open(access.context(), 1, TEMPLATE.as_bytes())
        .is_err());
}

#[test]
fn wrong_owner_run_uri_and_repository_reject_every_operation_atomically() {
    let fixture = Fixture::new();
    let other_repo = Fixture::new();
    let (mut draft, access) = fixture.opened();
    let before = snapshots(&draft);
    let token = draft.helper_token().to_string();
    for wrong in [
        DraftContext {
            owner: "wrong",
            ..access.context()
        },
        DraftContext {
            run_id: "wrong",
            ..access.context()
        },
        DraftContext {
            uri: "magit-commit://wrong/message",
            ..access.context()
        },
        DraftContext {
            repository: other_repo.repo.root(),
            ..access.context()
        },
    ] {
        assert!(draft
            .accept_helper(wrong, &token, COMMIT_MESSAGE_KIND, &fixture.target)
            .is_err());
        assert!(draft.did_open(wrong, 1, TEMPLATE.as_bytes()).is_err());
        assert!(draft.did_change(wrong, 2, b"wrong").is_err());
        assert!(draft.save(wrong, 1).is_err());
        assert!(draft.did_close(wrong).is_err());
        assert!(draft.finish(wrong, 1, NormalClose).is_err());
        assert!(draft.abort(wrong).is_err());
        assert_eq!(snapshots(&draft), before);
    }
    draft
        .did_change(access.context(), 2, b"still attached")
        .unwrap();
    assert_eq!(fs::read_to_string(&fixture.target).unwrap(), TEMPLATE);
}

#[test]
fn stale_duplicate_changes_and_unapplied_save_versions_are_atomic() {
    let fixture = Fixture::new();
    let (mut draft, access) = fixture.opened();
    draft
        .did_change(access.context(), 10, b"accepted skipped version")
        .unwrap();
    let before = snapshots(&draft);
    for version in [i32::MIN, -1, 0, 1, 9, 10] {
        assert!(draft
            .did_change(access.context(), version, b"rejected")
            .is_err());
        assert_eq!(snapshots(&draft), before);
    }
    for version in [1, 9, 11, i32::MAX] {
        assert!(draft.save(access.context(), version).is_err());
        assert_eq!(snapshots(&draft), before);
    }
    draft
        .did_change(access.context(), i32::MAX, b"last version")
        .unwrap();
    assert_eq!(draft.save(access.context(), i32::MAX).unwrap(), i32::MAX);
}

#[test]
fn utf8_byte_limit_is_independent_and_rejections_leave_snapshots_unchanged() {
    let fixture = Fixture::new();
    let (mut draft, access) = fixture.opened();
    let at_limit = "🦀".repeat(MAX_DRAFT_BYTES / 4);
    assert_eq!(at_limit.len(), MAX_DRAFT_BYTES);
    draft
        .did_change(access.context(), 2, at_limit.as_bytes())
        .unwrap();
    draft.save(access.context(), 2).unwrap();
    draft
        .did_change(access.context(), 3, b"small live")
        .unwrap();
    assert_eq!(draft.saved().unwrap().text().len(), MAX_DRAFT_BYTES);
    let before = snapshots(&draft);
    for invalid in [
        vec![b'x'; MAX_DRAFT_BYTES + 1],
        vec![0xff],
        vec![0xf0, 0x9f],
    ] {
        assert!(draft.did_change(access.context(), 4, &invalid).is_err());
        assert_eq!(snapshots(&draft), before);
    }
    draft
        .did_change(access.context(), 4, b"valid retry at same version")
        .unwrap();
}

#[test]
fn invalid_initial_utf8_or_size_does_not_consume_helper() {
    let fixture = Fixture::new();
    let (mut draft, access) = fixture.awaiting();
    let token = draft.helper_token().to_string();
    for invalid in [vec![0xff], vec![b'x'; MAX_DRAFT_BYTES + 1]] {
        fs::write(&fixture.target, invalid).unwrap();
        assert!(draft
            .accept_helper(
                access.context(),
                &token,
                COMMIT_MESSAGE_KIND,
                &fixture.target
            )
            .is_err());
        assert!(draft.initial().is_none());
        assert!(!draft.is_terminal());
    }
    let limit = "é".repeat(MAX_DRAFT_BYTES / 2);
    fs::write(&fixture.target, &limit).unwrap();
    draft
        .accept_helper(
            access.context(),
            &token,
            COMMIT_MESSAGE_KIND,
            &fixture.target,
        )
        .unwrap();
    assert_eq!(draft.initial(), Some(limit.as_str()));
    assert_eq!(draft.saved().unwrap().text(), limit);
}

#[test]
fn detach_reopen_preserves_versions_saved_and_helper() {
    let fixture = Fixture::new();
    let (mut draft, access) = fixture.opened();
    draft.did_change(access.context(), 5, b"saved").unwrap();
    draft.save(access.context(), 5).unwrap();
    draft.did_change(access.context(), 8, b"unsaved").unwrap();
    let before = snapshots(&draft);
    draft.did_close(access.context()).unwrap();
    assert!(draft.did_close(access.context()).is_err());
    assert!(draft.did_change(access.context(), 9, b"detached").is_err());
    assert!(draft
        .did_open(access.context(), 1, TEMPLATE.as_bytes())
        .is_err());
    assert!(draft.did_open(access.context(), 8, b"saved").is_err());
    assert!(draft.did_open(access.context(), 1, b"unsaved").is_err());
    assert_eq!(snapshots(&draft), before);
    assert_eq!(fs::read_to_string(&fixture.target).unwrap(), TEMPLATE);
    draft.did_open(access.context(), 8, b"unsaved").unwrap();
    draft
        .did_change(access.context(), 9, b"reattached")
        .unwrap();
    draft.did_close(access.context()).unwrap();
    assert_eq!(
        draft.finish(access.context(), 5, NormalClose).unwrap(),
        Reply::Ok
    );
    assert_eq!(fs::read_to_string(&fixture.target).unwrap(), TEMPLATE);
}

#[test]
fn confirm_requires_exact_current_version_and_writes_without_a_checkpoint() {
    let fixture = Fixture::new();
    let (mut draft, access) = fixture.opened();
    draft.did_change(access.context(), 2, b"first").unwrap();
    assert!(draft.finish(access.context(), 1, Confirm).is_err());
    draft.save(access.context(), 2).unwrap();
    draft.did_change(access.context(), 3, b"newer").unwrap();
    assert!(draft.finish(access.context(), 2, Confirm).is_err());
    assert!(!draft.is_terminal());
    assert_eq!(fs::read_to_string(&fixture.target).unwrap(), TEMPLATE);
    assert_eq!(
        draft.finish(access.context(), 3, Confirm).unwrap(),
        Reply::Ok
    );
    assert_eq!(fs::read(&fixture.target).unwrap(), b"newer");
}

#[test]
fn normal_close_without_save_writes_initial_not_unsaved_text() {
    let fixture = Fixture::new();
    let (mut draft, access) = fixture.opened();
    draft
        .did_change(access.context(), 2, b"never submitted")
        .unwrap();
    draft.did_close(access.context()).unwrap();
    assert_eq!(
        draft.finish(access.context(), 1, NormalClose).unwrap(),
        Reply::Ok
    );
    assert_eq!(fs::read_to_string(&fixture.target).unwrap(), TEMPLATE);
}

#[test]
fn saved_close_reads_native_safe_save_and_retains_helper_on_unsafe_read() {
    let fixture = Fixture::new();
    let (mut draft, access) = fixture.opened();
    draft
        .did_change(access.context(), 2, b"unsaved must never land")
        .unwrap();
    let replacement = fixture.target.with_file_name("native-save");
    fs::write(&replacement, "Saved native bytes\r\n# exact comment\n").unwrap();
    fs::rename(&replacement, &fixture.target).unwrap();
    let neighbor = fixture.target.with_file_name("neighbor");
    fs::rename(&fixture.target, &neighbor).unwrap();
    symlink(&neighbor, &fixture.target).unwrap();
    assert!(draft.finish(access.context(), 2, NormalClose).is_err());
    assert!(!draft.is_terminal());
    fs::remove_file(&fixture.target).unwrap();
    fs::rename(&neighbor, &fixture.target).unwrap();
    assert_eq!(
        draft.finish(access.context(), 2, NormalClose).unwrap(),
        Reply::Ok
    );
    assert_eq!(
        draft.saved().unwrap().text(),
        "Saved native bytes\r\n# exact comment\n"
    );
    assert_eq!(
        fs::read_to_string(&fixture.target).unwrap(),
        draft.saved().unwrap().text()
    );
    assert!(draft.finish(access.context(), 2, NormalClose).is_err());
}

#[test]
fn empty_and_comment_only_text_are_git_owned_not_abort() {
    for text in ["", "# comment only\n", "\n\n"] {
        let fixture = Fixture::new();
        let (mut draft, access) = fixture.opened();
        draft
            .did_change(access.context(), 2, text.as_bytes())
            .unwrap();
        draft.save(access.context(), 2).unwrap();
        assert_eq!(
            draft.finish(access.context(), 2, Confirm).unwrap(),
            Reply::Ok
        );
        assert_eq!(fs::read_to_string(&fixture.target).unwrap(), text);
    }
}

#[test]
fn terminal_operations_reject_without_touching_text_or_neighbor() {
    for abort in [false, true] {
        let fixture = Fixture::new();
        let (mut draft, access) = fixture.opened();
        let token = draft.helper_token().to_string();
        draft.did_change(access.context(), 2, b"submitted").unwrap();
        draft.save(access.context(), 2).unwrap();
        if abort {
            assert_eq!(draft.abort(access.context()).unwrap(), Reply::Abort);
        } else {
            draft.finish(access.context(), 2, Confirm).unwrap();
        }
        let before = snapshots(&draft);
        let file_before = fs::read(&fixture.target).unwrap();
        assert!(draft.did_open(access.context(), 2, b"submitted").is_err());
        assert!(draft.did_change(access.context(), 3, b"late").is_err());
        assert!(draft.did_close(access.context()).is_err());
        assert!(draft.save(access.context(), 2).is_err());
        assert!(draft.finish(access.context(), 2, Confirm).is_err());
        assert!(draft.abort(access.context()).is_err());
        assert!(draft
            .accept_helper(
                access.context(),
                &token,
                COMMIT_MESSAGE_KIND,
                &fixture.target
            )
            .is_err());
        assert_eq!(snapshots(&draft), before);
        assert_eq!(fs::read(&fixture.target).unwrap(), file_before);
        if abort {
            assert_eq!(file_before, TEMPLATE.as_bytes());
        }
    }
}

#[test]
fn abort_before_helper_join_rejects_late_helper() {
    let fixture = Fixture::new();
    let (mut draft, access) = fixture.awaiting();
    let token = draft.helper_token().to_string();
    assert_eq!(draft.abort(access.context()).unwrap(), Reply::Abort);
    assert!(draft
        .accept_helper(
            access.context(),
            &token,
            COMMIT_MESSAGE_KIND,
            &fixture.target
        )
        .is_err());
    assert!(draft.initial().is_none());
    assert_eq!(fs::read_to_string(&fixture.target).unwrap(), TEMPLATE);
}

#[test]
fn helper_rejects_wrong_kind_token_path_and_duplicate_join() {
    let fixture = Fixture::new();
    let other_repo = Fixture::new();
    let neighbor = fixture.target.with_file_name("MERGE_MSG");
    fs::write(&neighbor, "neighbor").unwrap();
    let (mut draft, access) = fixture.awaiting();
    let token = draft.helper_token().to_string();
    for kind in ["merge-message", "tag-message", "rebase-todo", "other", ""] {
        assert!(draft
            .accept_helper(access.context(), &token, kind, &fixture.target)
            .is_err());
    }
    assert!(draft
        .accept_helper(
            access.context(),
            "wrong-token",
            COMMIT_MESSAGE_KIND,
            &fixture.target
        )
        .is_err());
    for wrong in [&neighbor, &other_repo.target, Path::new("COMMIT_EDITMSG")] {
        assert!(draft
            .accept_helper(access.context(), &token, COMMIT_MESSAGE_KIND, wrong)
            .is_err());
    }
    assert!(draft.initial().is_none());
    draft
        .accept_helper(
            access.context(),
            &token,
            COMMIT_MESSAGE_KIND,
            &fixture.target,
        )
        .unwrap();
    assert!(draft
        .accept_helper(
            access.context(),
            &token,
            COMMIT_MESSAGE_KIND,
            &fixture.target
        )
        .is_err());
    assert_eq!(fs::read_to_string(neighbor).unwrap(), "neighbor");
}

#[test]
fn symlinks_hardlinks_directories_and_fifo_are_not_helper_targets() {
    let fixture = Fixture::new();
    let (mut draft, access) = fixture.awaiting();
    let token = draft.helper_token().to_string();
    let neighbor = fixture.target.with_file_name("neighbor");
    fs::write(&neighbor, "protected").unwrap();
    fs::remove_file(&fixture.target).unwrap();
    symlink(&neighbor, &fixture.target).unwrap();
    assert!(draft
        .accept_helper(
            access.context(),
            &token,
            COMMIT_MESSAGE_KIND,
            &fixture.target
        )
        .is_err());
    fs::remove_file(&fixture.target).unwrap();
    fs::hard_link(&neighbor, &fixture.target).unwrap();
    assert!(draft
        .accept_helper(
            access.context(),
            &token,
            COMMIT_MESSAGE_KIND,
            &fixture.target
        )
        .is_err());
    fs::remove_file(&fixture.target).unwrap();
    fs::create_dir(&fixture.target).unwrap();
    assert!(draft
        .accept_helper(
            access.context(),
            &token,
            COMMIT_MESSAGE_KIND,
            &fixture.target
        )
        .is_err());
    fs::remove_dir(&fixture.target).unwrap();
    let c_path = std::ffi::CString::new(fixture.target.as_os_str().as_encoded_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
    assert!(draft
        .accept_helper(
            access.context(),
            &token,
            COMMIT_MESSAGE_KIND,
            &fixture.target
        )
        .is_err());
    fs::remove_file(&fixture.target).unwrap();
    fs::write(&fixture.target, TEMPLATE).unwrap();
    draft
        .accept_helper(
            access.context(),
            &token,
            COMMIT_MESSAGE_KIND,
            &fixture.target,
        )
        .unwrap();
    assert_eq!(fs::read_to_string(neighbor).unwrap(), "protected");
}

#[test]
fn ancestor_substitution_before_join_is_refused_and_restoration_recovers() {
    let fixture = Fixture::new();
    let replacement = Fixture::new();
    fs::write(&replacement.target, "replacement template\n").unwrap();
    let (mut draft, access) = fixture.awaiting();
    let token = draft.helper_token().to_string();
    let root = fs::canonicalize(fixture.repo.root()).unwrap();
    let moved = root.with_file_name(format!(
        "{}-moved",
        root.file_name().unwrap().to_string_lossy()
    ));
    fs::rename(&root, &moved).unwrap();
    let replacement_root = fs::canonicalize(replacement.repo.root()).unwrap();
    symlink(&replacement_root, &root).unwrap();
    let original_message = moved.join(".git/COMMIT_EDITMSG");
    let replacement_message = replacement_root.join(".git/COMMIT_EDITMSG");
    let original_before = fs::read(&original_message).unwrap();
    let replacement_before = fs::read(&replacement_message).unwrap();
    assert!(draft
        .accept_helper(
            access.context(),
            &token,
            COMMIT_MESSAGE_KIND,
            &fixture.target
        )
        .is_err());
    assert!(draft.initial().is_none());
    assert!(draft.live().is_none());
    assert!(draft.saved().is_none());
    assert_eq!(fs::read(&original_message).unwrap(), original_before);
    assert_eq!(fs::read(&replacement_message).unwrap(), replacement_before);
    fs::remove_file(&root).unwrap();
    fs::rename(&moved, &root).unwrap();
    draft
        .accept_helper(
            access.context(),
            &token,
            COMMIT_MESSAGE_KIND,
            &fixture.target,
        )
        .unwrap();
    assert_eq!(draft.initial(), Some(TEMPLATE));
}

#[test]
fn failed_write_keeps_pending_checkpoint_and_recovers_without_neighbor_mutation() {
    let fixture = Fixture::new();
    let (mut draft, access) = fixture.opened();
    draft
        .did_change(access.context(), 4, b"exact saved bytes\r\n")
        .unwrap();
    draft.save(access.context(), 4).unwrap();
    let before = snapshots(&draft);
    let retained = fixture.target.with_file_name("retained-original");
    let neighbor = fixture.target.with_file_name("neighbor");
    fs::write(&neighbor, "protected").unwrap();
    fs::rename(&fixture.target, &retained).unwrap();
    assert!(draft.finish(access.context(), 4, Confirm).is_err());
    assert!(!fixture.target.exists());
    symlink(&neighbor, &fixture.target).unwrap();
    assert!(draft.finish(access.context(), 4, Confirm).is_err());
    fs::remove_file(&fixture.target).unwrap();
    assert_eq!(snapshots(&draft), before);
    assert_eq!(fs::read_to_string(&neighbor).unwrap(), "protected");
    // Native safe-save replaces the inode in the pinned, owner-checked directory.
    fs::write(&fixture.target, "replacement inode").unwrap();
    assert_eq!(
        draft.finish(access.context(), 4, Confirm).unwrap(),
        Reply::Ok
    );
    assert_eq!(fs::read(&fixture.target).unwrap(), b"exact saved bytes\r\n");
    assert_eq!(fs::read_to_string(neighbor).unwrap(), "protected");
}

#[test]
fn hardlink_added_after_validation_cannot_mutate_neighbor() {
    let fixture = Fixture::new();
    let (mut draft, access) = fixture.opened();
    draft
        .did_change(access.context(), 2, b"never written")
        .unwrap();
    draft.save(access.context(), 2).unwrap();
    let neighbor = fixture.target.with_file_name("neighbor");
    fs::hard_link(&fixture.target, &neighbor).unwrap();
    assert!(draft.finish(access.context(), 2, Confirm).is_err());
    assert!(!draft.is_terminal());
    assert_eq!(fs::read_to_string(&neighbor).unwrap(), TEMPLATE);
    fs::remove_file(neighbor).unwrap();
    draft.finish(access.context(), 2, Confirm).unwrap();
}

#[test]
fn replaced_git_directory_is_rejected_even_if_target_inode_is_preserved() {
    let fixture = Fixture::new();
    let (mut draft, access) = fixture.opened();
    draft
        .did_change(access.context(), 2, b"never written")
        .unwrap();
    draft.save(access.context(), 2).unwrap();
    let directory = fixture.target.parent().unwrap();
    let retained = fixture.repo.root().join("original-gitdir");
    fs::rename(directory, &retained).unwrap();
    symlink(&retained, directory).unwrap();
    assert!(draft.finish(access.context(), 2, Confirm).is_err());
    assert!(!draft.is_terminal());
    assert_eq!(fs::read_to_string(&fixture.target).unwrap(), TEMPLATE);
    fs::remove_file(directory).unwrap();
    fs::rename(retained, directory).unwrap();
    draft.finish(access.context(), 2, Confirm).unwrap();
}

#[test]
fn linked_worktree_uses_actual_gitdir_not_common_or_dotgit_file() {
    let main = Fixture::new();
    git(
        main.repo.root(),
        &[
            "-c",
            "user.name=Draft Test",
            "-c",
            "user.email=draft@example.invalid",
            "commit",
            "--allow-empty",
            "-qm",
            "initial",
        ],
    );
    fs::write(&main.target, TEMPLATE).unwrap();
    let linked_dir = tempfile::tempdir().unwrap();
    let linked = linked_dir.path().join("linked");
    git(
        main.repo.root(),
        &["worktree", "add", "--detach", linked.to_str().unwrap()],
    );
    let repo = GitRepo::open(&linked).unwrap();
    let target = repo.commit_message_path().unwrap();
    assert!(linked.join(".git").is_file());
    assert_ne!(target, main.target);
    assert!(target.starts_with(main.repo.root().join(".git/worktrees")));
    fs::write(&target, TEMPLATE).unwrap();
    let mut draft = Draft::new(&repo, "connection-one").unwrap();
    let access = Access::new(&draft);
    let token = draft.helper_token().to_string();
    for wrong in [
        &main.target,
        &linked.join(".git"),
        &linked.join("COMMIT_EDITMSG"),
    ] {
        assert!(draft
            .accept_helper(access.context(), &token, COMMIT_MESSAGE_KIND, wrong)
            .is_err());
    }
    draft
        .accept_helper(access.context(), &token, COMMIT_MESSAGE_KIND, &target)
        .unwrap();
    draft
        .did_open(access.context(), 1, TEMPLATE.as_bytes())
        .unwrap();
    draft
        .did_change(access.context(), 3, b"linked only")
        .unwrap();
    draft.save(access.context(), 3).unwrap();
    draft.finish(access.context(), 3, Confirm).unwrap();
    assert_eq!(fs::read(&target).unwrap(), b"linked only");
    assert_eq!(fs::read_to_string(main.target).unwrap(), TEMPLATE);
    assert!(linked.join(".git").is_file());
}

fn diff_ctx() -> Ctx<'static> {
    Ctx {
        viewport: Default::default(),
        pending: &[],
    }
}

fn numbered_lines(count: usize) -> String {
    (1..=count).map(|line| format!("line {line}\n")).collect()
}

fn numbered_lines_with(count: usize, changed: usize, text: &str) -> String {
    (1..=count)
        .map(|line| {
            if line == changed {
                format!("{text}\n")
            } else {
                format!("line {line}\n")
            }
        })
        .collect()
}

fn committed_repo() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "-q"]);
    git(dir.path(), &["config", "user.email", "test@example.com"]);
    git(dir.path(), &["config", "user.name", "Test"]);
    fs::write(dir.path().join("lines.txt"), numbered_lines(10)).unwrap();
    git(dir.path(), &["add", "lines.txt"]);
    git(dir.path(), &["commit", "-qm", "base"]);
    dir
}

fn staged_fixture(context: Option<u32>) -> (TempDir, GitRepo) {
    let dir = committed_repo();
    fs::write(
        dir.path().join("lines.txt"),
        numbered_lines_with(10, 5, "changed"),
    )
    .unwrap();
    git(dir.path(), &["add", "lines.txt"]);
    let repo = GitRepo::open(dir.path()).unwrap();
    let repo = match context {
        Some(context) => repo.with_diff_context(context),
        None => repo,
    };
    (dir, repo)
}

#[test]
fn commit_diff_companion_renders_staged_hunks_and_a_labeled_empty_state() {
    let (_dir, repo) = staged_fixture(None);
    let mut view = CommitDiffView::new(repo).unwrap();
    let tree = view.render(&diff_ctx());
    let text = tree.lines.join("\n");
    assert_eq!(text.lines().next(), Some("Staged changes"), "{text}");
    assert!(text.contains("lines.txt"), "{text}");
    assert!(text.contains("+changed"), "{text}");
    assert!(
        tree.line_nodes.iter().any(|line| {
            line.section.as_deref() == Some("staged")
                && line.path.as_deref() == Some("lines.txt")
                && line.kind == NodeKind::File
        }),
        "the staged file row carries file identity: {tree:#?}"
    );
    assert_eq!(view.files().len(), 1, "one staged file");

    let empty_dir = committed_repo();
    let mut empty = CommitDiffView::new(GitRepo::open(empty_dir.path()).unwrap()).unwrap();
    let text = empty.render(&diff_ctx()).lines.join("\n");
    assert_eq!(text, "Staged changes\nNo staged changes");
    assert!(
        !text.contains("fatal"),
        "the empty state is not an error: {text}"
    );
}

#[test]
fn commit_diff_companion_honors_the_configured_diff_context() {
    let (_default_dir, default_repo) = staged_fixture(None);
    assert_eq!(default_repo.diff_context(), 3, "default context is three");
    let mut default_view = CommitDiffView::new(default_repo).unwrap();
    let default_text = default_view.render(&diff_ctx()).lines.join("\n");
    assert!(
        default_text.contains("@@ -2,7 +2,7 @@"),
        "default context shows three lines each side: {default_text}"
    );
    let hunk = &default_view.files()[0].hunks[0];
    assert_eq!((hunk.old_count, hunk.new_count), (7, 7));

    let (_narrow_dir, narrow_repo) = staged_fixture(Some(1));
    assert_eq!(narrow_repo.diff_context(), 1);
    let mut narrow_view = CommitDiffView::new(narrow_repo).unwrap();
    let narrow_text = narrow_view.render(&diff_ctx()).lines.join("\n");
    assert!(
        narrow_text.contains("@@ -4,3 +4,3 @@"),
        "configured context shows one line each side: {narrow_text}"
    );
    let hunk = &narrow_view.files()[0].hunks[0];
    assert_eq!((hunk.old_count, hunk.new_count), (3, 3));
}

#[test]
fn commit_diff_companion_refresh_is_stable_and_tracks_new_staging() {
    let (dir, repo) = staged_fixture(None);
    let mut view = CommitDiffView::new(repo).unwrap();
    let first = view.render(&diff_ctx()).lines;
    view.on_refresh().unwrap();
    let second = view.render(&diff_ctx()).lines;
    assert_eq!(first, second, "an unchanged refresh rewrites nothing");

    fs::write(dir.path().join("new.txt"), "new file\n").unwrap();
    git(dir.path(), &["add", "new.txt"]);
    view.on_refresh().unwrap();
    let updated = view.render(&diff_ctx()).lines.join("\n");
    assert!(updated.contains("new.txt"), "{updated}");
    assert_eq!(
        updated.matches("Staged changes").count(),
        1,
        "refresh does not duplicate the companion header: {updated}"
    );
}

fn open_rich_status(
    repo: &fixtures::RepoFixture,
    env: &[(&str, &str)],
) -> (client_pump::ClientPump, String) {
    open_rich_status_with(repo, env, profile_model(NamedProfile::RichNative))
}

fn open_rich_status_with(
    repo: &fixtures::RepoFixture,
    env: &[(&str, &str)],
    model: editor_model::EditorModel,
) -> (client_pump::ClientPump, String) {
    fixtures::cargo_server_binary!();
    let mut client = client_pump::ClientPump::with_model(
        stdio::TestServer::spawn(env),
        fake_editor::Profile::Standard,
        &model,
    );
    let id = client.send(json!({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "view/open",
        "params": {
            "kind": "status",
            "args": {"repo_path": repo.path().to_string_lossy()},
            "viewport": {"cols": 100, "rows": 30}
        }
    }));
    let opened = client.until_response(id);
    let view = opened["result"]["id"]
        .as_str()
        .expect("status view opened")
        .to_owned();
    client.until(|client| {
        client
            .rich
            .as_ref()
            .and_then(|rich| rich.views.get(&view))
            .is_some_and(|state| {
                state.version > 0
                    && !state.lines.is_empty()
                    && !state
                        .lines
                        .iter()
                        .any(|line| line.contains("Loading repository status"))
            })
    });
    (client, view)
}

/// Start a commit draft and return the pushed companion's view id and lines.
fn start_commit_companion(client: &mut client_pump::ClientPump, view: &str) -> (String, String) {
    let id = client.send(json!({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "view/invoke",
        "params": {"viewId": view, "command": "commit.create"}
    }));
    let response = client.until_response(id);
    assert!(
        response["error"].is_null(),
        "commit.create failed: {response}"
    );
    let descriptor = response["result"]["effects"]
        .as_array()
        .expect("invoke effects")
        .iter()
        .find(|effect| effect["type"] == "pushView" && effect["descriptor"]["kind"] == "diff")
        .map(|effect| &effect["descriptor"])
        .unwrap_or_else(|| panic!("a staged-diff companion is pushed: {response}"));
    let companion = descriptor["id"]
        .as_str()
        .expect("companion view id")
        .to_owned();
    assert_ne!(companion, view, "the companion is a separate view");
    client.until(|client| {
        client
            .rich
            .as_ref()
            .and_then(|rich| rich.views.get(&companion))
            .is_some_and(|state| {
                state.lines.first().map(String::as_str) == Some("Staged changes")
                    && state.lines.iter().any(|line| line.contains("f.txt"))
            })
    });
    let lines = client
        .rich
        .as_ref()
        .and_then(|rich| rich.views.get(&companion))
        .expect("companion rendered")
        .lines
        .join("\n");
    (companion, lines)
}

/// The first `editDocument` effect the server published for a pending draft.
fn published_edit(client: &client_pump::ClientPump) -> Option<Value> {
    client.server.notifications.iter().find_map(|message| {
        if message["method"] != "view/effects" {
            return None;
        }
        message["params"]["effects"]
            .as_array()?
            .iter()
            .find(|effect| effect["type"] == "editDocument")
            .cloned()
    })
}

/// Wait for the pending draft's `editDocument` effect.
fn wait_published_edit(client: &mut client_pump::ClientPump) -> Value {
    client.until(|client| published_edit(client).is_some());
    published_edit(client).expect("the draft editDocument effect")
}

/// Whether the server has popped `view` in a `view/effects` notification.
fn popped(client: &client_pump::ClientPump, view: &str) -> bool {
    client.server.notifications.iter().any(|message| {
        message["method"] == "view/effects"
            && message["params"]["effects"]
                .as_array()
                .is_some_and(|effects| {
                    effects
                        .iter()
                        .any(|effect| effect["type"] == "popView" && effect["viewId"] == view)
                })
    })
}

#[test]
fn opening_a_commit_draft_presents_the_staged_diff_companion() {
    let (repo, _git) = fixtures::RepoFixture::new()
        .commit("initial", [("f.txt", fixtures::TEN_LINES)])
        .staged_file("f.txt", fixtures::standard_changes())
        .build();
    let (mut client, view) = open_rich_status(&repo, &[]);
    let (_, lines) = start_commit_companion(&mut client, &view);
    assert!(
        lines.contains("f.txt"),
        "the staged file is listed: {lines}"
    );
    assert!(lines.contains('+'), "staged hunk lines are shown: {lines}");
    client.finish();
}

#[test]
fn the_companion_uses_the_configured_diff_context() {
    let (repo, _git) = fixtures::RepoFixture::new()
        .commit("initial", [("f.txt", fixtures::TEN_LINES)])
        .staged_file(
            "f.txt",
            fixtures::lines(10).with(5, "line5 CHANGED").to_string(),
        )
        .build();
    let config_dir = tempfile::tempdir().unwrap();
    let config_path = config_dir.path().join("config.toml");
    fs::write(&config_path, "[diff]\ncontext = 1\n").unwrap();
    let config = config_path.to_string_lossy().to_string();
    let (mut client, view) = open_rich_status(&repo, &[("MAGIT_LSP_CONFIG", &config)]);
    let (_, lines) = start_commit_companion(&mut client, &view);
    assert!(
        lines.contains("@@ -4,3 +4,3 @@"),
        "the companion honours the configured context: {lines}"
    );
    client.finish();
}

#[test]
fn confirming_a_commit_draft_closes_its_staged_diff_companion() {
    let (repo, _git) = fixtures::RepoFixture::new()
        .commit("initial", [("f.txt", fixtures::TEN_LINES)])
        .staged_file("f.txt", fixtures::standard_changes())
        .build();
    let (mut client, view) = open_rich_status(&repo, &[]);
    let (companion, _) = start_commit_companion(&mut client, &view);
    let edit = wait_published_edit(&mut client);
    let uri = edit["uri"].as_str().expect("draft uri").to_owned();
    client.send(
        json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
        "textDocument":{"uri":uri,"languageId":"gitcommit","version":1,"text":edit["text"]}}}),
    );
    client.send(json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
        "textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":"Close the companion\n"}]}}));
    let response = run_command(
        &mut client,
        json!({
            "command": "common.confirm",
            "runId": edit["runId"],
            "uri": uri,
            "version": 2,
            "source": "synchronized",
        }),
    );
    assert!(response["error"].is_null(), "confirm failed: {response}");
    client.until(|client| popped(client, &companion));
    let id = client.send(json!({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "view/resync",
        "params": {"viewId": companion}
    }));
    assert!(
        client.until_response(id)["error"].is_object(),
        "the closed companion view is no longer routable"
    );
    let deadline = Instant::now() + Duration::from_secs(20);
    while repo.git(&["log", "-1", "--format=%s"]).trim() != "Close the companion" {
        assert!(
            Instant::now() < deadline,
            "the confirmed message must be committed"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    client.finish();
}

#[test]
fn cancelling_a_commit_draft_closes_its_staged_diff_companion_without_mutating() {
    let (repo, _git) = fixtures::RepoFixture::new()
        .commit("initial", [("f.txt", fixtures::TEN_LINES)])
        .staged_file("f.txt", fixtures::standard_changes())
        .build();
    let head = repo.git(&["rev-parse", "HEAD"]);
    let index = repo.git(&["ls-files", "--stage", "-z"]);
    let (mut client, view) = open_rich_status(&repo, &[]);
    let (companion, _) = start_commit_companion(&mut client, &view);
    let edit = wait_published_edit(&mut client);
    let uri = edit["uri"].as_str().expect("draft uri").to_owned();
    client.send(
        json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
        "textDocument":{"uri":uri,"languageId":"gitcommit","version":1,"text":edit["text"]}}}),
    );
    client.send(
        json!({"jsonrpc":"2.0","method":"textDocument/didChange","params":{
        "textDocument":{"uri":uri,"version":2},"contentChanges":[{"text":"Abandoned\n"}]}}),
    );
    let response = run_command(
        &mut client,
        json!({
            "command": "common.cancel",
            "runId": edit["runId"],
            "uri": uri,
            "version": 2,
        }),
    );
    assert!(response["error"].is_null(), "cancel failed: {response}");
    client.until(|client| popped(client, &companion));
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(repo.git(&["ls-files", "--stage", "-z"]), index);
    client.finish();
}

#[test]
fn progress_cancelling_a_running_commit_draft_closes_its_staged_diff_companion() {
    let (repo, _git) = fixtures::RepoFixture::new()
        .commit("initial", [("f.txt", fixtures::TEN_LINES)])
        .staged_file("f.txt", fixtures::standard_changes())
        .build();
    let head = repo.git(&["rev-parse", "HEAD"]);
    let index = repo.git(&["ls-files", "--stage", "-z"]);
    // The rich test base does not declare work-done progress; this test drives
    // the cancellation that capability enables.
    let model = profile_model(NamedProfile::RichNative).with_module(editor_model::Module {
        declares: std::borrow::Cow::Borrowed(r#"{"window":{"workDoneProgress":true}}"#),
        behaves: &[],
    });
    let (mut client, view) = open_rich_status_with(&repo, &[], model);
    // Cancel through the command's progress token once the commit editor is
    // waiting, so the helper is killed before any finish lane closes the draft.
    client.cancel_on_edit = true;
    let (companion, _) = start_commit_companion(&mut client, &view);
    client.until(|client| popped(client, &companion));
    let id = client.send(json!({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "view/resync",
        "params": {"viewId": companion}
    }));
    assert!(
        client.until_response(id)["error"].is_object(),
        "the closed companion view is no longer routable"
    );
    assert_eq!(repo.git(&["rev-parse", "HEAD"]), head);
    assert_eq!(repo.git(&["ls-files", "--stage", "-z"]), index);
    client.finish();
}

#[test]
fn closing_the_commit_draft_document_closes_its_staged_diff_companion() {
    let (repo, _git) = fixtures::RepoFixture::new()
        .commit("initial", [("f.txt", fixtures::TEN_LINES)])
        .staged_file("f.txt", fixtures::standard_changes())
        .build();
    let (mut client, view) = open_rich_status(&repo, &[]);
    let (companion, _) = start_commit_companion(&mut client, &view);
    let edit = wait_published_edit(&mut client);
    let uri = edit["uri"].as_str().expect("draft uri").to_owned();
    client.send(
        json!({"jsonrpc":"2.0","method":"textDocument/didOpen","params":{
        "textDocument":{"uri":uri,"languageId":"gitcommit","version":1,"text":edit["text"]}}}),
    );
    client.send(
        json!({"jsonrpc":"2.0","method":"textDocument/didClose","params":{
        "textDocument":{"uri":uri}}}),
    );
    client.until(|client| popped(client, &companion));
    client.finish();
}

/// Identity the fixture environment pins for every Git commit.
const TEST_IDENT: &str = "Test User <test@example.com>";

/// Plain client that declares the optional draft transport capabilities and
/// roots the repository so a preopened commit message belongs to its workspace.
fn plain_commit_client(repo: &fixtures::RepoFixture) -> client_pump::ClientPump {
    fixtures::cargo_server_binary!();
    let model = profile_model(NamedProfile::Plain).with_module(editor_model::EXTRA_DECLARATIONS);
    let mut params = stdio::initialize_message()["params"].clone();
    params["workspaceFolders"] = json!([{
        "uri": uri_from_path(&repo.path()).expect("native path has a file URI").as_str(),
        "name": "repo",
    }]);
    client_pump::ClientPump::with_model_params(
        stdio::TestServer::spawn(&[]),
        fake_editor::Profile::Standard,
        &model,
        params,
    )
}

/// Open the repository's `.magit` status document as the Plain client.
fn open_plain_status(client: &mut client_pump::ClientPump, repo: &fixtures::RepoFixture) -> String {
    let uri = uri_from_path(&repo.path().join(".magit"))
        .expect("native path has a file URI")
        .as_str()
        .to_owned();
    let frame = client.editor.open(&uri, "stale\n");
    client.send(frame);
    client.until(|client| client.editor.text(&uri).contains("f.txt"));
    uri
}

/// Request the code actions offered for one line.
fn request_actions(client: &mut client_pump::ClientPump, uri: &str, line: u32) -> Vec<Value> {
    let id = client.send(json!({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "textDocument/codeAction",
        "params": {
            "textDocument": {"uri": uri},
            "range": {"start": {"line": line, "character": 0}, "end": {"line": line, "character": 0}},
            "context": {"diagnostics": []}
        }
    }));
    let response = client.until_response(id);
    assert!(
        response["error"].is_null(),
        "code actions failed: {response}"
    );
    response["result"].as_array().cloned().unwrap_or_default()
}

/// The semantic command arguments of an offered action, if present.
fn action_args(actions: &[Value], command: &str) -> Option<Value> {
    actions.iter().find_map(|action| {
        let args = &action["command"]["arguments"][0];
        (args["command"] == command).then(|| args.clone())
    })
}

/// Poll code actions until the status document offers `command` for `needle`.
fn wait_status_action(
    client: &mut client_pump::ClientPump,
    uri: &str,
    needle: &str,
    command: &str,
) -> Value {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let line = client
            .editor
            .text(uri)
            .lines()
            .position(|line| line.contains(needle))
            .unwrap_or_else(|| panic!("status view shows {needle}: {}", client.editor.text(uri)));
        if let Some(args) = action_args(&request_actions(client, uri, line as u32), command) {
            return args;
        }
        assert!(
            Instant::now() < deadline,
            "{command} was not offered for {needle}"
        );
    }
}

/// Execute one semantic action through `magit.command`.
fn run_command(client: &mut client_pump::ClientPump, args: Value) -> Value {
    let id = client.send(json!({
        "jsonrpc": "2.0",
        "id": 0,
        "method": "workspace/executeCommand",
        "params": {"command": "magit.command", "arguments": [args]}
    }));
    client.until_response(id)
}

/// Poll every rendered line until the commit menu offers an item.
fn wait_commit_menu(client: &mut client_pump::ClientPump, uri: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let lines = client.editor.text(uri).lines().count() as u32;
        for line in 0..lines {
            if let Some(args) = action_args(&request_actions(client, uri, line), "menu.run-action")
            {
                if args["target"]["itemKey"].is_string() {
                    return args;
                }
            }
        }
        assert!(Instant::now() < deadline, "the commit menu was not offered");
    }
}

/// Stage `f.txt`, open the commit menu and start the commit draft.
fn start_plain_commit(
    client: &mut client_pump::ClientPump,
    status_uri: &str,
    draft_uri: &str,
    draft_path: &Path,
) -> String {
    let stage = wait_status_action(client, status_uri, "f.txt", "status.stage");
    assert!(
        run_command(client, stage)["error"].is_null(),
        "staging failed"
    );
    let open = wait_status_action(client, status_uri, "f.txt", "open.commit");
    assert!(
        run_command(client, open)["error"].is_null(),
        "opening the commit menu failed"
    );
    let create = wait_commit_menu(client, status_uri);
    assert!(
        run_command(client, create)["error"].is_null(),
        "starting the commit draft failed"
    );
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if let Ok(template) = fs::read_to_string(draft_path) {
            if client.editor.text(draft_uri) == template {
                return template;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the draft template was not applied: {}",
            client.editor.text(draft_uri)
        );
        client.step();
    }
}

/// Poll the draft's confirm action until its version catches up with the editor.
fn wait_draft_args(client: &mut client_pump::ClientPump, draft_uri: &str) -> Value {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let version = client.editor.documents[draft_uri].version;
        if let Some(args) = action_args(&request_actions(client, draft_uri, 0), "common.confirm") {
            if args["version"].as_i64() == Some(version as i64) {
                return args;
            }
        }
        assert!(
            Instant::now() < deadline,
            "the draft did not catch up with the editor"
        );
    }
}

/// Whether a workspace edit targets `uri`.
fn edit_targets(edit: &Value, uri: &str) -> bool {
    edit["documentChanges"].as_array().is_some_and(|changes| {
        changes
            .iter()
            .any(|change| change["textDocument"]["uri"] == uri)
    }) || edit["changes"].get(uri).is_some()
}

/// Every received `workspace/applyEdit` that targets `uri`, in order.
fn draft_apply_edits(client: &client_pump::ClientPump, uri: &str) -> Vec<Value> {
    client
        .transcript
        .iter()
        .filter_map(|entry| match entry {
            Transcript::Received(message)
                if message["method"] == "workspace/applyEdit"
                    && edit_targets(&message["params"]["edit"], uri) =>
            {
                Some(message.clone())
            }
            _ => None,
        })
        .collect()
}

/// How many diagnostic publications the server has sent for `uri`.
fn diagnostics_count(client: &client_pump::ClientPump, uri: &str) -> usize {
    client
        .server
        .notifications
        .iter()
        .filter(|message| {
            message["method"] == "textDocument/publishDiagnostics"
                && message["params"]["uri"] == uri
        })
        .count()
}

/// The most recent diagnostics the server published for `uri`.
fn latest_diagnostics(client: &client_pump::ClientPump, uri: &str) -> Vec<Value> {
    client
        .server
        .notifications
        .iter()
        .rev()
        .find(|message| {
            message["method"] == "textDocument/publishDiagnostics"
                && message["params"]["uri"] == uri
        })
        .and_then(|message| message["params"]["diagnostics"].as_array().cloned())
        .unwrap_or_default()
}

/// Apply one change and wait for the diagnostics publication it triggers.
fn change_and_wait_diagnostics(
    client: &mut client_pump::ClientPump,
    uri: &str,
    text: &str,
) -> Vec<Value> {
    let before = diagnostics_count(client, uri);
    let frame = client.editor.edit(uri, text);
    client.send(frame);
    client.until(|client| diagnostics_count(client, uri) > before);
    latest_diagnostics(client, uri)
}

/// Start a Plain commit draft with a preopened commit buffer.
fn preopened_commit(
    repo: &fixtures::RepoFixture,
) -> (client_pump::ClientPump, String, String, PathBuf) {
    let mut client = plain_commit_client(repo);
    let status_uri = open_plain_status(&mut client, repo);
    let draft_path = repo.path().join(".git/COMMIT_EDITMSG");
    let draft_uri = uri_from_path(&draft_path)
        .expect("native path has a file URI")
        .as_str()
        .to_owned();
    let frame = client.editor.open(&draft_uri, "Previous commit message\n");
    client.send(frame);
    start_plain_commit(&mut client, &status_uri, &draft_uri, &draft_path);
    // Wait until the template echo is processed so lint publications for later
    // edits cannot race the draft's attach publication.
    wait_draft_args(&mut client, &draft_uri);
    (client, status_uri, draft_uri, draft_path)
}

#[test]
fn signoff_is_pushed_as_a_versioned_apply_edit_and_stays_idempotent() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("initial", [("f.txt", "before\n")])
        .modify_standard()
        .build();
    let (mut client, _status_uri, draft_uri, draft_path) = preopened_commit(&repo);
    let template = fs::read_to_string(&draft_path).expect("commit template");

    // A real body sits above Git's retained comment block.
    let body = format!("Subject line\n\nBody paragraph.\n{template}");
    let diagnostics = change_and_wait_diagnostics(&mut client, &draft_uri, &body);
    assert!(
        diagnostics.is_empty(),
        "the body is clean: {diagnostics:#?}"
    );
    let confirm = wait_draft_args(&mut client, &draft_uri);

    let edits_before = draft_apply_edits(&client, &draft_uri).len();
    let response = run_command(
        &mut client,
        json!({
            "command": "commit-message.add-signoff",
            "runId": confirm["runId"],
            "uri": draft_uri,
            "version": confirm["version"],
        }),
    );
    assert!(
        response["error"].is_null(),
        "add-signoff failed: {response}"
    );
    client.until(|client| draft_apply_edits(client, &draft_uri).len() > edits_before);
    let push = draft_apply_edits(&client, &draft_uri)
        .pop()
        .expect("a signoff push");
    let new_text = push["params"]["edit"]["documentChanges"][0]["edits"][0]["newText"]
        .as_str()
        .expect("whole-document text")
        .to_owned();
    let expected = format!(
        "Subject line\n\nBody paragraph.\n\nSigned-off-by: {TEST_IDENT}\n\n{}",
        template.trim_start_matches('\n')
    );
    assert_eq!(new_text, expected, "body and comments are preserved");
    assert_eq!(
        client.editor.text(&draft_uri),
        new_text,
        "the client applied exactly the pushed text"
    );
    let signed_confirm = wait_draft_args(&mut client, &draft_uri);
    assert_ne!(
        signed_confirm["version"], confirm["version"],
        "the signoff advanced the synchronized version"
    );

    // Repeating the command with the new version pushes nothing.
    let edits_before = draft_apply_edits(&client, &draft_uri).len();
    let response = run_command(
        &mut client,
        json!({
            "command": "commit-message.add-signoff",
            "runId": signed_confirm["runId"],
            "uri": draft_uri,
            "version": signed_confirm["version"],
        }),
    );
    assert!(
        response["error"].is_null(),
        "repeat signoff failed: {response}"
    );
    assert_eq!(
        draft_apply_edits(&client, &draft_uri).len(),
        edits_before,
        "a present trailer is not duplicated"
    );
    assert_eq!(
        client
            .editor
            .text(&draft_uri)
            .matches(&format!("Signed-off-by: {TEST_IDENT}"))
            .count(),
        1,
        "exactly one signoff trailer"
    );
    client.finish();
}

#[test]
fn each_commit_lint_rule_publishes_on_the_draft_uri() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("initial", [("f.txt", "before\n")])
        .modify_standard()
        .build();
    let (mut client, _status_uri, draft_uri, _draft_path) = preopened_commit(&repo);
    let cases = [
        ("x".repeat(60), "Summary line is longer than 50 characters"),
        (
            "Summary\nbody on the second line\n".to_string(),
            "Second line must be blank",
        ),
        (
            format!("Summary\n\n{}\n", "b".repeat(73)),
            "Body line is longer than 72 characters",
        ),
        (
            "Summary\n\nSigned-off-by Test User\n".to_string(),
            "Malformed trailer; expected `Token: value`",
        ),
        (
            "Summary\n\n<<<<<<< HEAD\n".to_string(),
            "Unresolved conflict marker",
        ),
    ];
    for (text, expected) in cases {
        let diagnostics = change_and_wait_diagnostics(&mut client, &draft_uri, &text);
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic["message"] == expected),
            "expected {expected:?} for {text:?}; got {diagnostics:#?}"
        );
    }
    client.finish();
}

#[test]
fn a_clean_message_has_no_lint_and_closing_clears_it() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("initial", [("f.txt", "before\n")])
        .modify_standard()
        .build();
    let (mut client, _status_uri, draft_uri, draft_path) = preopened_commit(&repo);
    let clean = format!("Clean summary\n\nBody under the limit.\n\nSigned-off-by: {TEST_IDENT}\n");
    let diagnostics = change_and_wait_diagnostics(&mut client, &draft_uri, &clean);
    assert!(
        diagnostics.is_empty(),
        "valid trailers are clean: {diagnostics:#?}"
    );

    let dirty = "This summary line is deliberately longer than fifty characters.\n";
    let diagnostics = change_and_wait_diagnostics(&mut client, &draft_uri, dirty);
    assert!(!diagnostics.is_empty(), "the dirty edit is flagged");

    fs::write(&draft_path, &clean).expect("write the saved message");
    let before_close = diagnostics_count(&client, &draft_uri);
    let save = client.editor.save(&draft_uri);
    client.send(save);
    let close = client.editor.close(&draft_uri);
    client.send(close);
    client.until(|client| diagnostics_count(client, &draft_uri) > before_close);
    assert!(
        latest_diagnostics(&client, &draft_uri).is_empty(),
        "closing the draft clears its diagnostics"
    );

    let deadline = Instant::now() + Duration::from_secs(20);
    while repo.git(&["log", "-1", "--format=%B"]).trim() != clean.trim() {
        assert!(
            Instant::now() < deadline,
            "the clean saved message must still commit"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    client.finish();
}

#[test]
fn cancelling_the_commit_draft_clears_its_diagnostics() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("initial", [("f.txt", "before\n")])
        .modify_standard()
        .build();
    let (mut client, _status_uri, draft_uri, _draft_path) = preopened_commit(&repo);
    let dirty = "This summary line is deliberately longer than fifty characters.\n";
    let diagnostics = change_and_wait_diagnostics(&mut client, &draft_uri, dirty);
    assert!(!diagnostics.is_empty(), "the dirty edit is flagged");

    let confirm = wait_draft_args(&mut client, &draft_uri);
    let before_cancel = diagnostics_count(&client, &draft_uri);
    let response = run_command(
        &mut client,
        json!({
            "command": "common.cancel",
            "runId": confirm["runId"],
            "uri": draft_uri,
            "version": confirm["version"],
        }),
    );
    assert!(response["error"].is_null(), "cancel failed: {response}");
    client.until(|client| diagnostics_count(client, &draft_uri) > before_cancel);
    assert!(
        latest_diagnostics(&client, &draft_uri).is_empty(),
        "cancelling the draft clears its diagnostics"
    );
    client.finish();
}
