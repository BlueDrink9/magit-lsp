use super::*;

use serde_json::json;
use std::path::Path;
use tempfile::TempDir;

/// Status, HEAD, refs and the tracked file's bytes: everything a refused push
/// must leave untouched.
fn snapshot(dir: &Path) -> (String, String, String, Vec<u8>) {
    (
        git(dir, &["status", "--porcelain"]),
        git(dir, &["rev-parse", "HEAD"]),
        git(dir, &["for-each-ref"]),
        std::fs::read(dir.join("file.txt")).expect("tracked file"),
    )
}

/// A local bare remote, so the tests stay offline.
fn bare_remote() -> TempDir {
    let dir = TempDir::new().expect("bare remote");
    git(dir.path(), &["init", "--bare", "-q"]);
    dir
}

fn remote_url(remote: &TempDir) -> String {
    remote.path().to_str().expect("utf8 remote").to_owned()
}

/// A repository whose `main` tracks `origin/main` on a local bare remote.
fn repo_tracking_bare_remote() -> (RepoFixture, TempDir) {
    let (tmp, _) = RepoFixture::new()
        .commit("init", [("file.txt", "base\n")])
        .build();
    let origin = bare_remote();
    tmp.git(&["remote", "add", "origin", &remote_url(&origin)]);
    tmp.git(&["push", "-u", "-q", "origin", "main"]);
    (tmp, origin)
}

#[test]
fn push_to_upstream_reports_clean_and_advances_the_remote_ref() {
    let (tmp, origin) = repo_tracking_bare_remote();
    write(&tmp.path().join("file.txt"), "second\n");
    tmp.git(&["add", "file.txt"]);
    tmp.git(&["commit", "-qm", "second"]);
    let head = tmp.git(&["rev-parse", "HEAD"]);
    let before = git(origin.path(), &["rev-parse", "refs/heads/main"]);
    assert_ne!(before, head, "the fixture starts with an unpushed commit");

    let (mut test, _) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    test.ui().reply_confirm(true);
    let result = test.invoke_ui("push.to-upstream");

    assert!(
        message_texts(&result.effects).contains(&"Pushed main to origin/main"),
        "{:?}",
        result.effects
    );
    assert!(
        result.render.is_some(),
        "a clean push refreshes the status view"
    );
    assert_eq!(
        git(origin.path(), &["rev-parse", "refs/heads/main"]),
        head,
        "the push must advance the remote branch"
    );
}

#[test]
fn push_refusal_keeps_the_seam_hint_and_both_histories() {
    let (tmp, origin) = repo_tracking_bare_remote();
    // Advance the remote with a commit the local branch does not contain.
    write(&tmp.path().join("file.txt"), "remote\n");
    tmp.git(&["commit", "-qam", "remote"]);
    tmp.git(&["push", "-q", "origin", "main"]);
    let remote_head = git(origin.path(), &["rev-parse", "refs/heads/main"]);
    // Rewind and diverge locally, so the push is a non-fast-forward.
    tmp.git(&["reset", "--hard", "HEAD^"]);
    write(&tmp.path().join("file.txt"), "local\n");
    tmp.git(&["commit", "-qam", "local"]);
    let local_head = tmp.git(&["rev-parse", "HEAD"]);
    let before = snapshot(tmp.path());

    let (mut test, _) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    test.ui().reply_confirm(true);
    let result = test.invoke_ui("push.to-upstream");

    let (text, hint) = result
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Message {
                level: MessageLevel::Warn,
                text,
                hint,
                ..
            } => Some((text, hint)),
            _ => None,
        })
        .expect("a refused push warns");
    assert!(
        !text.is_empty() && !text.starts_with('{'),
        "a refusal is a readable summary: {text}"
    );
    assert!(
        hint.is_some(),
        "the seam's next-step hint survives a refusal: {hint:?}"
    );
    assert_eq!(
        snapshot(tmp.path()),
        before,
        "a refused push must leave the status, HEAD, refs and worktree identical"
    );
    assert_eq!(
        tmp.git(&["rev-parse", "HEAD"]),
        local_head,
        "the local branch is unchanged"
    );
    assert_eq!(
        git(origin.path(), &["rev-parse", "refs/heads/main"]),
        remote_head,
        "the remote branch is unchanged"
    );
}

#[test]
fn pull_from_upstream_fast_forward_reports_clean_and_moves_head() {
    let (tmp, origin) = repo_tracking_bare_remote();
    // Publish `second`, then rewind locally so the pull has work to do.
    write(&tmp.path().join("file.txt"), "second\n");
    tmp.git(&["commit", "-qam", "second"]);
    tmp.git(&["push", "-q", "origin", "main"]);
    tmp.git(&["reset", "--hard", "HEAD^"]);
    let remote_head = git(origin.path(), &["rev-parse", "refs/heads/main"]);
    assert_ne!(
        tmp.git(&["rev-parse", "HEAD"]),
        remote_head,
        "the fixture starts behind the upstream"
    );

    let (mut test, _) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    let result = test.invoke("pull.from-upstream");

    assert!(
        message_texts(&result.effects).contains(&"Pulled origin/main into main"),
        "{:?}",
        result.effects
    );
    assert!(
        result.render.is_some(),
        "a clean pull refreshes the status view"
    );
    assert_eq!(
        tmp.git(&["rev-parse", "HEAD"]),
        remote_head,
        "the fast-forward must move HEAD to the upstream commit"
    );
}

#[test]
fn conflicted_pull_names_the_rebase_commands_and_abort_restores_the_pre_pull_state() {
    let (tmp, _origin) = repo_tracking_bare_remote();
    // The upstream changes the same line to a different value.
    write(&tmp.path().join("file.txt"), "remote\n");
    tmp.git(&["commit", "-qam", "remote"]);
    tmp.git(&["push", "-q", "origin", "main"]);
    tmp.git(&["reset", "--hard", "HEAD^"]);
    write(&tmp.path().join("file.txt"), "local\n");
    tmp.git(&["commit", "-qam", "local"]);
    let pre_pull_head = tmp.git(&["rev-parse", "HEAD"]);
    let pre_pull_file = std::fs::read(tmp.path().join("file.txt")).expect("tracked file");
    assert!(tmp.git(&["status", "--porcelain"]).is_empty());

    let (mut test, _) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    let result = test.invoke_args(
        "pull.from-upstream",
        json!({"switches": [], "options": {"=r": "true"}}),
    );

    let (text, hint) = result
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Message {
                level: MessageLevel::Warn,
                text,
                hint,
                ..
            } => Some((text, hint)),
            _ => None,
        })
        .expect("a conflicted pull warns");
    assert!(!text.is_empty(), "a conflicted pull reports a reason");
    let hint = hint.as_deref().expect("a conflicted pull carries a hint");
    assert!(
        hint.contains("rebase.continue") && hint.contains("rebase.abort"),
        "the hint names the existing rebase commands: {hint}"
    );

    test.invoke("rebase.abort");
    assert_eq!(
        tmp.git(&["rev-parse", "HEAD"]),
        pre_pull_head,
        "rebase.abort restores the pre-pull commit"
    );
    assert_eq!(
        std::fs::read(tmp.path().join("file.txt")).expect("tracked file"),
        pre_pull_file,
        "rebase.abort restores the pre-pull worktree"
    );
    assert!(
        tmp.git(&["status", "--porcelain"]).is_empty(),
        "rebase.abort leaves no conflicted or staged leftovers"
    );
}
