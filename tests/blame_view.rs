//! The server-rendered blame view.

use magit_lsp_test_support as common;

use common::*;
use magit_lsp::config::Profile;
use magit_lsp::protocol::{Cursor, Effect};
use magit_lsp::tree::NodeKind;
use magit_lsp::view::{Placement, ViewKind};
use serde_json::json;

fn blame_kind() -> ViewKind {
    ViewKind::Other("blame".to_string())
}

fn open_blame(test: &mut TestSession, id: &str, path: &str, revision: Option<&str>) -> String {
    let args = match revision {
        Some(revision) => json!({ "path": path, "revision": revision }),
        None => json!({ "path": path }),
    };
    test.open_view_with_args(id, blame_kind(), Placement::Main, WIDE_VIEWPORT, &args);
    test.view_id().to_string()
}

#[test]
fn blame_view_renders_one_annotated_row_per_line() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base commit", [("f.txt", "one\n")])
        .commit("second commit", [("f.txt", "one\ntwo\n")])
        .build();
    let base = tmp.git(&["rev-parse", "HEAD^"]).trim().to_string();
    let second = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let view_id = open_blame(&mut test, "blame-1", "f.txt", None);

    let view = test.session().views().get(&view_id).unwrap();
    assert_eq!(view.kind(), &blame_kind());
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
        vec![base.as_str(), second.as_str()],
        "one row per file line, in file order"
    );

    let text = test.text_of(&view_id).join("\n");
    assert!(
        text.contains(&base[..8]),
        "short hash of the first line's commit: {text}"
    );
    assert!(
        text.contains(&second[..8]),
        "short hash of the second line's commit: {text}"
    );
    assert!(text.contains("Test User"), "author name: {text}");
    assert!(text.contains("2000-01-01"), "author date: {text}");
    assert!(text.contains("base commit"), "first line summary: {text}");
    assert!(
        text.contains("second commit"),
        "second line summary: {text}"
    );
}

#[test]
fn blame_view_accepts_an_explicit_revision() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base commit", [("f.txt", "one\n")])
        .commit("second commit", [("f.txt", "one\ntwo\n")])
        .build();
    let base = tmp.git(&["rev-parse", "HEAD^"]).trim().to_string();

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let view_id = open_blame(&mut test, "blame-1", "f.txt", Some("HEAD^"));

    let tree = test.tree_of(&view_id);
    let rows: Vec<&str> = tree
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Commit)
        .filter_map(|node| node.commit.as_deref())
        .collect();
    assert_eq!(
        rows,
        vec![base.as_str()],
        "the revision's single line is blamed to its commit"
    );
}

#[test]
fn confirm_on_a_blame_row_opens_the_revision_view_for_its_commit() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base\n\nbase body line", [("f.txt", "one\n")])
        .commit("second\n\nsecond body line", [("f.txt", "one\ntwo\n")])
        .build();
    let base = tmp.git(&["rev-parse", "HEAD^"]).trim().to_string();

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let view_id = open_blame(&mut test, "blame-1", "f.txt", None);
    test.ack();

    let line = {
        let tree = test.tree_of(&view_id);
        tree.nodes
            .iter()
            .find(|node| node.commit.as_deref() == Some(base.as_str()))
            .expect("the first line's row names its commit")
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
        text.contains("base body line"),
        "the selected row's commit detail: {text}"
    );
    assert!(
        !text.contains("second body line"),
        "the revision is the row's commit, not HEAD: {text}"
    );
}

#[test]
fn blame_on_an_unwalkable_target_renders_a_message_row() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "one\n")])
        .build();
    write(&tmp.path().join("untracked.txt"), "never committed\n");

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let view_id = open_blame(&mut test, "blame-1", "untracked.txt", None);

    let text = test.text_of(&view_id).join("\n");
    assert!(
        text.contains("No blame for this file"),
        "message row: {text}"
    );
    assert!(
        !test
            .tree_of(&view_id)
            .nodes
            .iter()
            .any(|node| node.kind == NodeKind::Commit),
        "no commit rows for an unblameable target"
    );
}
