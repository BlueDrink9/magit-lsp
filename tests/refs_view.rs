//! The server-rendered refs view.

use magit_lsp_test_support as common;

use common::*;
use magit_lsp::config::Profile;
use magit_lsp::protocol::{Cursor, Effect};
use magit_lsp::view::{Placement, ViewKind};

fn open_refs(test: &mut TestSession) -> String {
    test.open_view(
        "refs-1",
        ViewKind::Other("refs".to_string()),
        Placement::Main,
        WIDE_VIEWPORT,
    );
    test.view_id().to_string()
}

#[test]
fn refs_view_renders_local_branches_and_tags() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .commit("tip", [("f.txt", "tip\n")])
        .build();
    tmp.git(&["branch", "topic"]);
    tmp.git(&["tag", "v1"]);

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let refs_id = open_refs(&mut test);

    let view = test.session().views().get(&refs_id).unwrap();
    assert_eq!(view.kind(), &ViewKind::Other("refs".to_string()));
    assert_eq!(view.descriptor().scope.as_str(), "refs");

    let text = test.text_of(&refs_id).join("\n");
    assert!(text.contains("Branches"), "branch section: {text}");
    assert!(text.contains("topic"), "the created branch: {text}");
    assert!(text.contains("Tags"), "tag section: {text}");
    assert!(text.contains("v1"), "the created tag: {text}");
}

#[test]
fn confirm_on_a_ref_opens_the_revision_view_for_its_commit() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("older commit\n\nolder body line", [("f.txt", "old\n")])
        .commit("tip commit\n\ntip body line", [("f.txt", "tip\n")])
        .build();
    tmp.git(&["tag", "v1", "HEAD^"]);
    let older = tmp.git(&["rev-parse", "HEAD^"]).trim().to_string();

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let refs_id = open_refs(&mut test);
    test.ack();

    let line = {
        let tree = test.tree_of(&refs_id);
        tree.nodes
            .iter()
            .find(|node| node.label == "v1" && node.commit.as_deref() == Some(older.as_str()))
            .expect("the tag row names the tagged commit")
            .start_line
    };
    test.set_cursor(Cursor { line, column: 0 });
    let result = test.press("Enter");

    let revision_id = test.view_id().to_string();
    assert_ne!(revision_id, refs_id, "confirm opens the revision above");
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
        "the tagged commit's detail: {text}"
    );
    assert!(
        !text.contains("tip body line"),
        "the revision is the ref's commit, not HEAD: {text}"
    );
}

#[test]
fn quitting_the_refs_view_returns_focus_to_the_calling_view() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let status_id = test.view_id().to_string();
    let refs_id = open_refs(&mut test);
    assert_ne!(refs_id, status_id, "the refs view opens above the status");

    let result = test.press("q");
    assert!(
        result
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::PopView { view_id } if view_id == &refs_id)),
        "q pops the refs view: {:?}",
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
    assert!(test.session().views().get(&refs_id).is_none());
    assert!(test.session().views().get(&status_id).is_some());
}

#[test]
fn unknown_other_view_names_still_error_while_refs_opens() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();

    let unknown = test.session_mut().open(
        "unknown-1",
        ViewKind::Other("nope".to_string()),
        Placement::Main,
        WIDE_VIEWPORT,
    );
    assert!(
        unknown.is_err(),
        "an unknown Other view name is still refused"
    );

    let refs_id = open_refs(&mut test);
    assert_eq!(
        test.session().views().get(&refs_id).unwrap().kind(),
        &ViewKind::Other("refs".to_string()),
        "refs opens without a new view kind"
    );
}
