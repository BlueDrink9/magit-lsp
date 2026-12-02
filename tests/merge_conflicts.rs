//! Merge commands classify clean, refused and conflicted results, and abort
//! restores the pre-merge state without losing the conflict verdict.

use magit_lsp_test_support as common;

use common::*;
use magit_lsp::config::Profile;
use magit_lsp::git::{GitRepo, MergeState};
use magit_lsp::presentation::RichCapabilities;
use magit_lsp::protocol::{Effect, KeyModifiers, KeymapDelivery, MessageLevel};
use std::collections::BTreeSet;

/// Everything a refused or aborted merge must leave exactly as it was.
fn snapshot(fixture: &RepoFixture) -> (String, String, String, String) {
    (
        fixture.git(&["rev-parse", "HEAD"]),
        fixture.git(&["write-tree"]),
        fixture.git(&["status", "--porcelain"]),
        std::fs::read_to_string(fixture.path().join("f.txt")).expect("read f.txt"),
    )
}

/// Conflict-relevant state that remains readable while the index is unmerged.
fn conflict_snapshot(fixture: &RepoFixture) -> (String, String, String, String, String) {
    (
        fixture.git(&["rev-parse", "HEAD"]),
        fixture.git(&["status", "--porcelain"]),
        fixture.git(&["diff", "--name-only", "--diff-filter=U"]),
        fixture.git(&["ls-files", "-u"]),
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

/// The paths carried by the first structured merge-tool effect.
fn merge_tool_paths(effects: &[Effect]) -> Option<Vec<String>> {
    effects.iter().find_map(|effect| match effect {
        Effect::OpenMergeTool { paths } => Some(paths.clone()),
        _ => None,
    })
}

/// Rich capabilities declaring exactly the listed optional effects.
fn rich_caps(effects: &[&str]) -> RichCapabilities {
    RichCapabilities {
        keys: KeymapDelivery::Dynamic,
        modifiers: KeyModifiers::Full,
        layout: BTreeSet::new(),
        effects: effects.iter().map(|effect| effect.to_string()).collect(),
        prompts: BTreeSet::new(),
        pick: None,
    }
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

#[test]
fn conflicted_merge_emits_the_structured_merge_tool_effect() {
    let (fixture, _topic) = diverged_history();
    let (mut test, _render) = TestSession::open_status(&fixture, Profile::Standard);
    test.ack();
    test.ui.reply_text(Some("topic".to_string()));
    test.invoke_ui("merge.plain");

    test.session
        .set_rich_capabilities(Some(rich_caps(&["openMergeTool"])));
    let result = test.invoke("merge.mergetool");

    assert_eq!(
        merge_tool_paths(&result.effects).as_deref(),
        Some(["f.txt".to_string()].as_slice()),
        "the conflicted merge emits one structured effect carrying the unmerged path: {:?}",
        result.effects
    );
    assert!(
        !result
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::Message { .. })),
        "the structured effect replaces the warning message: {:?}",
        result.effects
    );
    assert_eq!(
        magit_lsp::commands::required_effects("merge.mergetool"),
        [magit_lsp::commands::EffectKind::OpenMergeTool].as_slice(),
        "the command declares the optional merge-tool effect"
    );
    assert_eq!(
        magit_lsp::commands::effect_kind(&Effect::OpenMergeTool { paths: vec![] }),
        Some(magit_lsp::commands::EffectKind::OpenMergeTool),
        "the effect maps to its declared kind"
    );
}

#[test]
fn mergetool_refuses_without_a_merge_and_preserves_state() {
    let (fixture, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    let before = snapshot(&fixture);

    let (mut test, _render) = TestSession::open_status(&fixture, Profile::Standard);
    test.ack();
    let result = test.invoke("merge.mergetool");

    let (text, hint) = warning(&result.effects).expect("opening the tool without a merge warns");
    assert!(
        text.contains("No merge"),
        "the refusal names the missing merge: {text}"
    );
    assert!(
        hint.as_ref().is_some_and(|hint| !hint.is_empty()),
        "the refusal carries a next-step hint: {hint:?}"
    );
    assert_eq!(
        merge_tool_paths(&result.effects),
        None,
        "a refusal emits no structured merge-tool effect: {:?}",
        result.effects
    );
    assert_eq!(
        snapshot(&fixture),
        before,
        "a refused merge tool leaves HEAD, index, worktree and status untouched"
    );
}

#[test]
fn mergetool_refuses_a_clean_merge_and_preserves_merge_head() {
    let (fixture, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    fixture.git(&["checkout", "-b", "topic"]);
    common::write(&fixture.path().join("topic.txt"), "topic\n");
    fixture.git(&["add", "topic.txt"]);
    fixture.git(&["commit", "-m", "topic"]);
    fixture.git(&["checkout", "main"]);
    common::write(&fixture.path().join("main.txt"), "main\n");
    fixture.git(&["add", "main.txt"]);
    fixture.git(&["commit", "-m", "main"]);
    fixture.git(&["merge", "--no-commit", "--no-ff", "topic"]);
    let repo = GitRepo::open(fixture.path()).expect("open repository");
    assert_eq!(
        repo.merge_state().expect("read merge state"),
        Some(MergeState { conflicted: false }),
        "the fixture leaves MERGE_HEAD without unresolved paths"
    );
    let before = snapshot(&fixture);

    let (mut test, _render) = TestSession::open_status(&fixture, Profile::Standard);
    test.ack();
    let result = test.invoke("merge.mergetool");

    let (text, hint) = warning(&result.effects).expect("a clean merge refuses the tool");
    assert!(
        text.contains("no unresolved conflicts"),
        "the refusal names the clean merge: {text}"
    );
    assert!(
        hint.as_ref().is_some_and(|hint| !hint.is_empty()),
        "the refusal carries a next-step hint: {hint:?}"
    );
    assert_eq!(
        merge_tool_paths(&result.effects),
        None,
        "a clean merge emits no structured merge-tool effect: {:?}",
        result.effects
    );
    assert_eq!(
        repo.merge_state().expect("read merge state"),
        Some(MergeState { conflicted: false }),
        "the refusal preserves MERGE_HEAD"
    );
    assert_eq!(
        snapshot(&fixture),
        before,
        "the refusal leaves HEAD, index, worktree and status untouched"
    );
}

#[test]
fn mergetool_without_the_declared_capability_preserves_conflict_state() {
    let (fixture, _topic) = diverged_history();
    let (mut test, _render) = TestSession::open_status(&fixture, Profile::Standard);
    test.ack();
    test.ui.reply_text(Some("topic".to_string()));
    test.invoke_ui("merge.plain");
    let before = conflict_snapshot(&fixture);
    let repo = GitRepo::open(fixture.path()).expect("open repository");

    test.session.set_rich_capabilities(Some(rich_caps(&[])));
    let result = test.invoke("merge.mergetool");

    let (text, _) = warning(&result.effects).expect("the missing capability warns");
    assert!(
        text.contains("openMergeTool"),
        "the refusal names the missing capability: {text}"
    );
    assert_eq!(
        merge_tool_paths(&result.effects),
        None,
        "an unsupported capability emits no structured merge-tool effect: {:?}",
        result.effects
    );
    assert_eq!(
        repo.merge_state().expect("read merge state"),
        Some(MergeState { conflicted: true }),
        "the refusal keeps MERGE_HEAD and unmerged paths"
    );
    assert_eq!(
        conflict_snapshot(&fixture),
        before,
        "the refusal makes no Git mutation"
    );
}
