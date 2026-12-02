use super::*;

use std::path::Path;
use tempfile::TempDir;

/// Status, HEAD, refs and the tracked file's bytes: everything a refused fetch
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

#[test]
fn fetch_from_upstream_reports_clean_and_advances_the_tracking_ref() {
    let (tmp, _) = RepoFixture::new()
        .commit("init", [("file.txt", "base\n")])
        .build();
    let origin = bare_remote();
    tmp.git(&["remote", "add", "origin", &remote_url(&origin)]);
    tmp.git(&["push", "-u", "-q", "origin", "main"]);
    let before = tmp.git(&["rev-parse", "refs/remotes/origin/main"]);

    // Advance the remote without letting the local tracking ref follow.
    write(&tmp.path().join("file.txt"), "second\n");
    tmp.git(&["add", "file.txt"]);
    tmp.git(&["commit", "-qm", "second"]);
    let head = tmp.git(&["rev-parse", "HEAD"]);
    tmp.git(&["push", "-q", "origin", "main"]);
    tmp.git(&["update-ref", "refs/remotes/origin/main", before.trim()]);
    assert_eq!(
        tmp.git(&["rev-parse", "refs/remotes/origin/main"]),
        before,
        "the fixture starts behind the remote"
    );

    let (mut test, _) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    let result = test.invoke("fetch.from-upstream");

    assert!(
        message_texts(&result.effects).contains(&"Fetched from origin"),
        "{:?}",
        result.effects
    );
    assert!(
        result.render.is_some(),
        "a clean fetch refreshes the status view"
    );
    assert_eq!(
        tmp.git(&["rev-parse", "refs/remotes/origin/main"]),
        head,
        "the fetch must advance the upstream tracking ref"
    );
}

#[test]
fn fetch_refusal_keeps_the_seam_hint_and_the_worktree_state() {
    let (tmp, _) = RepoFixture::new()
        .commit("init", [("file.txt", "base\n")])
        .build();
    let not_a_repository = TempDir::new().expect("not a repository");
    tmp.git(&["remote", "add", "origin", &remote_url(&not_a_repository)]);
    tmp.git(&["config", "branch.main.remote", "origin"]);
    tmp.git(&["config", "branch.main.merge", "refs/heads/main"]);
    let before = snapshot(tmp.path());

    let (mut test, _) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    let result = test.invoke("fetch.from-upstream");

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
        .expect("a refused fetch warns");
    assert!(
        !text.is_empty() && !text.starts_with('{'),
        "a refusal is a readable summary: {text}"
    );
    assert!(
        hint.as_deref()
            .is_some_and(|hint| hint.contains("git remote -v")),
        "the seam's next-step hint survives: {hint:?}"
    );
    assert_eq!(
        snapshot(tmp.path()),
        before,
        "a refused fetch must leave the status, HEAD, refs and worktree identical"
    );
}

#[test]
fn fetch_all_visits_every_remote_and_prunes_only_with_the_switch() {
    let (tmp, _) = RepoFixture::new()
        .commit("init", [("file.txt", "base\n")])
        .build();
    let origin = bare_remote();
    let other = bare_remote();
    tmp.git(&["branch", "feature"]);
    tmp.git(&["remote", "add", "origin", &remote_url(&origin)]);
    tmp.git(&["remote", "add", "other", &remote_url(&other)]);
    tmp.git(&["push", "-q", "origin", "main", "feature"]);
    tmp.git(&["push", "-q", "other", "main"]);
    tmp.git(&["fetch", "-q", "origin"]);
    // Leave no other/main tracking ref so the fetch has to visit `other`.
    tmp.git(&["update-ref", "-d", "refs/remotes/other/main"]);
    // Delete `feature` on the remote, leaving a stale tracking ref.
    git(origin.path(), &["symbolic-ref", "HEAD", "refs/heads/main"]);
    git(origin.path(), &["branch", "-d", "feature"]);

    let (mut test, _) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    let result = test.invoke("fetch.all");

    assert!(
        message_texts(&result.effects).contains(&"Fetched all remotes"),
        "{:?}",
        result.effects
    );
    assert!(
        result.render.is_some(),
        "fetch.all refreshes the status view"
    );
    let refs = tmp.git(&["for-each-ref", "refs/remotes/"]);
    assert!(
        refs.contains("refs/remotes/other/main"),
        "every configured remote must be fetched: {refs}"
    );
    assert!(
        refs.contains("refs/remotes/origin/feature"),
        "a stale tracking ref must survive without --prune: {refs}"
    );

    let result = test.invoke_args(
        "fetch.all",
        serde_json::json!({"switches": ["-p"], "options": {}}),
    );
    assert!(result.render.is_some());
    let refs = tmp.git(&["for-each-ref", "refs/remotes/"]);
    assert!(
        !refs.contains("refs/remotes/origin/feature"),
        "the prune switch must drop stale tracking refs: {refs}"
    );
    assert!(refs.contains("refs/remotes/origin/main"), "{refs}");
    assert!(refs.contains("refs/remotes/other/main"), "{refs}");
}
