//! The revision view opened from a plain log.

use magit_lsp_test_support as common;

use common::*;
use magit_lsp::config::Profile;
use magit_lsp::git::GitRepo;
use magit_lsp::protocol::{Cursor, Effect};
use magit_lsp::revision_view::RevisionView;
use magit_lsp::view::{Placement, View, ViewKind};
use serde_json::json;

fn ctx() -> magit_lsp::view::Ctx<'static> {
    magit_lsp::view::Ctx {
        viewport: Default::default(),
        pending: &[],
    }
}

#[test]
fn plain_log_confirm_opens_the_revision_view_from_the_commit_node() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("fixture base", [("base.txt", "base\n")])
        .commit(
            "revision subject\n\nrevision body line",
            [("base.txt", "base\nchanged\n"), ("new file.txt", "new\n")],
        )
        .build();
    let head = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();

    test.press("l");
    test.press("l");
    let log_id = test.view_id().to_string();
    test.ack();
    let line = test
        .tree_of(&log_id)
        .nodes
        .iter()
        .find(|node| node.commit.as_deref() == Some(&head))
        .expect("the log renders the commit node")
        .start_line;
    test.set_cursor(Cursor { line, column: 0 });
    test.press("Enter");

    let revision_id = test.view_id().to_string();
    assert_ne!(
        revision_id, log_id,
        "Enter opens the revision above the log"
    );
    let view = test.session().views().get(&revision_id).unwrap();
    assert_eq!(view.kind(), &ViewKind::Other("revision".into()));
    assert_eq!(view.descriptor().scope.as_str(), "revision");
    let text = test.text_of(&revision_id).join("\n");
    assert!(
        text.contains("revision body line"),
        "full message body, not the subject: {text}"
    );
    assert!(text.contains("base.txt"), "file list: {text}");
    assert!(text.contains("new file.txt"), "file list: {text}");
    assert_eq!(
        test.session()
            .views()
            .get(&log_id)
            .map(|view| view.kind().clone()),
        Some(ViewKind::Log),
        "the originating log stays below the revision view"
    );
}

#[test]
fn select_mode_confirm_still_returns_selected_commits_without_opening_a_revision() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("old commit", [("f.txt", "old\n")])
        .commit("new commit", [("f.txt", "new\n")])
        .build();
    let old = tmp.git(&["rev-parse", "HEAD~1"]).trim().to_string();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();

    test.press("l");
    test.press("c");
    let select_id = test.view_id().to_string();
    test.ack();
    assert_eq!(
        test.session()
            .views()
            .get(&select_id)
            .unwrap()
            .descriptor()
            .scope
            .as_str(),
        "log.select"
    );
    let line = test
        .tree_of(&select_id)
        .nodes
        .iter()
        .find(|node| node.commit.as_deref() == Some(&old))
        .expect("the picker renders the commit node")
        .start_line;
    test.set_cursor(Cursor { line, column: 0 });
    let result = test.press("Enter");

    assert!(
        result
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::Clipboard { text } if text == &old)),
        "select mode still returns the selected commit: {:?}",
        result.effects
    );
    assert!(
        !result
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::PushView { descriptor } if descriptor.kind == ViewKind::Other("revision".into()))),
        "select mode does not open a revision view: {:?}",
        result.effects
    );
    assert!(result.opened.is_empty(), "no nested view is opened");
}

