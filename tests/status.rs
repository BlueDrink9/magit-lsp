//! Status parsing: odd paths, renames, and branch reporting (R-0.2).

use magit_lsp_test_support as common;

use common::*;
use rstest::rstest;
use std::path::Path;

/// Commit a file whose name Windows cannot represent.
///
/// `"` is a reserved Windows filename character, so the shared fixture helpers,
/// which reject unportable names, cannot create it: the fixture is built with a
/// placeholder and the real path is committed afterwards.
fn commit_unportable_path(tmp: &Path, path: &str) {
    std::fs::rename(tmp.join("placeholder.txt"), tmp.join(path)).expect("rename to unusual path");
    git(tmp, &["add", "-A"]);
    git(tmp, &["commit", "-q", "-m", "unusual path"]);
}

fn status_paths(status: &magit_lsp::git::Status, staged: bool) -> Vec<String> {
    let files = if staged {
        &status.staged
    } else {
        &status.unstaged
    };
    files.iter().map(|f| f.path.clone()).collect()
}

fn untracked_paths(status: &magit_lsp::git::Status) -> Vec<String> {
    let mut paths: Vec<String> = status.untracked.iter().map(|f| f.path.clone()).collect();
    paths.sort();
    paths
}

#[rstest]
#[case::status_reports_path_with_spaces("a b.txt")]
#[case::status_reports_unicode_path("héllo wörld/日本.txt")]
fn status_reports_unusual_path(#[case] path: &str) {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [(path, TEN_LINES)])
        .build();
    write(&tmp.path().join(path), &standard_changes());

    let status = repo.status().expect("status");
    assert_eq!(status_paths(&status, false), vec![path]);
    assert_eq!(status.unstaged[0].hunks.len(), 1);
}

/// Windows reserves `"` in file names, so this fixture only exists on Unix.
#[cfg(unix)]
#[test]
fn status_reports_path_with_quote_and_backslash() {
    let path = "a\"b\\c.txt";
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("placeholder.txt", TEN_LINES)])
        .build();
    commit_unportable_path(tmp.path(), path);
    std::fs::write(tmp.path().join(path), standard_changes()).expect("modify unusual path");

    let status = repo.status().expect("status");
    assert_eq!(status_paths(&status, false), vec![path]);
    assert_eq!(status.unstaged[0].hunks.len(), 1);
}

#[test]
fn stage_lines_works_on_spaced_path() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("a b.txt", TEN_LINES)])
        .build();
    write(&tmp.path().join("a b.txt"), &standard_changes());

    let hunk_id = repo.status().expect("status").unstaged[0].hunks[0]
        .id
        .clone();
    repo.stage_lines("a b.txt", &hunk_id, 2, 3)
        .expect("stage lines");

    let cached = git(tmp.path(), &["diff", "--cached", "-U3", "--", "a b.txt"]);
    assert!(cached.contains("-line3"), "got: {cached}");
    assert!(cached.contains("+line3 CHANGED"), "got: {cached}");
    assert!(!cached.contains("NEW line"), "got: {cached}");
    assert!(!cached.contains("-line8"), "got: {cached}");
}

#[test]
fn unstage_hunk_works_on_unicode_path() {
    let path = "héllo wörld/日本.txt";
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [(path, TEN_LINES)])
        .build();
    write(&tmp.path().join(path), &standard_changes());
    repo.stage_file(path).expect("stage file");

    let hunk_id = repo.status().expect("status").staged[0].hunks[0].id.clone();
    repo.unstage_hunk(path, &hunk_id).expect("unstage hunk");

    let cached = git(tmp.path(), &["diff", "--cached", "-U3", "--", path]);
    assert!(cached.is_empty(), "got: {cached}");
    let status = repo.status().expect("status");
    assert!(status.staged.is_empty());
    assert_eq!(status_paths(&status, false), vec![path]);
}

/// Windows reserves `"` in file names, so this fixture only exists on Unix.
#[cfg(unix)]
#[test]
fn stage_lines_works_on_quote_and_backslash_path() {
    let path = "a\"b\\c.txt";
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("placeholder.txt", TEN_LINES)])
        .build();
    commit_unportable_path(tmp.path(), path);
    std::fs::write(tmp.path().join(path), standard_changes()).expect("modify unusual path");

    let hunk_id = repo.status().expect("status").unstaged[0].hunks[0]
        .id
        .clone();
    repo.stage_lines(path, &hunk_id, 2, 3).expect("stage lines");

    let cached = git(tmp.path(), &["diff", "--cached", "-U3", "--", path]);
    assert!(cached.contains("+line3 CHANGED"), "got: {cached}");
    assert!(!cached.contains("NEW line"), "got: {cached}");
}

