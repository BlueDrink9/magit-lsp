//! Stash mutations operate on the entry's stable commit, never a stored index.

use magit_lsp_test_support as common;

use common::*;
use magit_lsp::config::Profile;
use magit_lsp::protocol::{Cursor, Effect, MessageLevel, PromptValue, ViewInvokeParams};
use magit_lsp::session::{Execution, InvokeResult};
use magit_lsp::tree::NodeKind;
use magit_lsp::view::{Placement, ViewKind};

fn repo_with_base() -> RepoFixture {
    let (repo, _) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    repo
}

fn stash_file(repo: &RepoFixture, content: &str, message: &str) {
    common::write(&repo.path().join("f.txt"), content);
    repo.git(&["add", "f.txt"]);
    repo.git(&["stash", "push", "-m", message]);
}

fn worktree(repo: &RepoFixture) -> String {
    std::fs::read_to_string(repo.path().join("f.txt")).expect("read f.txt")
}

fn stash_commits(repo: &RepoFixture) -> Vec<String> {
    repo.git(&["stash", "list", "--format=%H"])
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}

fn open_stash(test: &mut TestSession) -> String {
    let (descriptor, _) = test.open_view(
        "stash-1",
        ViewKind::Other("stash".to_string()),
        Placement::Main,
        WIDE_VIEWPORT,
    );
    test.ack();
    descriptor.id
}

fn row_of(test: &TestSession, view_id: &str, commit: &str) -> Cursor {
    let node = test
        .tree_of(view_id)
        .nodes
        .iter()
        .find(|node| node.kind == NodeKind::Commit && node.commit.as_deref() == Some(commit))
        .unwrap_or_else(|| panic!("no stash row for {commit}"));
    Cursor {
        line: node.start_line,
        column: 0,
    }
}

