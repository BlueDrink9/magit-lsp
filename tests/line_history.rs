//! The server-rendered line-history view.

use magit_lsp_test_support as common;

use common::*;
use magit_lsp::config::Profile;
use magit_lsp::protocol::{Cursor, Effect};
use magit_lsp::tree::NodeKind;
use magit_lsp::view::{Placement, ViewKind};
use serde_json::json;

fn line_history_kind() -> ViewKind {
    ViewKind::Other("line-history".to_string())
}

fn open_line_history(test: &mut TestSession, id: &str, path: &str, start: u64, end: u64) -> String {
    test.open_view_with_args(
        id,
        line_history_kind(),
        Placement::Main,
        WIDE_VIEWPORT,
        &json!({ "path": path, "start": start, "end": end }),
    );
    test.view_id().to_string()
}

#[test]
fn line_history_view_renders_one_row_per_touching_commit_newest_first() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "one\n")])
        .commit("second", [("f.txt", "two\n")])
        .commit("third", [("f.txt", "three\n")])
        .build();
    let base = tmp.git(&["rev-parse", "HEAD^^"]).trim().to_string();
    let second = tmp.git(&["rev-parse", "HEAD^"]).trim().to_string();
    let third = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let view_id = open_line_history(&mut test, "lh-1", "f.txt", 1, 1);

    let view = test.session().views().get(&view_id).unwrap();
    assert_eq!(view.kind(), &line_history_kind());
    assert_eq!(view.descriptor().scope.as_str(), "refs");

    let tree = test.tree_of(&view_id);
    let rows: Vec<&str> = tree
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Commit)
        .filter_map(|node| node.commit.as_deref())
        .collect();
    assert_eq!(
        rows,
        vec![third.as_str(), second.as_str(), base.as_str()],
        "one row per touching commit, newest first"
    );

    let text = test.text_of(&view_id).join("\n");
    assert!(text.contains("third"), "newest subject: {text}");
    assert!(text.contains("second"), "middle subject: {text}");
    assert!(text.contains("base"), "oldest subject: {text}");
}

#[test]
fn confirm_on_a_line_history_row_opens_the_revision_view_for_its_commit() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base\n\nbase body line", [("f.txt", "one\n")])
        .commit("second\n\nsecond body line", [("f.txt", "two\n")])
        .commit("third\n\nthird body line", [("f.txt", "three\n")])
        .build();
    let second = tmp.git(&["rev-parse", "HEAD^"]).trim().to_string();

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let view_id = open_line_history(&mut test, "lh-1", "f.txt", 1, 1);
    test.ack();

    let line = {
        let tree = test.tree_of(&view_id);
        tree.nodes
            .iter()
            .find(|node| node.commit.as_deref() == Some(second.as_str()))
            .expect("the second commit's row names its commit")
            .start_line
    };
    test.set_cursor(Cursor { line, column: 0 });
    let result = test.press("Enter");

    let revision_id = test.view_id().to_string();
    assert_ne!(revision_id, view_id, "confirm opens the revision above");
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
        text.contains("second body line"),
        "the selected row's commit detail: {text}"
    );
    assert!(
        !text.contains("third body line"),
        "the revision is the row's commit, not HEAD: {text}"
    );
}

#[test]
fn quitting_the_line_history_view_returns_focus_to_the_calling_view() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "one\n")])
        .build();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let status_id = test.view_id().to_string();
    let history_id = open_line_history(&mut test, "lh-1", "f.txt", 1, 1);
    assert_ne!(
        history_id, status_id,
        "the line-history view opens above the status"
    );

    let result = test.press("q");
    assert!(
        result
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::PopView { view_id } if view_id == &history_id)),
        "q pops the line-history view: {:?}",
        result.effects
    );
    assert!(
        result
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::FocusView { view_id } if view_id == &status_id)),
        "focus returns to the calling status view: {:?}",
        result.effects
    );
    assert_eq!(test.view_id(), status_id);
    assert!(test.session().views().get(&history_id).is_none());
    assert!(test.session().views().get(&status_id).is_some());
}

#[test]
fn a_range_with_no_history_renders_a_message_row() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "one\n")])
        .build();

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let view_id = open_line_history(&mut test, "lh-1", "f.txt", 100, 100);

    let text = test.text_of(&view_id).join("\n");
    assert!(
        text.contains("No history for this line range"),
        "message row: {text}"
    );
    assert!(
        !test
            .tree_of(&view_id)
            .nodes
            .iter()
            .any(|node| node.kind == NodeKind::Commit),
        "no commit rows for a range with no history"
    );
}
