use magit_lsp_test_support as common;

use common::{git, write, RepoFixture};
use magit_lsp::git::{ConflictState, GitFailure, GitRepo, NetworkOutcome, RebaseState};
use magit_lsp::Error;
use std::cell::Cell;
use std::path::Path;
use tempfile::TempDir;

fn repo_with_remote() -> (RepoFixture, TempDir, GitRepo) {
    let (fixture, repo) = RepoFixture::new()
        .commit("init", [("file", "base\n")])
        .build();
    let bare = TempDir::new().expect("bare remote");
    git(bare.path(), &["init", "--bare", "-q"]);
    fixture.git(&[
        "remote",
        "add",
        "origin",
        bare.path().to_str().expect("utf8 remote"),
    ]);
    (fixture, bare, repo)
}

/// Everything a refused or cancelled operation must leave untouched.
fn snapshot(dir: &Path) -> (String, String, String, String, Vec<u8>) {
    (
        git(dir, &["status", "--porcelain"]),
        git(dir, &["rev-parse", "HEAD"]),
        git(dir, &["write-tree"]),
        git(dir, &["for-each-ref"]),
        std::fs::read(dir.join("file")).expect("tracked file"),
    )
}

#[test]
fn seam_distinguishes_clean_refused_and_conflicted_results() {
    let (_fixture, _bare, repo) = repo_with_remote();

    assert_eq!(
        repo.network_operation("origin", || repo.prune_remote("origin"))
            .unwrap(),
        NetworkOutcome::Clean
    );

    match repo
        .network_operation("nosuch", || repo.prune_remote("nosuch"))
        .unwrap()
    {
        NetworkOutcome::Refused(user) => {
            assert!(
                user.summary.starts_with("`git remote` failed."),
                "a Git refusal keeps map_git_failure's summary: {}",
                user.summary
            );
            assert!(
                user.hint.is_some(),
                "a refusal carries a next-step hint: {user:?}"
            );
        }
        other => panic!("expected a refusal, got {other:?}"),
    }

    let auth = GitFailure {
        exit_code: 128,
        stderr: "fatal: Authentication failed for 'https://example.invalid/repo.git'".into(),
        args: vec!["fetch".into(), "origin".into()],
        subcommand: "fetch".into(),
        warning: None,
    };
    match repo
        .network_operation("origin", || Err(Error::git(auth)))
        .unwrap()
    {
        NetworkOutcome::Refused(user) => {
            assert_eq!(user.summary, "Git could not authenticate with the remote.");
            assert!(
                user.hint.is_some(),
                "an auth refusal carries a hint: {user:?}"
            );
        }
        other => panic!("expected a refusal, got {other:?}"),
    }

    let ran = Cell::new(false);
    match repo
        .network_operation("--upload-pack=evil", || {
            ran.set(true);
            Ok(())
        })
        .unwrap()
    {
        NetworkOutcome::Refused(user) => {
            assert!(
                user.summary.contains("cannot begin with '-'"),
                "{}",
                user.summary
            );
            assert!(
                user.hint.is_some(),
                "an option-like refusal carries a hint: {user:?}"
            );
        }
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert!(
        !ran.get(),
        "option-like input must be refused before the operation runs"
    );
}

#[test]
fn refusal_and_cancellation_preserve_worktree_state() {
    let (fixture, _bare, repo) = repo_with_remote();
    write(&fixture.path().join("file"), "changed\n");
    write(&fixture.path().join("untracked"), "keep\n");
    fixture.git(&["add", "file"]);
    let before = snapshot(fixture.path());

    let refused = repo
        .network_operation("nosuch", || repo.prune_remote("nosuch"))
        .unwrap();
    assert!(matches!(refused, NetworkOutcome::Refused(_)), "{refused:?}");
    assert_eq!(
        snapshot(fixture.path()),
        before,
        "a refusal must leave the worktree, index and refs identical"
    );

    let refused = repo.network_operation("-x", || Ok(())).unwrap();
    assert!(matches!(refused, NetworkOutcome::Refused(_)), "{refused:?}");
    assert_eq!(
        snapshot(fixture.path()),
        before,
        "an option-like refusal must leave state identical"
    );

    let cancelled = repo.network_operation("origin", || {
        Err(Error::new(
            "git command was cancelled; process reap is incomplete",
        ))
    });
    assert!(
        cancelled.is_err(),
        "cancellation must propagate instead of becoming an outcome"
    );
    assert_eq!(
        snapshot(fixture.path()),
        before,
        "cancellation must not leave a partial application"
    );
}

fn conflicting_history() -> (RepoFixture, GitRepo) {
    let (fixture, repo) = RepoFixture::new()
        .commit("base", [("file", "base\n")])
        .build();
    fixture.git(&["checkout", "-b", "topic"]);
    write(&fixture.path().join("file"), "topic\n");
    fixture.git(&["commit", "-am", "topic"]);
    fixture.git(&["checkout", "main"]);
    write(&fixture.path().join("file"), "main\n");
    fixture.git(&["commit", "-am", "main"]);
    fixture.git(&["checkout", "topic"]);
    (fixture, repo)
}

fn start_conflicted_rebase(fixture: &RepoFixture) {
    let output = std::process::Command::new("git")
        .args(["rebase", "main"])
        .current_dir(fixture.path())
        .output()
        .expect("run git rebase");
    assert!(
        !output.status.success(),
        "the rebase fixture must stop with a conflict"
    );
}

#[test]
fn seam_reports_the_same_result_as_the_direct_conflict_detector() {
    let (fixture, repo) = conflicting_history();
    start_conflicted_rebase(&fixture);

    let direct = repo.rebase_state().unwrap();
    assert_eq!(direct, Some(RebaseState { conflicted: true }));
    let via_seam = repo.network_operation("origin", || Ok(())).unwrap();
    assert_eq!(
        via_seam,
        NetworkOutcome::Conflicted(ConflictState::Rebase(direct.unwrap()))
    );

    let conflict = GitFailure {
        exit_code: 1,
        stderr: "CONFLICT (content): Merge conflict in file".into(),
        args: vec!["pull".into()],
        subcommand: "pull".into(),
        warning: None,
    };
    let via_seam = repo
        .network_operation("origin", || Err(Error::git(conflict)))
        .unwrap();
    assert_eq!(
        via_seam,
        NetworkOutcome::Conflicted(ConflictState::Rebase(RebaseState { conflicted: true })),
        "a failed operation that left conflicts is conflicted, not refused"
    );

    repo.rebase_abort().unwrap();
    assert_eq!(repo.rebase_state().unwrap(), None);
    let clean = repo.network_operation("origin", || Ok(())).unwrap();
    assert_eq!(clean, NetworkOutcome::Clean);
}