#[test]
fn revision_view_renders_cached_message_body_and_file_hunks() {
    let (fixture, _repo) = RepoFixture::new()
        .commit("fixture base", [("base.txt", "base\n")])
        .commit(
            "revision subject\n\nrevision body line",
            [("base.txt", "base\nchanged\n"), ("new file.txt", "new\n")],
        )
        .build();
    let tip = fixture.git(&["rev-parse", "HEAD"]).trim().to_string();
    let base = fixture.git(&["rev-parse", "HEAD^"]).trim().to_string();

    let mut view =
        RevisionView::new(GitRepo::open(fixture.path().to_path_buf()).unwrap(), &tip).unwrap();
    let tree = view.render(&ctx());
    let text = tree.lines.join("\n");
    assert!(text.contains("Revision "), "{text}");
    assert!(
        text.contains("revision body line"),
        "message body beyond the subject: {text}"
    );
    assert!(
        text.contains("base.txt") && text.contains("new file.txt"),
        "{text}"
    );
    assert!(text.contains("@@ -1,1 +1,2 @@"), "hunk header: {text}");
    assert!(
        text.contains("+changed"),
        "hunk line content comes from RevisionData: {text}"
    );

    let data = view.data().expect("detail is cached");
    for (file_index, file) in data.files.iter().enumerate() {
        assert!(
            tree.nodes
                .iter()
                .any(|node| node.kind == magit_lsp::tree::NodeKind::File
                    && node.path.as_deref() == Some(file.path.as_str())),
            "file node for {}",
            file.path
        );
        let file_id = format!("revision:file:{file_index}:{}", file.path);
        let file_node = tree
            .nodes
            .iter()
            .find(|node| node.id == file_id)
            .expect("file node id");
        assert_eq!(file_node.section.as_deref(), Some("revision"));
        let blank_id = format!("revision:blank:{}", file_index + 1);
        assert!(tree.line_nodes.iter().any(|line| line.node == blank_id));
        assert!(
            tree.line_nodes
                .iter()
                .any(|line| line.node == file_id && line.section.as_deref() == Some("revision")),
            "file line node id and section for {}",
            file.path
        );
        for hunk in &file.hunks {
            let hunk_id = format!("{file_id}/hunk:{}", hunk.id);
            let hunk_node = tree
                .nodes
                .iter()
                .find(|node| node.id == hunk_id)
                .expect("hunk node id");
            assert_eq!(hunk_node.section.as_deref(), Some("revision"));
            assert_eq!(hunk_node.hunk_id.as_deref(), Some(hunk.id.as_str()));
            assert_eq!(hunk_node.new_line, Some(hunk.new_start));
            assert!(
                hunk.lines
                    .iter()
                    .enumerate()
                    .all(|(offset, _)| tree.nodes.iter().any(|node| {
                        node.id == format!("{hunk_id}/line:{offset}")
                            && node.section.as_deref() == Some("revision")
                    })),
                "line node ids and sections for {}",
                file.path
            );
            assert!(
                tree.nodes
                    .iter()
                    .any(|node| node.kind == magit_lsp::tree::NodeKind::Hunk
                        && node.hunk_id.as_deref() == Some(hunk.id.as_str())),
                "hunk node for {}",
                file.path
            );
        }
    }

    // A fixed object ID always names the same commit: refreshing keeps the
    // cached revision instead of re-reading a change in the repository.
    fixture.git(&["commit", "--allow-empty", "-q", "-m", "later commit"]);
    view.on_refresh().unwrap();
    assert_eq!(
        view.data().map(|data| data.oid.as_str()),
        Some(tip.as_str())
    );
    assert_eq!(view.render(&ctx()).lines, tree.lines);

    // A different revision loads that revision's detail through the same cache.
    let mut earlier =
        RevisionView::new(GitRepo::open(fixture.path().to_path_buf()).unwrap(), &base).unwrap();
    let earlier_text = earlier.render(&ctx()).lines.join("\n");
    assert_eq!(earlier.oid(), base);
    assert!(earlier_text.contains("fixture base"), "{earlier_text}");
    assert!(
        !earlier_text.contains("revision body line"),
        "{earlier_text}"
    );
}

#[test]
fn an_unresolvable_oid_opens_a_readable_message_document() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();

    let opened = test.session_mut().open_with_args(
        "bad-revision",
        ViewKind::Other("revision".to_string()),
        Placement::Main,
        WIDE_VIEWPORT,
        Some(&json!({ "oid": "no-such-revision" })),
    );
    assert!(
        opened.is_ok(),
        "an unresolvable oid must open a message document, not a protocol error: {:?}",
        opened.err()
    );
    assert_eq!(
        test.session().views().get("bad-revision").unwrap().kind(),
        &ViewKind::Other("revision".to_string()),
        "the failed open still names the requested view kind"
    );
    let text = test.text_of("bad-revision").join("\n");
    assert!(
        text.contains("no-such-revision") && text.contains("failed"),
        "the readable Git failure is rendered in place: {text}"
    );
}

#[test]
fn a_revision_open_without_an_oid_is_still_rejected() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();

    let missing = test.session_mut().open_with_args(
        "missing-oid",
        ViewKind::Other("revision".to_string()),
        Placement::Main,
        WIDE_VIEWPORT,
        None,
    );
    assert!(
        missing.is_err(),
        "a missing `oid` argument is still refused"
    );
}

#[test]
fn quitting_the_revision_view_returns_focus_to_the_log() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .commit("tip subject\n\nbody", [("f.txt", "tip\n")])
        .build();
    let head = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();

    test.press("l");
    test.press("l");
    let log_id = test.view_id().to_string();
    test.ack();
    let line = test
        .tree_of(&log_id)
        .nodes
        .iter()
        .find(|node| node.commit.as_deref() == Some(&head))
        .unwrap()
        .start_line;
    test.set_cursor(Cursor { line, column: 0 });
    test.press("Enter");
    let revision_id = test.view_id().to_string();
    assert_ne!(revision_id, log_id);

    let result = test.press("q");
    assert!(
        result
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::PopView { view_id } if view_id == &revision_id)),
        "q pops the revision view: {:?}",
        result.effects
    );
    assert!(
        result
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::FocusView { view_id } if view_id == &log_id)),
        "focus returns to the originating log: {:?}",
        result.effects
    );
    assert_eq!(test.view_id(), log_id);
    assert!(test.session().views().get(&revision_id).is_none());
    assert!(test.session().views().get(&log_id).is_some());
}