#[test]
fn stage_lines_partial_deletion_works_on_spaced_path() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("a b.txt", TEN_LINES)])
        .build();
    std::fs::remove_file(tmp.path().join("a b.txt")).expect("remove file");

    let hunk_id = repo.status().expect("status").unstaged[0].hunks[0]
        .id
        .clone();
    let applied = repo
        .stage_lines("a b.txt", &hunk_id, 2, 2)
        .expect("stage lines");

    assert!(applied);
    let cached = git(tmp.path(), &["diff", "--cached", "-U3", "--", "a b.txt"]);
    assert!(cached.contains("-line3"), "got: {cached}");
    assert!(!cached.contains("-line1"), "got: {cached}");
    assert!(!cached.contains("-line10"), "got: {cached}");
}

#[test]
fn staged_rename_reports_both_paths() {
    let (_tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .rename("f.txt", "renamed file.txt")
        .build();

    let status = repo.status().expect("status");
    assert_eq!(status.staged.len(), 1);
    let entry = &status.staged[0];
    assert_eq!(entry.path, "renamed file.txt");
    assert_eq!(entry.status, "R");
    assert_eq!(entry.orig_path.as_deref(), Some("f.txt"));
    assert!(status.unstaged.is_empty());
}

#[test]
fn unstage_file_on_rename_restores_both_paths() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .rename("f.txt", "renamed file.txt")
        .build();

    repo.unstage_file("renamed file.txt").expect("unstage file");

    let status = repo.status().expect("status");
    assert!(status.staged.is_empty(), "staged: {:?}", status.staged);
    assert_eq!(status_paths(&status, false), vec!["f.txt"]);
    assert_eq!(status.unstaged[0].status, "D");
    assert_eq!(untracked_paths(&status), vec!["renamed file.txt"]);
    // The working tree keeps the new name.
    assert!(tmp.path().join("renamed file.txt").exists());
}

#[test]
fn detached_head_is_reported_as_head() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .detached()
        .build();
    let oid = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();

    let status = repo.status().expect("status");
    assert_eq!(status.branch, "HEAD");
    assert_eq!(status.head.as_deref(), Some(oid.as_str()));
}

/// UI-STATUS-HEADER A1: distinct merge vs push destinations resolve to their
/// own ref summaries with correct short-hash/ref/subject each.
#[test]
fn header_resolves_distinct_merge_and_push_destinations() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .commit("second", [("g.txt", TEN_LINES)])
        .build();
    tmp.git(&["branch", "other", "HEAD~1"]);
    tmp.git(&["branch", "--set-upstream-to=other", "main"]);
    tmp.git(&["remote", "add", "fork", "."]);
    tmp.git(&["fetch", "fork"]);
    tmp.git(&["config", "branch.main.pushRemote", "fork"]);

    let status = repo.status().expect("status");
    let merge = status.merge.as_ref().expect("merge summary");
    assert_eq!(merge.name, "other");
    assert_eq!(merge.oid, tmp.git(&["rev-parse", "other"]).trim());
    assert_eq!(
        merge.short,
        tmp.git(&["rev-parse", "--short", "other"]).trim()
    );
    assert_eq!(merge.subject, "init");
    let push = status.push.as_ref().expect("push summary");
    assert_eq!(push.name, "fork/main");
    assert_eq!(push.oid, tmp.git(&["rev-parse", "fork/main"]).trim());
    assert_eq!(
        push.short,
        tmp.git(&["rev-parse", "--short", "fork/main"]).trim()
    );
    assert_eq!(push.subject, "second");
    assert_ne!(merge.oid, push.oid);
}

