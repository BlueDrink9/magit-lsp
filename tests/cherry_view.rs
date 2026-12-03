//! The server-rendered `git cherry` view.

use magit_lsp_test_support as common;

use common::*;
use magit_lsp::commands::{registry, CommandStatus, Scope};
use magit_lsp::config::Profile;
use magit_lsp::protocol::{Cursor, Effect, MessageLevel};
use magit_lsp::tree::NodeKind;
use magit_lsp::view::{Placement, ViewKind};
use serde_json::json;

/// A repository with a feature branch that replays one upstream commit and
/// adds one of its own, so `git cherry main feature` reports both signs.
fn diverged_fixture() -> (RepoFixture, String, String) {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("base.txt", "base\n")])
        .commit("upstream one", [("one.txt", "one\n")])
        .commit("upstream tip", [("tip.txt", "tip\n")])
        .build();
    tmp.git(&["checkout", "-b", "feature", "HEAD~2"]);
    // Commit a feature-only change first so the replayed patch has a different
    // parent: the cherry-pick then creates a distinct commit whose patch is
    // still equivalent to `main~1`, which `git cherry` reports with `-`.
    std::fs::write(tmp.path().join("feature.txt"), "feature\n").unwrap();
    tmp.git(&["add", "feature.txt"]);
    tmp.git(&["commit", "-m", "feature only\n\nfeature body line"]);
    tmp.git(&["cherry-pick", "main~1"]);

    let replayed = tmp.git(&["rev-parse", "feature"]).trim().to_string();
    let added = tmp.git(&["rev-parse", "feature~1"]).trim().to_string();
    (tmp, replayed, added)
}

fn open_cherries_at_diverge(test: &mut TestSession) -> String {
    let (descriptor, _render) = test.open_view_with_args(
        "cherries-1",
        ViewKind::Other("cherries".to_string()),
        Placement::Main,
        WIDE_VIEWPORT,
        &json!({ "upstream": "main", "head": "feature" }),
    );
    descriptor.id
}

#[test]
fn cherry_view_renders_one_row_per_entry_with_full_oids_and_signs() {
    let (tmp, replayed, added) = diverged_fixture();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let cherry_id = open_cherries_at_diverge(&mut test);

    let view = test.session().views().get(&cherry_id).unwrap();
    assert_eq!(view.kind(), &ViewKind::Other("cherries".to_string()));
    assert_eq!(view.descriptor().scope.as_str(), "refs");

    let tree = test.tree_of(&cherry_id);
    let rows: Vec<&str> = tree
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Commit)
        .filter_map(|node| node.commit.as_deref())
        .collect();
    assert_eq!(rows.len(), 2, "one row per git cherry entry: {rows:?}");
    assert!(
        rows.contains(&added.as_str()),
        "the new commit row: {rows:?}"
    );
    assert!(
        rows.contains(&replayed.as_str()),
        "the replayed commit row: {rows:?}"
    );

    // The oracle is the fixture's own `git cherry` output: the markers the
    // view renders must agree with the CLI for the same two refs.
    let cli = tmp.git(&["cherry", "--no-abbrev", "-v", "main", "feature"]);
    assert!(
        cli.lines()
            .any(|line| line == format!("+ {added} feature only")),
        "added commit has no upstream patch: {cli}"
    );
    assert!(
        cli.lines()
            .any(|line| line == format!("- {replayed} upstream one")),
        "replayed commit's patch is present upstream: {cli}"
    );

    let added_node = tree
        .nodes
        .iter()
        .find(|node| node.commit.as_deref() == Some(added.as_str()))
        .expect("added commit row");
    assert_eq!(
        tree.lines[added_node.start_line],
        format!("  + {} feature only", &added[..8])
    );
    let replayed_node = tree
        .nodes
        .iter()
        .find(|node| node.commit.as_deref() == Some(replayed.as_str()))
        .expect("replayed commit row");
    assert_eq!(
        tree.lines[replayed_node.start_line],
        format!("  - {} upstream one", &replayed[..8])
    );
}

#[test]
fn confirm_on_a_cherry_row_opens_the_revision_view_for_its_commit() {
    let (tmp, _replayed, added) = diverged_fixture();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let cherry_id = open_cherries_at_diverge(&mut test);
    test.ack();

    let line = {
        let tree = test.tree_of(&cherry_id);
        tree.nodes
            .iter()
            .find(|node| node.commit.as_deref() == Some(added.as_str()))
            .expect("the added commit row names its commit")
            .start_line
    };
    test.set_cursor(Cursor { line, column: 0 });
    let result = test.press("Enter");

    let revision_id = test.view_id().to_string();
    assert_ne!(revision_id, cherry_id, "confirm opens the revision above");
    let view = test.session().views().get(&revision_id).unwrap();
    assert_eq!(view.kind(), &ViewKind::Other("revision".to_string()));
    assert!(
        result
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::PushView { descriptor } if descriptor.kind == ViewKind::Other("revision".into()))),
        "confirm pushes a revision view: {:?}",
        result.effects
    );
    let text = test.text_of(&revision_id).join("\n");
    assert!(
        text.contains("feature body line"),
        "the selected row's commit detail: {text}"
    );
    assert!(
        !text.contains("upstream tip"),
        "the revision is the row's commit, not the upstream tip: {text}"
    );
}

#[test]
fn open_cherries_is_an_implemented_status_command() {
    let command = registry().get("open.cherries").expect("registered");
    assert_eq!(command.scope, Scope::Status);
    assert_eq!(command.status, CommandStatus::Implemented);
}

#[test]
fn opening_cherries_with_head_equal_to_upstream_renders_a_message_row() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("base.txt", "base\n")])
        .build();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let status_id = test.view_id().to_string();

    let result = test.invoke_args(
        "open.cherries",
        json!({ "upstream": "main", "head": "main" }),
    );
    assert!(
        result
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::PushView { descriptor } if descriptor.kind == ViewKind::Other("cherries".into()))),
        "open.cherries pushes the cherry view: {:?}",
        result.effects
    );
    let cherry_id = test.view_id().to_string();
    assert_ne!(cherry_id, status_id);

    let text = test.text_of(&cherry_id).join("\n");
    assert!(text.contains("No commits"), "message row: {text}");
    assert!(
        !test
            .tree_of(&cherry_id)
            .nodes
            .iter()
            .any(|node| node.kind == NodeKind::Commit),
        "no commit rows when head equals upstream"
    );
}

#[test]
fn a_cherry_failure_reports_a_message_and_pushes_no_view() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("base.txt", "base\n")])
        .build();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let status_id = test.view_id().to_string();

    let result = test.invoke_args(
        "open.cherries",
        json!({ "upstream": "no-such-ref", "head": "main" }),
    );
    assert!(
        result.effects.iter().any(|effect| matches!(
            effect,
            Effect::Message {
                level: MessageLevel::Error,
                ..
            }
        )),
        "an unknown upstream is a user-facing error message: {:?}",
        result.effects
    );
    assert!(
        !result
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::PushView { .. })),
        "a failed cherry read pushes no view: {:?}",
        result.effects
    );
    assert_eq!(test.view_id(), status_id, "focus stays on the calling view");
    assert_eq!(test.session().views().iter().count(), 1);
}
