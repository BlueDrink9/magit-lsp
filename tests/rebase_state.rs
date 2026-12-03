use magit_lsp_test_support as common;

use common::{git, write};
use common::{message_texts, RepoFixture, TestSession, WIDE_VIEWPORT};
use magit_lsp::config::Profile;
use magit_lsp::git::{
    AmState, BisectState, CherryPickState, ConflictState, GitRepo, MergeState, RebaseState,
    RevertState,
};
use tempfile::TempDir;

fn repo() -> TempDir {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-b", "main"]);
    git(dir.path(), &["config", "user.name", "Test"]);
    git(dir.path(), &["config", "user.email", "test@example.com"]);
    write(&dir.path().join("file"), "base\n");
    git(dir.path(), &["add", "file"]);
    git(dir.path(), &["commit", "-m", "base"]);
    dir
}

fn conflicting_history(dir: &std::path::Path) {
    git(dir, &["checkout", "-b", "topic"]);
    write(&dir.join("file"), "topic\n");
    git(dir, &["commit", "-am", "topic"]);
    git(dir, &["checkout", "main"]);
    write(&dir.join("file"), "main\n");
    git(dir, &["commit", "-am", "main"]);
}

fn failed_git(dir: &std::path::Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "git {:?} unexpectedly succeeded",
        args
    );
}

