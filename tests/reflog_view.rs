//! The server-rendered reflog view.

use magit_lsp_test_support as common;

use common::*;
use magit_lsp::config::Profile;
use magit_lsp::protocol::{Cursor, Effect};
use magit_lsp::tree::NodeKind;
use magit_lsp::view::{Placement, ViewKind};

fn open_reflog(test: &mut TestSession) -> String {
    test.open_view(
        "reflog-1",
        ViewKind::Other("reflog".to_string()),
        Placement::Main,
        WIDE_VIEWPORT,
    );
    test.view_id().to_string()
}

#[test]
fn reflog_view_renders_one_row_per_entry_with_its_commit() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .commit("tip", [("f.txt", "tip\n")])
        .build();
    let base = tmp.git(&["rev-parse", "HEAD^"]).trim().to_string();
    let tip = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let reflog_id = open_reflog(&mut test);

    let view = test.session().views().get(&reflog_id).unwrap();
    assert_eq!(view.kind(), &ViewKind::Other("reflog".to_string()));

    let tree = test.tree_of(&reflog_id);
    let rows: Vec<&str> = tree
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Commit)
        .filter_map(|node| node.commit.as_deref())
        .collect();
    assert_eq!(rows, vec![tip.as_str(), base.as_str()], "one row per entry");

    let text = test.text_of(&reflog_id).join("\n");
    assert!(text.contains("HEAD@{0}"), "newest selector: {text}");
    assert!(text.contains("HEAD@{1}"), "older selector: {text}");
}

#[test]
fn confirm_on_a_reflog_entry_opens_the_revision_view_for_its_commit() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("older commit\n\nolder body line", [("f.txt", "old\n")])
        .commit("tip commit\n\ntip body line", [("f.txt", "tip\n")])
        .build();
    let older = tmp.git(&["rev-parse", "HEAD^"]).trim().to_string();

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let reflog_id = open_reflog(&mut test);
    test.ack();

    let line = {
        let tree = test.tree_of(&reflog_id);
        tree.nodes
            .iter()
            .find(|node| node.commit.as_deref() == Some(older.as_str()))
            .expect("the older reflog entry row names its commit")
            .start_line
    };
    test.set_cursor(Cursor { line, column: 0 });
    let result = test.press("Enter");

    let revision_id = test.view_id().to_string();
    assert_ne!(revision_id, reflog_id, "confirm opens the revision above");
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
        text.contains("older body line"),
        "the selected entry's commit detail: {text}"
    );
    assert!(
        !text.contains("tip body line"),
        "the revision is the entry's commit, not HEAD: {text}"
    );
}

#[test]
fn quitting_the_reflog_view_returns_focus_to_the_calling_view() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let status_id = test.view_id().to_string();
    let reflog_id = open_reflog(&mut test);
    assert_ne!(
        reflog_id, status_id,
        "the reflog view opens above the status"
    );

    let result = test.press("q");
    assert!(
        result
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::PopView { view_id } if view_id == &reflog_id)),
        "q pops the reflog view: {:?}",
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
    assert!(test.session().views().get(&reflog_id).is_none());
    assert!(test.session().views().get(&status_id).is_some());
}

#[test]
fn empty_reflog_renders_a_message_row() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    tmp.git(&["reflog", "expire", "--expire=now", "--all"]);

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let reflog_id = open_reflog(&mut test);

    let text = test.text_of(&reflog_id).join("\n");
    assert!(text.contains("No reflog entries"), "message row: {text}");
    assert!(
        !test
            .tree_of(&reflog_id)
            .nodes
            .iter()
            .any(|node| node.kind == NodeKind::Commit),
        "no entry rows for an empty reflog"
    );
}

#[test]
fn unborn_repository_renders_a_message_row() {
    let (tmp, _repo) = RepoFixture::new().unborn().build();

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let reflog_id = open_reflog(&mut test);

    let text = test.text_of(&reflog_id).join("\n");
    assert!(text.contains("No reflog entries"), "message row: {text}");
}
