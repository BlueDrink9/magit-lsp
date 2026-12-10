//! Applying a plain patch prompts for a path, preflights with `--check`, and
//! refuses without touching the worktree or index.

use magit_lsp_test_support as common;

use common::*;
use magit_lsp::config::Profile;
use magit_lsp::protocol::{Effect, MessageLevel, PromptValue, ViewInvokeParams};
use magit_lsp::session::{Execution, InvokeResult};

fn repo_with_base() -> RepoFixture {
    let (repo, _) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    repo
}

fn worktree(repo: &RepoFixture) -> String {
    std::fs::read_to_string(repo.path().join("f.txt")).expect("read f.txt")
}

/// Write `name` as the diff from `base` to `content`, restoring the worktree.
fn write_patch(repo: &RepoFixture, name: &str, content: &str) {
    common::write(&repo.path().join("f.txt"), content);
    let patch = repo.git(&["diff"]);
    common::write(&repo.path().join(name), &patch);
    repo.git(&["checkout", "--", "f.txt"]);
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

fn invoke_answering(test: &mut TestSession, command: &str, answer: PromptValue) -> InvokeResult {
    let started = test
        .session
        .start_invoke(&ViewInvokeParams {
            view_id: test.view_id().to_string(),
            command: command.to_string(),
            version: Some(test.version()),
            cursor: None,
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

fn index_bytes(repo: &RepoFixture) -> Vec<u8> {
    std::fs::read(repo.path().join(".git/index")).expect("read index")
}

#[test]
fn apply_plain_applies_the_patch_reports_success_and_refreshes() {
    let repo = repo_with_base();
    write_patch(&repo, "change.patch", "changed\n");

    let (mut test, _) = TestSession::open_status_at(&repo, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let result = invoke_answering(
        &mut test,
        "patch.apply-plain",
        PromptValue::Text("change.patch".into()),
    );

    assert!(
        common::message_texts(&result.effects)
            .iter()
            .any(|text| text.contains("Applied patch") && text.contains("change.patch")),
        "a success info message names the patch: {:?}",
        result.effects
    );
    assert_eq!(
        worktree(&repo),
        "changed\n",
        "the patch reaches the worktree"
    );
    assert!(result.render.is_some(), "the view refreshes after applying");
}

#[test]
fn apply_plain_accepts_absolute_in_repo_path() {
    let repo = repo_with_base();
    write_patch(&repo, "change.patch", "changed\n");
    let absolute = repo
        .path()
        .join("change.patch")
        .to_string_lossy()
        .into_owned();

    let (mut test, _) = TestSession::open_status_at(&repo, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let result = invoke_answering(&mut test, "patch.apply-plain", PromptValue::Text(absolute));

    assert!(
        common::message_texts(&result.effects)
            .iter()
            .any(|text| text.contains("Applied patch") && text.contains("change.patch")),
        "a success info message names the patch: {:?}",
        result.effects
    );
    assert_eq!(
        worktree(&repo),
        "changed\n",
        "the patch reaches the worktree"
    );
    assert!(result.render.is_some(), "the view refreshes after applying");
}

#[test]
fn apply_plain_accepts_nested_path_with_spaces() {
    let repo = repo_with_base();
    write_patch(&repo, "nested dir/change.patch", "changed\n");

    let (mut test, _) = TestSession::open_status_at(&repo, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let result = invoke_answering(
        &mut test,
        "patch.apply-plain",
        PromptValue::Text("nested dir/change.patch".into()),
    );

    assert!(
        common::message_texts(&result.effects)
            .iter()
            .any(|text| text.contains("Applied patch") && text.contains("change.patch")),
        "a success info message names the patch: {:?}",
        result.effects
    );
    assert_eq!(
        worktree(&repo),
        "changed\n",
        "the patch reaches the worktree"
    );
    assert!(result.render.is_some(), "the view refreshes after applying");
}

#[test]
fn patch_failing_check_is_refused_without_mutating_worktree_or_index() {
    let repo = repo_with_base();
    write_patch(&repo, "change.patch", "changed\n");
    // A local edit makes the recorded patch no longer apply.
    common::write(&repo.path().join("f.txt"), "local\n");

    let (mut test, _) = TestSession::open_status_at(&repo, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let worktree_before = std::fs::read(repo.path().join("f.txt")).expect("read f.txt");
    let index_before = index_bytes(&repo);

    let result = invoke_answering(
        &mut test,
        "patch.apply-plain",
        PromptValue::Text("change.patch".into()),
    );

    let warnings = warns(&result.effects);
    assert_eq!(warnings.len(), 1, "one refusal: {:?}", result.effects);
    assert!(
        warnings[0].contains("change.patch"),
        "the refusal names the patch: {}",
        warnings[0]
    );
    assert_eq!(
        std::fs::read(repo.path().join("f.txt")).expect("read f.txt"),
        worktree_before,
        "the worktree is unchanged"
    );
    assert_eq!(index_bytes(&repo), index_before, "the index is unchanged");
}

#[test]
fn out_of_repo_patch_path_is_refused_without_mutation() {
    let repo = repo_with_base();
    let outside = repo
        .path()
        .parent()
        .expect("fixture parent")
        .join("t085-outside.patch");
    common::write(&outside, "not a patch\n");

    let (mut test, _) = TestSession::open_status_at(&repo, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let worktree_before = std::fs::read(repo.path().join("f.txt")).expect("read f.txt");
    let index_before = index_bytes(&repo);

    let result = invoke_answering(
        &mut test,
        "patch.apply-plain",
        PromptValue::Text(outside.to_string_lossy().into_owned()),
    );
    let _ = std::fs::remove_file(&outside);

    let warnings = warns(&result.effects);
    assert_eq!(warnings.len(), 1, "one refusal: {:?}", result.effects);
    assert!(
        warnings[0].contains("t085-outside.patch") && warnings[0].contains("outside"),
        "the refusal names the out-of-repo patch: {}",
        warnings[0]
    );
    assert_eq!(
        std::fs::read(repo.path().join("f.txt")).expect("read f.txt"),
        worktree_before,
        "the worktree is unchanged"
    );
    assert_eq!(index_bytes(&repo), index_before, "the index is unchanged");
}

#[test]
fn missing_patch_path_is_refused_without_mutation() {
    let repo = repo_with_base();

    let (mut test, _) = TestSession::open_status_at(&repo, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let worktree_before = std::fs::read(repo.path().join("f.txt")).expect("read f.txt");
    let index_before = index_bytes(&repo);

    let result = invoke_answering(
        &mut test,
        "patch.apply-plain",
        PromptValue::Text("missing.patch".into()),
    );

    let warnings = warns(&result.effects);
    assert_eq!(warnings.len(), 1, "one refusal: {:?}", result.effects);
    assert!(
        warnings[0].contains("missing.patch"),
        "the refusal names the patch: {}",
        warnings[0]
    );
    assert_eq!(
        std::fs::read(repo.path().join("f.txt")).expect("read f.txt"),
        worktree_before,
        "the worktree is unchanged"
    );
    assert_eq!(index_bytes(&repo), index_before, "the index is unchanged");
}