/// Open the status log picker and return `(picker id, old commit line, new commit line)`.
fn open_picker_on_two_commits(
    test: &mut TestSession,
    old: &str,
    head: &str,
) -> (String, usize, usize) {
    test.invoke_args("log.select-and-copy", json!({ "multi": true }));
    let picker = test.view_id().to_string();
    test.ack();
    let tree = test.tree_of(&picker);
    let line_of = |oid: &str| {
        tree.nodes
            .iter()
            .find(|node| node.commit.as_deref() == Some(oid))
            .unwrap_or_else(|| panic!("the picker renders commit {oid}"))
            .start_line as usize
    };
    (picker, line_of(old), line_of(head))
}

#[test]
fn picker_inspect_opens_the_revision_above_the_picker_and_keeps_the_selection() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("old commit\n\nold body line", [("f.txt", "old\n")])
        .commit("new commit\n\nnew body line", [("g.txt", "new\n")])
        .build();
    let old = tmp.git(&["rev-parse", "HEAD~1"]).trim().to_string();
    let head = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();

    let (picker, old_line, head_line) = open_picker_on_two_commits(&mut test, &old, &head);
    let version = test.acked_version().expect("acknowledged picker");
    test.invoke_at_version(
        "select.toggle-mark",
        version,
        Some(Cursor {
            line: old_line,
            column: 0,
        }),
        None,
        None,
    );
    test.set_cursor(Cursor {
        line: head_line,
        column: 0,
    });
    let result = test.invoke_here("select.inspect");

    let revision_id = test.view_id().to_string();
    assert_ne!(
        revision_id, picker,
        "inspect opens the revision above the picker"
    );
    let view = test.session().views().get(&revision_id).unwrap();
    assert_eq!(view.kind(), &ViewKind::Other("revision".into()));
    assert_eq!(view.descriptor().scope.as_str(), "revision");
    let text = test.text_of(&revision_id).join("\n");
    assert!(
        text.contains("new body line"),
        "the cursor commit's message body: {text}"
    );
    assert!(
        text.contains("g.txt"),
        "the cursor commit's file list: {text}"
    );
    assert!(
        !text.contains("old body line"),
        "the inspected commit is the cursor commit, not the mark: {text}"
    );
    assert!(
        result
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::PushView { descriptor } if descriptor.kind == ViewKind::Other("revision".into()))),
        "inspect pushes a revision view: {:?}",
        result.effects
    );
    let picker_view = test
        .session()
        .views()
        .get(&picker)
        .expect("the picker stays open below the revision");
    assert_eq!(
        picker_view.selected_commits(None),
        vec![old.clone()],
        "inspect leaves the picker's marks untouched"
    );
}

#[test]
fn quitting_an_inspected_revision_returns_to_the_picker_and_still_selects() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("old commit", [("f.txt", "old\n")])
        .commit("new commit", [("g.txt", "new\n")])
        .build();
    let old = tmp.git(&["rev-parse", "HEAD~1"]).trim().to_string();
    let head = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();

    let (picker, old_line, head_line) = open_picker_on_two_commits(&mut test, &old, &head);
    let version = test.acked_version().expect("acknowledged picker");
    test.invoke_at_version(
        "select.toggle-mark",
        version,
        Some(Cursor {
            line: old_line,
            column: 0,
        }),
        None,
        None,
    );
    test.set_cursor(Cursor {
        line: head_line,
        column: 0,
    });
    test.invoke_here("select.inspect");
    let revision_id = test.view_id().to_string();
    assert_ne!(revision_id, picker);

    let result = test.press("q");
    assert!(
        result
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::PopView { view_id } if view_id == &revision_id)),
        "q pops the inspected revision: {:?}",
        result.effects
    );
    assert!(
        result
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::FocusView { view_id } if view_id == &picker)),
        "focus returns to the picker: {:?}",
        result.effects
    );
    assert_eq!(test.view_id(), picker);
    assert!(test.session().views().get(&revision_id).is_none());
    test.ack();

    let confirmed = test.press("Enter");
    assert!(
        confirmed
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::Clipboard { text } if text == &old)),
        "confirming after the round trip still returns the marked commit: {:?}",
        confirmed.effects
    );
}
