//! Merge commands classify clean, refused and conflicted results, and abort
//! restores the pre-merge state without losing the conflict verdict.

use magit_lsp_test_support as common;

use common::*;
use magit_lsp::config::Profile;
use magit_lsp::git::{GitRepo, MergeState};
use magit_lsp::protocol::{Effect, MessageLevel};

/// Everything a refused or aborted merge must leave exactly as it was.
fn snapshot(fixture: &RepoFixture) -> (String, String, String, String) {
    (
        fixture.git(&["rev-parse", "HEAD"]),
        fixture.git(&["write-tree"]),
        fixture.git(&["status", "--porcelain"]),
        std::fs::read_to_string(fixture.path().join("f.txt")).expect("read f.txt"),
    )
}

/// The first warning and its next-step hint.
fn warning(effects: &[Effect]) -> Option<(String, Option<String>)> {
    effects.iter().find_map(|effect| match effect {
        Effect::Message {
            level: MessageLevel::Warn,
            text,
            hint,
            ..
        } => Some((text.clone(), hint.clone())),
        _ => None,
    })
}

/// A base commit, a `topic` branch that diverges, and `main` advanced past it.
fn diverged_history() -> (RepoFixture, String) {
    let (fixture, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    fixture.git(&["checkout", "-b", "topic"]);
    common::write(&fixture.path().join("f.txt"), "topic\n");
    fixture.git(&["commit", "-am", "topic"]);
    let topic = fixture.git(&["rev-parse", "HEAD"]).trim().to_string();
    fixture.git(&["checkout", "main"]);
    common::write(&fixture.path().join("f.txt"), "main\n");
    fixture.git(&["commit", "-am", "main"]);
    (fixture, topic)
}

#[test]
fn clean_merge_merges_the_target_and_leaves_no_merge_state() {
    let (fixture, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    fixture.git(&["checkout", "-b", "topic"]);
    common::write(&fixture.path().join("topic.txt"), "topic\n");
    fixture.git(&["add", "topic.txt"]);
    fixture.git(&["commit", "-m", "topic"]);
    let topic = fixture.git(&["rev-parse", "HEAD"]).trim().to_string();
    fixture.git(&["checkout", "main"]);
    common::write(&fixture.path().join("main.txt"), "main\n");
    fixture.git(&["add", "main.txt"]);
    fixture.git(&["commit", "-m", "main"]);

    let (mut test, _render) = TestSession::open_status(&fixture, Profile::Standard);
    test.ack();
    test.ui.reply_text(Some("topic".to_string()));
    let result = test.invoke_ui("merge.plain");

    assert!(
        message_texts(&result.effects)
            .iter()
            .any(|text| text.contains("Merged topic")),
        "the clean merge reports success: {:?}",
        result.effects
    );
    assert!(
        result.render.is_some(),
        "the status view refreshes after a clean merge"
    );
    assert_eq!(
        fixture.git(&["rev-parse", "HEAD^2"]).trim(),
        topic,
        "HEAD gains the merged target as its second parent"
    );

    let repo = GitRepo::open(fixture.path()).expect("open repository");
    assert_eq!(
        repo.merge_state().expect("read merge state"),
        None,
        "a clean merge leaves no MERGE_HEAD"
    );
    assert!(
        !repo.status().expect("read status").has_conflicts(),
        "a clean merge leaves no unmerged paths"
    );
}

#[test]
fn conflicted_merge_keeps_state_and_abort_restores_the_pre_merge_tree() {
    let (fixture, _topic) = diverged_history();
    let before = snapshot(&fixture);

    let (mut test, _render) = TestSession::open_status(&fixture, Profile::Standard);
    test.ack();
    test.ui.reply_text(Some("topic".to_string()));
    let result = test.invoke_ui("merge.plain");

    let (text, hint) = warning(&result.effects).expect("a conflicted merge warns");
    assert!(
        text.contains("conflicts"),
        "the warning names the conflict: {text}"
    );
    assert!(
        hint.as_ref()
            .is_some_and(|hint| hint.to_lowercase().contains("resolve")),
        "the warning carries a resolve hint: {hint:?}"
    );
    assert!(
        result.render.is_some(),
        "the status view refreshes after a conflicted merge"
    );

    let repo = GitRepo::open(fixture.path()).expect("open repository");
    assert_eq!(
        repo.merge_state().expect("read merge state"),
        Some(MergeState { conflicted: true }),
        "the conflicted merge keeps MERGE_HEAD and unmerged paths"
    );
    assert!(
        fixture.git(&["status", "--porcelain"]).contains("UU f.txt"),
        "the unmerged path is reported"
    );

    let aborted = test.invoke("merge.abort");
    assert!(
        message_texts(&aborted.effects)
            .iter()
            .any(|text| text.contains("Aborted merge")),
        "abort reports success: {:?}",
        aborted.effects
    );
    assert_eq!(
        snapshot(&fixture),
        before,
        "abort restores the pre-merge HEAD and worktree"
    );
    assert_eq!(
        repo.merge_state().expect("read merge state"),
        None,
        "abort removes MERGE_HEAD"
    );
}

#[test]
fn unknown_target_is_refused_with_a_hint_and_unchanged_state() {
    let (fixture, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    let before = snapshot(&fixture);

    let (mut test, _render) = TestSession::open_status(&fixture, Profile::Standard);
    test.ack();
    test.ui.reply_text(Some("no-such-revision".to_string()));
    let result = test.invoke_ui("merge.plain");

    let (text, hint) = warning(&result.effects).expect("an unknown target warns");
    assert!(!text.is_empty(), "the refusal has a readable summary");
    assert!(
        hint.as_ref().is_some_and(|hint| !hint.is_empty()),
        "the refusal carries a next-step hint: {hint:?}"
    );
    assert_eq!(
        snapshot(&fixture),
        before,
        "a refused merge leaves HEAD, index, worktree and status untouched"
    );
}

#[test]
fn abort_without_a_merge_is_refused_with_a_hint_and_unchanged_state() {
    let (fixture, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    let before = snapshot(&fixture);

    let (mut test, _render) = TestSession::open_status(&fixture, Profile::Standard);
    test.ack();
    let result = test.invoke("merge.abort");

    let (text, hint) = warning(&result.effects).expect("aborting without a merge warns");
    assert!(
        text.contains("No merge"),
        "the refusal names the missing merge: {text}"
    );
    assert!(
        hint.as_ref().is_some_and(|hint| !hint.is_empty()),
        "the refusal carries a next-step hint: {hint:?}"
    );
    assert_eq!(
        snapshot(&fixture),
        before,
        "a refused abort leaves HEAD, index, worktree and status untouched"
    );
}
