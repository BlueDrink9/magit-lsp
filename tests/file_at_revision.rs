//! The read-only file-at-revision view opened through `view/open`.

use magit_lsp_test_support as common;

use common::*;
use magit_lsp::config::Profile;
use magit_lsp::view::{Placement, ViewKind, ViewMode};
use serde_json::json;

fn file_kind() -> ViewKind {
    ViewKind::Other("file-at-revision".to_string())
}

fn open_file_at(test: &mut TestSession, id: &str, revision: &str, path: &str) {
    test.open_view_with_args(
        id,
        file_kind(),
        Placement::Main,
        WIDE_VIEWPORT,
        &json!({ "revision": revision, "path": path }),
    );
}

#[test]
fn opening_a_file_at_a_revision_renders_the_committed_blob_not_the_worktree() {
    let (tmp, _repo) = RepoFixture::new()
        .commit(
            "base",
            [("file.txt", "committed line one\ncommitted line two\n")],
        )
        .build();
    let revision = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();

    open_file_at(&mut test, "file-1", &revision, "file.txt");
    let committed = test.text_of("file-1").join("\n");
    assert!(committed.contains("committed line one"), "{committed}");
    assert!(committed.contains("committed line two"), "{committed}");

    // A modified worktree file does not change the committed content.
    write(&tmp.path().join("file.txt"), "worktree change\n");
    test.refresh();
    let after_edit = test.text_of("file-1").join("\n");
    assert!(after_edit.contains("committed line one"), "{after_edit}");
    assert!(
        !after_edit.contains("worktree change"),
        "the worktree must not back the document: {after_edit}"
    );

    // Nor does deleting the worktree file.
    std::fs::remove_file(tmp.path().join("file.txt")).unwrap();
    test.refresh();
    let after_delete = test.text_of("file-1").join("\n");
    assert!(
        after_delete.contains("committed line two"),
        "{after_delete}"
    );
    assert!(
        !after_delete.contains("worktree change"),
        "a deleted worktree file leaves the committed content: {after_delete}"
    );
}

#[test]
fn a_missing_path_or_revision_shows_a_readable_message_without_a_protocol_error() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("file.txt", "content\n")])
        .build();
    let revision = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();

    let missing_path = test.session_mut().open_with_args(
        "missing-path",
        file_kind(),
        Placement::Main,
        WIDE_VIEWPORT,
        Some(&json!({ "revision": revision, "path": "no-such-file.txt" })),
    );
    assert!(
        missing_path.is_ok(),
        "a missing path must open a message document, not a protocol error: {:?}",
        missing_path.err()
    );
    let message = test.text_of("missing-path").join("\n");
    assert!(
        message.contains("no-such-file.txt"),
        "readable message: {message}"
    );
    assert!(
        message.contains("does not exist"),
        "readable message: {message}"
    );

    let missing_revision = test.session_mut().open_with_args(
        "missing-revision",
        file_kind(),
        Placement::Main,
        WIDE_VIEWPORT,
        Some(&json!({ "revision": "no-such-revision", "path": "file.txt" })),
    );
    assert!(
        missing_revision.is_ok(),
        "an unresolvable revision must open a message document, not a protocol error: {:?}",
        missing_revision.err()
    );
    let message = test.text_of("missing-revision").join("\n");
    assert!(
        message.contains("cannot be resolved"),
        "readable message: {message}"
    );
}

#[test]
fn the_opened_file_at_revision_document_is_not_editable() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("file.txt", "content\n")])
        .build();
    let revision = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();

    open_file_at(&mut test, "file-1", &revision, "file.txt");
    let view = test.session().views().get("file-1").unwrap();

    assert_eq!(view.kind(), &file_kind());
    assert_eq!(
        view.view().mode(),
        ViewMode::Interactive,
        "the document is read-only navigation, not an editable text buffer"
    );
    assert_eq!(view.descriptor().mode, ViewMode::Interactive);
    assert!(
        !test.session().is_text_uri(view.descriptor().uri.as_str()),
        "the server never treats the document as an editable draft"
    );
}