/// UI-STATUS-HEADER A2: absent tracking/push config resolves to no Merge/Push
/// summaries, and a detached HEAD resolves to neither.
#[test]
fn header_omits_merge_and_push_without_tracking_config() {
    let (_tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let status = repo.status().expect("status");
    assert!(
        status.merge.is_none(),
        "no invented merge: {:?}",
        status.merge
    );
    assert!(status.push.is_none(), "no invented push: {:?}", status.push);
    assert!(status.head_summary.is_some());

    let (_detached_tmp, detached_repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .detached()
        .build();
    let detached = detached_repo.status().expect("status");
    assert_eq!(detached.branch, "HEAD");
    assert!(detached.merge.is_none());
    assert!(detached.push.is_none());
}

/// Hosted release P1 A1: an unset `git config --get` key is an expected miss,
/// not a failed invocation, so it stays out of the process log, while a real
/// failing Git invocation is still recorded.
#[test]
fn unset_config_probes_stay_out_of_the_process_log() {
    use magit_lsp::runner;

    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let root = tmp.path().to_string_lossy().into_owned();
    let base = runner::global_log()
        .iter()
        .last()
        .map_or(0, |record| record.id);
    // Other tests run in sibling threads and share the global ring: keep only
    // this repository's new records.
    let ours = || -> Vec<runner::ProcessRecord> {
        runner::global_log()
            .iter()
            .into_iter()
            .filter(|record| record.id > base && record.cwd == root)
            .collect()
    };

    // Nothing configures push.default, remote.pushDefault or
    // branch.main.remote, so header resolution asks Git for each and every
    // `git config --local --get` exits 1 meaning "unset".
    let status = repo.status().expect("status");
    assert!(status.push.is_none(), "no invented push: {:?}", status.push);
    let records = ours();
    assert!(
        records
            .iter()
            .any(|record| record.args.iter().any(|arg| arg == "show-ref")),
        "header resolution probed the branch config: {records:?}"
    );
    let misses = records
        .iter()
        .filter(|record| record.exit_code != 0)
        .collect::<Vec<_>>();
    assert!(
        misses.is_empty(),
        "expected config misses reached the process log: {misses:?}"
    );

    // A real failure (an absent branch, not a missing config key) still lands
    // in the log with its exit code.
    repo.branch_upstream("absent-branch")
        .expect_err("an absent branch is a real Git failure");
    let failures = ours()
        .into_iter()
        .filter(|record| record.exit_code != 0)
        .collect::<Vec<_>>();
    assert_eq!(
        failures.len(),
        1,
        "the real failure is recorded: {failures:?}"
    );
    assert!(
        failures[0].args.iter().any(|arg| arg == "show-ref"),
        "the recorded failure is the branch probe: {:?}",
        failures[0].args
    );
}

#[test]
fn unborn_head_reports_the_configured_branch() {
    let (_tmp, repo) = init_unborn_repo();

    let status = repo.status().expect("status");
    assert_eq!(status.branch, "main");
    assert!(status.head.is_none());
}

#[test]
fn status_reports_renamed_path_hunks() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .rename("f.txt", "renamed file.txt")
        .build();
    write(&tmp.path().join("renamed file.txt"), &standard_changes());

    let status = repo.status().expect("status");
    let staged = status
        .staged
        .iter()
        .find(|f| f.path == "renamed file.txt")
        .expect("staged rename");
    assert_eq!(staged.orig_path.as_deref(), Some("f.txt"));
    assert_eq!(status.unstaged.len(), 1);
    assert_eq!(status.unstaged[0].path, "renamed file.txt");
    assert_eq!(status.unstaged[0].hunks.len(), 1);
}

#[test]
fn untracked_files_are_separate_from_unstaged() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    write(&tmp.path().join("new.txt"), "new\n");
    write(&tmp.path().join("spaced name.txt"), "spaced\n");

    let status = repo.status().expect("status");
    assert_eq!(status_paths(&status, false), vec!["f.txt"]);
    assert_eq!(untracked_paths(&status), vec!["new.txt", "spaced name.txt"]);
    for file in &status.untracked {
        assert_eq!(file.status, "?");
        assert!(file.hunks.is_empty());
    }
}

#[test]
fn stage_untracked_stages_only_untracked_files() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    write(&tmp.path().join("new.txt"), "new\n");
    write(&tmp.path().join("spaced name.txt"), "spaced\n");

    repo.stage_untracked().expect("stage untracked");

    let status = repo.status().expect("status");
    assert!(status.untracked.is_empty());
    let staged: Vec<String> = status.staged.iter().map(|f| f.path.clone()).collect();
    assert_eq!(staged, vec!["new.txt", "spaced name.txt"]);
    // The tracked modification stays in the working tree.
    assert_eq!(status_paths(&status, false), vec!["f.txt"]);
    let cached = git(tmp.path(), &["diff", "--cached", "--name-only"]);
    assert!(!cached.contains("f.txt"), "got: {cached}");
}

#[test]
fn stage_untracked_works_on_unborn_head() {
    let (tmp, repo) = RepoFixture::new().unborn().build();
    write(&tmp.path().join("new.txt"), "new\n");

    repo.stage_untracked().expect("stage untracked");

    let status = repo.status().expect("status");
    assert!(status.untracked.is_empty());
    assert_eq!(status.staged.len(), 1);
    assert_eq!(status.staged[0].path, "new.txt");
    assert_eq!(status.staged[0].status, "A");
}