#[test]
fn real_operations_distinguish_rebase_cherry_pick_revert_and_am() {
    let dir = repo();
    conflicting_history(dir.path());
    let main_commit = git(dir.path(), &["rev-parse", "main"]).trim().to_owned();
    let topic_commit = git(dir.path(), &["rev-parse", "topic"]).trim().to_owned();
    let repo = GitRepo::open(dir.path()).unwrap();
    assert_eq!(repo.rebase_state().unwrap(), None);

    git(dir.path(), &["checkout", "topic"]);
    failed_git(dir.path(), &["rebase", "main"]);
    assert!(repo.rebase_state().unwrap().unwrap().conflicted);
    git(dir.path(), &["rebase", "--abort"]);

    git(dir.path(), &["checkout", "main"]);
    failed_git(dir.path(), &["cherry-pick", &topic_commit]);
    assert_eq!(repo.rebase_state().unwrap(), None);
    assert_eq!(
        repo.cherry_pick_state().unwrap(),
        Some(CherryPickState { conflicted: true })
    );
    assert_eq!(repo.revert_state().unwrap(), None);
    git(dir.path(), &["cherry-pick", "--abort"]);
    assert_eq!(repo.cherry_pick_state().unwrap(), None);

    write(&dir.path().join("file"), "later\n");
    git(dir.path(), &["commit", "-am", "later"]);
    failed_git(dir.path(), &["revert", "--no-edit", &main_commit]);
    assert!(dir.path().join(".git/REVERT_HEAD").exists());
    assert_eq!(repo.rebase_state().unwrap(), None);
    assert_eq!(
        repo.revert_state().unwrap(),
        Some(RevertState { conflicted: true })
    );
    assert_eq!(repo.cherry_pick_state().unwrap(), None);
    git(dir.path(), &["revert", "--abort"]);
    assert_eq!(repo.revert_state().unwrap(), None);

    let patch = std::process::Command::new("git")
        .args(["format-patch", "--stdout", "main..topic"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(patch.status.success());
    std::fs::write(dir.path().join("patch"), patch.stdout).unwrap();
    failed_git(dir.path(), &["am", "--3way", "patch"]);
    assert_eq!(repo.rebase_state().unwrap(), None);
    assert_eq!(
        repo.paused_state().unwrap(),
        Some(ConflictState::Am(AmState { conflicted: true }))
    );
    let status = repo.status_listing().unwrap();
    assert_eq!(
        repo.paused_state_from_status(&status).unwrap(),
        Some(ConflictState::Am(AmState { conflicted: true }))
    );
    git(dir.path(), &["am", "--abort"]);
    assert_eq!(repo.paused_state().unwrap(), None);
}

#[test]
fn paused_owner_attributes_one_operation_including_am() {
    let dir = repo();
    conflicting_history(dir.path());
    let main_commit = git(dir.path(), &["rev-parse", "main"]).trim().to_owned();
    let topic_commit = git(dir.path(), &["rev-parse", "topic"]).trim().to_owned();
    let repo = GitRepo::open(dir.path()).unwrap();
    assert_eq!(repo.paused_state().unwrap(), None);

    git(dir.path(), &["checkout", "topic"]);
    failed_git(dir.path(), &["rebase", "main"]);
    assert_eq!(
        repo.paused_state().unwrap(),
        Some(ConflictState::Rebase(RebaseState { conflicted: true }))
    );
    git(dir.path(), &["rebase", "--abort"]);

    git(dir.path(), &["checkout", "main"]);
    failed_git(dir.path(), &["merge", "topic"]);
    assert_eq!(
        repo.paused_state().unwrap(),
        Some(ConflictState::Merge(MergeState { conflicted: true }))
    );
    git(dir.path(), &["merge", "--abort"]);

    failed_git(dir.path(), &["cherry-pick", &topic_commit]);
    assert_eq!(
        repo.paused_state().unwrap(),
        Some(ConflictState::CherryPick(CherryPickState {
            conflicted: true
        }))
    );
    git(dir.path(), &["cherry-pick", "--abort"]);

    write(&dir.path().join("file"), "later\n");
    git(dir.path(), &["commit", "-am", "later"]);
    failed_git(dir.path(), &["revert", "--no-edit", &main_commit]);
    assert_eq!(
        repo.paused_state().unwrap(),
        Some(ConflictState::Revert(RevertState { conflicted: true }))
    );
    git(dir.path(), &["revert", "--abort"]);

    let patch = std::process::Command::new("git")
        .args(["format-patch", "--stdout", "main..topic"])
        .current_dir(dir.path())
        .output()
        .unwrap();
    assert!(patch.status.success());
    std::fs::write(dir.path().join("patch"), patch.stdout).unwrap();
    failed_git(dir.path(), &["am", "--3way", "patch"]);
    assert_eq!(
        repo.paused_state().unwrap(),
        Some(ConflictState::Am(AmState { conflicted: true }))
    );
    assert_eq!(repo.rebase_state().unwrap(), None);
    git(dir.path(), &["am", "--abort"]);
    assert_eq!(repo.paused_state().unwrap(), None);
}

#[test]
fn status_view_surfaces_paused_sequencer_owner_with_conflict_flag() {
    let dir = repo();
    conflicting_history(dir.path());
    let topic_commit = git(dir.path(), &["rev-parse", "topic"]).trim().to_owned();
    git(dir.path(), &["checkout", "main"]);
    let mut test = TestSession::new(dir.path().to_string_lossy(), Profile::Standard);
    test.open_status_view(WIDE_VIEWPORT);
    assert!(test.tree().node("section:cherry-pick").is_none());
    failed_git(dir.path(), &["cherry-pick", &topic_commit]);
    test.refresh();
    {
        let tree = test.tree();
        let section = tree
            .node("section:cherry-pick")
            .expect("cherry-pick section");
        assert_eq!(section.kind, magit_lsp::tree::NodeKind::Section);
        assert_eq!(section.section.as_deref(), Some("cherry-pick"));
        assert!(
            tree.lines[section.start_line].contains("(conflicted)"),
            "cherry-pick conflict flag missing: {}",
            tree.lines[section.start_line]
        );
    }
    git(dir.path(), &["cherry-pick", "--abort"]);
    test.refresh();
    assert!(test.tree().node("section:cherry-pick").is_none());

    let merge_dir = repo();
    conflicting_history(merge_dir.path());
    git(merge_dir.path(), &["checkout", "main"]);
    let mut merge_test = TestSession::new(merge_dir.path().to_string_lossy(), Profile::Standard);
    merge_test.open_status_view(WIDE_VIEWPORT);
    failed_git(merge_dir.path(), &["merge", "topic"]);
    merge_test.refresh();
    {
        let tree = merge_test.tree();
        let section = tree.node("section:merge").expect("merge section");
        assert_eq!(section.section.as_deref(), Some("merge"));
        assert!(
            tree.lines[section.start_line].contains("(conflicted)"),
            "merge conflict flag missing: {}",
            tree.lines[section.start_line]
        );
    }
    git(merge_dir.path(), &["merge", "--abort"]);
    merge_test.refresh();
    assert!(merge_test.tree().node("section:merge").is_none());

    let revert_dir = repo();
    conflicting_history(revert_dir.path());
    let main_commit = git(revert_dir.path(), &["rev-parse", "main"])
        .trim()
        .to_owned();
    git(revert_dir.path(), &["checkout", "main"]);
    write(&revert_dir.path().join("file"), "later\n");
    git(revert_dir.path(), &["commit", "-am", "later"]);
    let mut revert_test = TestSession::new(revert_dir.path().to_string_lossy(), Profile::Standard);
    revert_test.open_status_view(WIDE_VIEWPORT);
    failed_git(revert_dir.path(), &["revert", "--no-edit", &main_commit]);
    revert_test.refresh();
    {
        let tree = revert_test.tree();
        let section = tree.node("section:revert").expect("revert section");
        assert_eq!(section.section.as_deref(), Some("revert"));
        assert!(
            tree.lines[section.start_line].contains("(conflicted)"),
            "revert conflict flag missing: {}",
            tree.lines[section.start_line]
        );
    }
    git(revert_dir.path(), &["revert", "--abort"]);
    revert_test.refresh();
    assert!(revert_test.tree().node("section:revert").is_none());

    let am_dir = repo();
    conflicting_history(am_dir.path());
    let patch = std::process::Command::new("git")
        .args(["format-patch", "--stdout", "main..topic"])
        .current_dir(am_dir.path())
        .output()
        .unwrap();
    assert!(patch.status.success());
    std::fs::write(am_dir.path().join("patch"), patch.stdout).unwrap();
    git(am_dir.path(), &["checkout", "main"]);
    let mut am_test = TestSession::new(am_dir.path().to_string_lossy(), Profile::Standard);
    am_test.open_status_view(WIDE_VIEWPORT);
    failed_git(am_dir.path(), &["am", "--3way", "patch"]);
    am_test.refresh();
    {
        let tree = am_test.tree();
        let section = tree.node("section:am").expect("am section");
        assert_eq!(section.kind, magit_lsp::tree::NodeKind::Section);
        assert_eq!(section.section.as_deref(), Some("am"));
        assert!(
            tree.lines[section.start_line].contains("(conflicted)"),
            "am conflict flag missing: {}",
            tree.lines[section.start_line]
        );
    }
    git(am_dir.path(), &["am", "--abort"]);
    am_test.refresh();
    assert!(am_test.tree().node("section:am").is_none());
}

#[test]
fn bisect_state_tracks_active_workflow_without_touching_paused_state() {
    let dir = repo();
    write(&dir.path().join("file"), "second\n");
    git(dir.path(), &["commit", "-am", "second"]);
    write(&dir.path().join("file"), "third\n");
    git(dir.path(), &["commit", "-am", "third"]);
    let root = git(dir.path(), &["rev-list", "--max-parents=0", "HEAD"])
        .trim()
        .to_owned();
    let repo = GitRepo::open(dir.path()).unwrap();
    assert_eq!(repo.bisect_state().unwrap(), None);

    git(dir.path(), &["bisect", "start"]);
    git(dir.path(), &["bisect", "bad", "HEAD"]);
    git(dir.path(), &["bisect", "good", &root]);
    assert_eq!(
        repo.bisect_state().unwrap(),
        Some(BisectState { conflicted: false })
    );
    let status = repo.status_listing().unwrap();
    assert_eq!(
        repo.bisect_state_from_status(&status).unwrap(),
        Some(BisectState { conflicted: false })
    );
    assert_eq!(repo.paused_state().unwrap(), None);
    assert_eq!(repo.paused_state_from_status(&status).unwrap(), None);

    git(dir.path(), &["bisect", "reset"]);
    assert_eq!(repo.bisect_state().unwrap(), None);
}

#[test]
fn status_view_surfaces_bisect_section_until_reset() {
    let dir = repo();
    write(&dir.path().join("file"), "second\n");
    git(dir.path(), &["commit", "-am", "second"]);
    write(&dir.path().join("file"), "third\n");
    git(dir.path(), &["commit", "-am", "third"]);
    let root = git(dir.path(), &["rev-list", "--max-parents=0", "HEAD"])
        .trim()
        .to_owned();
    let mut test = TestSession::new(dir.path().to_string_lossy(), Profile::Standard);
    test.open_status_view(WIDE_VIEWPORT);
    assert!(test.tree().node("section:bisect").is_none());

    git(dir.path(), &["bisect", "start"]);
    git(dir.path(), &["bisect", "bad", "HEAD"]);
    git(dir.path(), &["bisect", "good", &root]);
    test.refresh();
    {
        let tree = test.tree();
        let section = tree.node("section:bisect").expect("bisect section");
        assert_eq!(section.kind, magit_lsp::tree::NodeKind::Section);
        assert_eq!(section.section.as_deref(), Some("bisect"));
        assert!(
            tree.lines[section.start_line].contains("Bisecting"),
            "bisect section label missing: {}",
            tree.lines[section.start_line]
        );
        assert!(
            !tree.lines[section.start_line].contains("(conflicted)"),
            "clean bisect flagged as conflicted: {}",
            tree.lines[section.start_line]
        );
    }

    git(dir.path(), &["bisect", "reset"]);
    test.refresh();
    assert!(test.tree().node("section:bisect").is_none());
}

#[test]
fn apply_rebase_detected_and_linked_worktree_state_isolated() {
    let dir = repo();
    conflicting_history(dir.path());
    let linked = dir.path().join("linked");
    git(
        dir.path(),
        &[
            "worktree",
            "add",
            "-b",
            "other",
            linked.to_str().unwrap(),
            "main",
        ],
    );
    let main_repo = GitRepo::open(dir.path()).unwrap();
    let linked_repo = GitRepo::open(&linked).unwrap();
    assert_eq!(main_repo.rebase_state().unwrap(), None);
    assert_eq!(linked_repo.rebase_state().unwrap(), None);

    git(dir.path(), &["checkout", "topic"]);
    failed_git(dir.path(), &["rebase", "--apply", "main"]);
    assert!(main_repo.rebase_state().unwrap().unwrap().conflicted);
    assert_eq!(linked_repo.rebase_state().unwrap(), None);
    git(dir.path(), &["rebase", "--abort"]);
}

#[test]
fn rebase_operations_guard_idle_and_handle_conflict_skip_abort_and_continue() {
    let dir = repo();
    let idle = GitRepo::open(dir.path()).unwrap();
    assert!(idle
        .rebase_continue()
        .unwrap_err()
        .to_string()
        .contains("No rebase operation"));
    assert!(idle.rebase_skip().is_err());
    assert!(idle.rebase_abort().is_err());
    assert_eq!(
        git(dir.path(), &["rev-parse", "HEAD"]).trim(),
        git(dir.path(), &["rev-parse", "main"]).trim()
    );

    conflicting_history(dir.path());
    git(dir.path(), &["checkout", "topic"]);
    failed_git(dir.path(), &["rebase", "main"]);
    let active = GitRepo::open(dir.path()).unwrap();
    assert!(active.rebase_continue().is_err());
    assert!(active.rebase_state().unwrap().is_some());
    active.rebase_abort().unwrap();
    assert_eq!(active.rebase_state().unwrap(), None);

    failed_git(dir.path(), &["rebase", "main"]);
    write(&dir.path().join("file"), "resolved\n");
    git(dir.path(), &["add", "file"]);
    active.rebase_continue().unwrap();
    assert_eq!(active.rebase_state().unwrap(), None);

    let skip_dir = repo();
    conflicting_history(skip_dir.path());
    git(skip_dir.path(), &["checkout", "topic"]);
    failed_git(skip_dir.path(), &["rebase", "main"]);
    let skip_repo = GitRepo::open(skip_dir.path()).unwrap();
    assert!(skip_repo.rebase_state().unwrap().unwrap().conflicted);
    skip_repo.rebase_skip().unwrap();
    assert_eq!(skip_repo.rebase_state().unwrap(), None);
}

#[test]
fn command_failures_report_messages_preserve_state_and_keep_caller_usable() {
    use magit_lsp::protocol::Effect;

    let (idle_dir, _) = RepoFixture::new()
        .commit("base", [("file", "base\n")])
        .build();
    let idle_head = git(idle_dir.path(), &["rev-parse", "HEAD"]);
    let idle_index = git(idle_dir.path(), &["write-tree"]);
    let (mut idle, _) = TestSession::open_status_at(&idle_dir, Profile::Standard, WIDE_VIEWPORT);
    idle.ack();
    let caller = idle.view_id().to_string();
    let result = idle.invoke("rebase.continue");
    assert!(message_texts(&result.effects)
        .iter()
        .any(|text| text.contains("No rebase operation")));
    assert!(result
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::Message { .. })));
    assert_eq!(git(idle_dir.path(), &["rev-parse", "HEAD"]), idle_head);
    assert_eq!(git(idle_dir.path(), &["write-tree"]), idle_index);
    assert_eq!(idle.view_id(), caller);
    assert!(idle.session().views().get(&caller).is_some());

    let (conflict_dir, _) = RepoFixture::new()
        .commit("base", [("file", "base\n")])
        .build();
    git(conflict_dir.path(), &["checkout", "-b", "topic"]);
    write(&conflict_dir.path().join("file"), "topic\n");
    git(conflict_dir.path(), &["commit", "-am", "topic"]);
    git(conflict_dir.path(), &["checkout", "main"]);
    write(&conflict_dir.path().join("file"), "main\n");
    git(conflict_dir.path(), &["commit", "-am", "main"]);
    git(conflict_dir.path(), &["checkout", "topic"]);
    let topic = git(conflict_dir.path(), &["rev-parse", "topic"]);
    let main = git(conflict_dir.path(), &["rev-parse", "main"]);
    failed_git(conflict_dir.path(), &["rebase", "main"]);
    let head = git(conflict_dir.path(), &["rev-parse", "HEAD"]);
    let index = git(conflict_dir.path(), &["ls-files", "-u"]);
    let conflicted = git(conflict_dir.path(), &["status", "--porcelain"]);
    let (mut test, _) =
        TestSession::open_status_at(&conflict_dir, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let caller = test.view_id().to_string();
    let result = test.invoke("rebase.continue");
    assert!(message_texts(&result.effects)
        .iter()
        .any(|text| !text.trim().is_empty()));
    assert!(result
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::Message { .. })));
    assert_eq!(git(conflict_dir.path(), &["rev-parse", "HEAD"]), head);
    assert_eq!(git(conflict_dir.path(), &["ls-files", "-u"]), index);
    assert_eq!(
        git(conflict_dir.path(), &["status", "--porcelain"]),
        conflicted
    );
    assert_eq!(
        git(conflict_dir.path(), &["rev-parse", "topic"]).trim(),
        topic.trim()
    );
    assert_eq!(
        git(conflict_dir.path(), &["rev-parse", "main"]).trim(),
        main.trim()
    );
    assert!(GitRepo::open(conflict_dir.path())
        .unwrap()
        .rebase_state()
        .unwrap()
        .is_some());
    assert_eq!(test.view_id(), caller);
    assert!(test.session().views().get(&caller).is_some());
    let usable = test.invoke("common.refresh");
    assert!(!usable
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::Message { .. })));
}

