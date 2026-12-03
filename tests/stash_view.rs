//! The server-rendered stash list view.

use std::collections::BTreeMap;

use magit_lsp_test_support as common;

use common::*;
use magit_lsp::config::Profile;
use magit_lsp::protocol::{Cursor, Effect};
use magit_lsp::tree::NodeKind;
use magit_lsp::view::{Placement, ViewKind};

fn open_stash(test: &mut TestSession) -> String {
    test.open_view(
        "stash-1",
        ViewKind::Other("stash".to_string()),
        Placement::Main,
        WIDE_VIEWPORT,
    );
    test.view_id().to_string()
}

fn stash(test: &RepoFixture, content: &str, message: &str) {
    common::write(&test.path().join("f.txt"), content);
    test.git(&["add", "f.txt"]);
    test.git(&["stash", "push", "-m", message]);
}

fn ids_by_commit(test: &TestSession, view_id: &str) -> BTreeMap<String, String> {
    test.tree_of(view_id)
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Commit)
        .filter_map(|node| node.commit.clone().map(|commit| (commit, node.id.clone())))
        .collect()
}

#[test]
fn stash_list_renders_one_row_per_entry_keyed_by_its_commit() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    stash(&tmp, "first\n", "first stash");
    stash(&tmp, "second\n", "second stash");

    let expected: Vec<String> = tmp
        .git(&["stash", "list", "--format=%H"])
        .lines()
        .map(|line| line.trim().to_string())
        .filter(|line| !line.is_empty())
        .collect();
    assert_eq!(expected.len(), 2, "two stashes to list");

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let stash_id = open_stash(&mut test);

    let view = test.session().views().get(&stash_id).unwrap();
    assert_eq!(view.kind(), &ViewKind::Other("stash".to_string()));

    let tree = test.tree_of(&stash_id);
    let rows: Vec<&str> = tree
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Commit)
        .filter_map(|node| node.commit.as_deref())
        .collect();
    assert_eq!(
        rows,
        expected.iter().map(String::as_str).collect::<Vec<_>>(),
        "one row per entry, in `git stash list` order"
    );
    assert!(
        tree.nodes
            .iter()
            .filter(|node| node.kind == NodeKind::Commit)
            .all(|node| !node.id.contains("stash@")),
        "the positional name is never an id"
    );

    let text = test.text_of(&stash_id).join("\n");
    assert!(text.contains("stash@{0}"), "newest positional name: {text}");
    assert!(text.contains("stash@{1}"), "older positional name: {text}");
    assert!(text.contains("second stash"), "entry message: {text}");
}

#[test]
fn empty_stash_list_renders_a_message_row() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let stash_id = open_stash(&mut test);

    let text = test.text_of(&stash_id).join("\n");
    assert!(text.contains("No stashes"), "message row: {text}");
    assert!(
        !test
            .tree_of(&stash_id)
            .nodes
            .iter()
            .any(|node| node.kind == NodeKind::Commit),
        "no entry rows for an empty stash list"
    );
}

#[test]
fn confirm_on_a_stash_row_opens_the_revision_view_for_its_commit() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("tip commit\n\ntip body line", [("f.txt", "tip\n")])
        .build();
    stash(&tmp, "stashed\n", "stashed older body");
    let stash_commit = tmp.git(&["rev-parse", "stash@{0}"]).trim().to_string();

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let stash_id = open_stash(&mut test);
    test.ack();

    let line = {
        let tree = test.tree_of(&stash_id);
        tree.nodes
            .iter()
            .find(|node| node.commit.as_deref() == Some(stash_commit.as_str()))
            .expect("the stash row names its commit")
            .start_line
    };
    test.set_cursor(Cursor { line, column: 0 });
    let result = test.press("Enter");

    let revision_id = test.view_id().to_string();
    assert_ne!(revision_id, stash_id, "confirm opens the revision above");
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
        text.contains("stashed older body"),
        "the selected stash's commit detail: {text}"
    );
    assert!(
        !text.contains("tip body line"),
        "the revision is the stash commit, not HEAD: {text}"
    );
}

#[test]
fn refresh_keeps_surviving_rows_under_their_commit_keyed_ids() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    stash(&tmp, "first\n", "first stash");
    stash(&tmp, "second\n", "second stash");

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let stash_id = open_stash(&mut test);
    let before = ids_by_commit(&test, &stash_id);
    assert_eq!(before.len(), 2);

    // Add a neighboring entry; the two survivors keep their commit-keyed ids.
    stash(&tmp, "third\n", "third stash");
    assert!(
        test.refresh().is_some(),
        "refresh re-renders the stash view"
    );
    let after_add = ids_by_commit(&test, &stash_id);
    assert_eq!(after_add.len(), 3);
    for (commit, id) in &before {
        assert_eq!(
            after_add.get(commit),
            Some(id),
            "surviving entry {commit} keeps its id"
        );
    }

    // Drop the newest neighbor; the two survivors still keep their ids.
    tmp.git(&["stash", "drop", "stash@{0}"]);
    assert!(
        test.refresh().is_some(),
        "refresh re-renders after the drop"
    );
    let after_drop = ids_by_commit(&test, &stash_id);
    assert_eq!(after_drop.len(), 2);
    for (commit, id) in &before {
        assert_eq!(
            after_drop.get(commit),
            Some(id),
            "surviving entry {commit} keeps its id after the drop"
        );
    }
}