/// One selected entry, then a newer entry so the selected one moves from
/// `stash@{0}` to `stash@{1}` while the view is open.
fn renumbered_view(repo: &RepoFixture) -> (TestSession, String, String, String) {
    stash_file(repo, "selected\n", "selected stash");
    let target = repo.git(&["rev-parse", "stash@{0}"]).trim().to_string();

    let (mut test, _) = TestSession::open_status_at(repo, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let stash_id = open_stash(&mut test);

    stash_file(repo, "newer\n", "newer stash");
    let newer = repo.git(&["rev-parse", "stash@{0}"]).trim().to_string();
    assert_eq!(
        repo.git(&["rev-parse", "stash@{1}"]).trim(),
        target,
        "the selected entry was renumbered"
    );
    assert!(test.refresh().is_some(), "refresh re-renders the view");
    test.ack();
    (test, stash_id, target, newer)
}

fn warns(effects: &[Effect]) -> Vec<&str> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Message {
                level: MessageLevel::Warn,
                text,
                ..
            } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

fn invoke_answering(
    test: &mut TestSession,
    command: &str,
    cursor: Cursor,
    answer: PromptValue,
) -> InvokeResult {
    let started = test
        .session
        .start_invoke(&ViewInvokeParams {
            view_id: test.view_id().to_string(),
            command: command.to_string(),
            version: Some(test.version()),
            cursor: Some(cursor),
            selection: None,
            args: None,
        })
        .expect("start invoke");
    let Execution::Prompt(prompt) = started else {
        panic!("{command} did not prompt: {started:?}");
    };
    let Execution::Done(result) = test
        .session
        .resume_prompt(&prompt.prompt_id, Some(answer))
        .expect("resume prompt")
    else {
        panic!("{command} did not finish after the prompt");
    };
    result
}

#[test]
fn apply_uses_the_selected_commit_after_renumbering() {
    let repo = repo_with_base();
    let (mut test, stash_id, target, newer) = renumbered_view(&repo);

    let result = test.invoke_at("stash.apply", row_of(&test, &stash_id, &target));
    assert!(
        common::message_texts(&result.effects)
            .iter()
            .any(|text| text.contains("Applied")),
        "apply reports success: {:?}",
        result.effects
    );
    assert_eq!(
        worktree(&repo),
        "selected\n",
        "applied the selected older entry, not the entry now at stash@{{0}}"
    );
    let commits = stash_commits(&repo);
    assert!(commits.contains(&target), "apply keeps the selected entry");
    assert!(
        commits.contains(&newer),
        "an unrelated newer entry is untouched"
    );
}

#[test]
fn pop_uses_the_selected_commit_after_renumbering() {
    let repo = repo_with_base();
    let (mut test, stash_id, target, newer) = renumbered_view(&repo);

    let result = test.invoke_at("stash.pop", row_of(&test, &stash_id, &target));
    assert!(
        common::message_texts(&result.effects)
            .iter()
            .any(|text| text.contains("Popped")),
        "pop reports success: {:?}",
        result.effects
    );
    assert_eq!(
        worktree(&repo),
        "selected\n",
        "popped the selected older entry, not the entry now at stash@{{0}}"
    );
    let commits = stash_commits(&repo);
    assert!(
        !commits.contains(&target),
        "pop removes only the selected entry"
    );
    assert!(
        commits.contains(&newer),
        "an unrelated newer entry is untouched"
    );
}

#[test]
fn drop_uses_the_selected_commit_after_renumbering() {
    let repo = repo_with_base();
    let (mut test, stash_id, target, newer) = renumbered_view(&repo);

    let cursor = row_of(&test, &stash_id, &target);
    let result = invoke_answering(&mut test, "stash.drop", cursor, PromptValue::Bool(true));
    assert!(
        common::message_texts(&result.effects)
            .iter()
            .any(|text| text.contains("Dropped")),
        "drop reports success: {:?}",
        result.effects
    );
    assert_eq!(worktree(&repo), "base\n", "drop leaves the worktree alone");
    let commits = stash_commits(&repo);
    assert!(
        !commits.contains(&target),
        "drop removes only the selected entry"
    );
    assert!(
        commits.contains(&newer),
        "an unrelated newer entry is untouched"
    );
}

#[test]
fn branch_uses_the_selected_commit_after_renumbering() {
    let repo = repo_with_base();
    let (mut test, stash_id, target, newer) = renumbered_view(&repo);

    let cursor = row_of(&test, &stash_id, &target);
    let result = invoke_answering(
        &mut test,
        "stash.branch",
        cursor,
        PromptValue::Text("from-stash".into()),
    );
    assert!(
        common::message_texts(&result.effects)
            .iter()
            .any(|text| text.contains("Created branch from-stash")),
        "branch reports success: {:?}",
        result.effects
    );
    assert!(
        repo.git(&["rev-parse", "--verify", "refs/heads/from-stash"])
            .trim()
            .len()
            > 0,
        "the branch exists"
    );
    assert_eq!(
        repo.git(&["rev-parse", "--abbrev-ref", "HEAD"]).trim(),
        "from-stash"
    );
    assert_eq!(
        worktree(&repo),
        "selected\n",
        "branched from the selected older entry, not the entry now at stash@{{0}}"
    );
    let commits = stash_commits(&repo);
    assert!(
        !commits.contains(&target),
        "a clean stash branch drops only the selected entry"
    );
    assert!(
        commits.contains(&newer),
        "an unrelated newer entry is untouched"
    );
}

#[test]
fn clean_apply_keeps_the_entry_and_restores_worktree_content() {
    let repo = repo_with_base();
    stash_file(&repo, "selected\n", "selected stash");
    let target = repo.git(&["rev-parse", "stash@{0}"]).trim().to_string();

    let (mut test, _) = TestSession::open_status_at(&repo, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let stash_id = open_stash(&mut test);

    let result = test.invoke_at("stash.apply", row_of(&test, &stash_id, &target));
    assert!(
        common::message_texts(&result.effects)
            .iter()
            .any(|text| text.contains("Applied")),
        "apply reports success: {:?}",
        result.effects
    );
    assert_eq!(worktree(&repo), "selected\n", "apply restores the content");
    assert_eq!(
        stash_commits(&repo),
        vec![target],
        "a clean apply keeps the entry"
    );
}

#[test]
fn clean_pop_removes_the_entry_and_restores_worktree_content() {
    let repo = repo_with_base();
    stash_file(&repo, "selected\n", "selected stash");
    let target = repo.git(&["rev-parse", "stash@{0}"]).trim().to_string();

    let (mut test, _) = TestSession::open_status_at(&repo, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let stash_id = open_stash(&mut test);

    let result = test.invoke_at("stash.pop", row_of(&test, &stash_id, &target));
    assert!(
        common::message_texts(&result.effects)
            .iter()
            .any(|text| text.contains("Popped")),
        "pop reports success: {:?}",
        result.effects
    );
    assert_eq!(worktree(&repo), "selected\n", "pop restores the content");
    assert!(
        stash_commits(&repo).is_empty(),
        "a clean pop removes the entry"
    );
}

/// Stash an edit to the same line, then commit a divergent edit so applying
/// the stash needs a three-way merge that conflicts.
fn conflicted_setup(repo: &RepoFixture) -> String {
    stash_file(repo, "stashed\n", "stashed change");
    let target = repo.git(&["rev-parse", "stash@{0}"]).trim().to_string();
    common::write(&repo.path().join("f.txt"), "committed\n");
    repo.git(&["commit", "-aqm", "divergent"]);
    target
}

fn assert_conflict_reported(result: &InvokeResult) {
    let warnings = warns(&result.effects);
    assert_eq!(warnings.len(), 1, "one warning: {:?}", result.effects);
    assert!(
        warnings[0].to_lowercase().contains("conflict"),
        "the warning names the conflict: {}",
        warnings[0]
    );
    assert!(
        result.render.is_some(),
        "the view refreshes after a conflicted result"
    );
}

fn assert_conflicted_worktree(repo: &RepoFixture) {
    let content = worktree(repo);
    assert!(
        content.contains("stashed"),
        "the stash bytes remain in the conflicted worktree: {content}"
    );
    assert!(
        content.contains("committed"),
        "the committed bytes remain in the conflicted worktree: {content}"
    );
    assert!(
        content.contains("<<<<<<<"),
        "conflict markers are left for the user: {content}"
    );
}

#[test]
fn conflicted_apply_warns_refreshes_and_preserves_entry_and_worktree() {
    let repo = repo_with_base();
    let target = conflicted_setup(&repo);

    let (mut test, _) = TestSession::open_status_at(&repo, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let stash_id = open_stash(&mut test);
    // The stash row's commit survives a stale listing even if apply fails.
    let result = test.invoke_at("stash.apply", row_of(&test, &stash_id, &target));

    assert_conflict_reported(&result);
    assert_conflicted_worktree(&repo);
    assert!(
        stash_commits(&repo).contains(&target),
        "a conflicted apply keeps the entry"
    );
}

#[test]
fn conflicted_pop_warns_refreshes_and_preserves_entry_and_worktree() {
    let repo = repo_with_base();
    let target = conflicted_setup(&repo);

    let (mut test, _) = TestSession::open_status_at(&repo, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let stash_id = open_stash(&mut test);
    let result = test.invoke_at("stash.pop", row_of(&test, &stash_id, &target));

    assert_conflict_reported(&result);
    assert_conflicted_worktree(&repo);
    assert!(
        stash_commits(&repo).contains(&target),
        "a conflicted pop keeps the entry"
    );
}