#[test]
fn status_tree_tracks_rebase_operations_and_retires_state() {
    let dir = repo();
    conflicting_history(dir.path());
    git(dir.path(), &["checkout", "topic"]);
    let mut test = TestSession::new(dir.path().to_string_lossy(), Profile::Standard);
    test.open_status_view(WIDE_VIEWPORT);
    assert!(test.tree().node("section:rebase").is_none());
    failed_git(dir.path(), &["rebase", "main"]);
    test.refresh();
    let assert_state = |test: &TestSession, conflicted: bool| {
        let tree = test.tree();
        let section = tree.node("section:rebase").expect("rebase section");
        assert_eq!(section.kind, magit_lsp::tree::NodeKind::Section);
        assert_eq!(section.section.as_deref(), Some("rebase"));
        let operation = |name: &str| tree.node(&format!("rebase:{name}")).unwrap();
        assert_eq!(
            operation("continue").section.as_deref(),
            Some(if conflicted {
                "unavailable"
            } else {
                "continue"
            })
        );
        assert_eq!(operation("skip").section.as_deref(), Some("skip"));
        assert_eq!(operation("abort").section.as_deref(), Some("abort"));
    };
    assert_state(&test, true);
    write(&dir.path().join("file"), "resolved\n");
    git(dir.path(), &["add", "file"]);
    test.refresh();
    assert_state(&test, false);
    test.invoke("rebase.continue");
    test.refresh();
    assert!(test.tree().node("section:rebase").is_none());

    let aborted = repo();
    conflicting_history(aborted.path());
    git(aborted.path(), &["checkout", "topic"]);
    failed_git(aborted.path(), &["rebase", "main"]);
    let mut abort_test = TestSession::new(aborted.path().to_string_lossy(), Profile::Standard);
    abort_test.open_status_view(WIDE_VIEWPORT);
    assert_state(&abort_test, true);
    abort_test.invoke("rebase.abort");
    abort_test.refresh();
    assert!(abort_test.tree().node("section:rebase").is_none());
}
