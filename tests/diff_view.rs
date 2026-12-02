//! The diff view opened for an explicit revision range.

use magit_lsp_test_support as common;

use common::*;
use magit_lsp::config::{Config, Profile};
use magit_lsp::diff_view::{DiffRange, DiffView};
use magit_lsp::git::GitRepo;
use magit_lsp::protocol::Effect;
use magit_lsp::tree::NodeKind;
use magit_lsp::view::{Placement, View, ViewKind};

fn ctx() -> magit_lsp::view::Ctx<'static> {
    magit_lsp::view::Ctx {
        viewport: Default::default(),
        pending: &[],
    }
}

fn repo(fixture: &RepoFixture) -> GitRepo {
    GitRepo::open(fixture.path().to_path_buf()).unwrap()
}

fn range(from: &str, to: &str, three_dot: bool) -> DiffRange {
    DiffRange {
        from: from.to_string(),
        to: to.to_string(),
        three_dot,
    }
}

#[test]
fn diff_view_renders_files_and_hunks_changed_in_the_range() {
    let (fixture, _repo) = RepoFixture::new()
        .commit("fixture base", [("base.txt", "base\n")])
        .commit(
            "range change",
            [("base.txt", "base\nchanged\n"), ("new file.txt", "new\n")],
        )
        .build();
    let tip = fixture.git(&["rev-parse", "HEAD"]).trim().to_string();
    let base = fixture.git(&["rev-parse", "HEAD^"]).trim().to_string();

    let mut view = DiffView::new(repo(&fixture), range(&base, &tip, false)).unwrap();
    let tree = view.render(&ctx());
    let text = tree.lines.join("\n");
    assert!(text.contains("Diff "), "{text}");
    assert!(
        text.contains("base.txt") && text.contains("new file.txt"),
        "file list comes from the parsed diff: {text}"
    );
    assert!(text.contains("@@ -1,1 +1,2 @@"), "hunk header: {text}");
    assert!(text.contains("+changed"), "hunk line content: {text}");

    let files = view.files();
    assert_eq!(files.len(), 2, "both changed files: {files:?}");
    for (file_index, file) in files.iter().enumerate() {
        assert!(
            tree.nodes.iter().any(|node| node.kind == NodeKind::File
                && node.path.as_deref() == Some(file.path.as_str())),
            "file node for {}",
            file.path
        );
        let file_id = format!("diff:file:{file_index}:{}", file.path);
        let file_node = tree
            .nodes
            .iter()
            .find(|node| node.id == file_id)
            .expect("file node id");
        assert_eq!(file_node.section.as_deref(), Some("diff"));
        assert_eq!(file_node.path.as_deref(), Some(file.path.as_str()));
        assert!(
            tree.line_nodes
                .iter()
                .any(|line| line.node == file_id && line.section.as_deref() == Some("diff")),
            "file line node id and section for {}",
            file.path
        );
        let blank_id = format!("diff:blank:{file_index}");
        assert!(tree.line_nodes.iter().any(|line| line.node == blank_id));
        assert!(
            tree.line_nodes
                .iter()
                .any(|line| line.kind == NodeKind::File
                    && line.path.as_deref() == Some(file.path.as_str())),
            "file line node for {}",
            file.path
        );
        for hunk in &file.hunks {
            let hunk_id = format!("{file_id}/hunk:{}", hunk.id);
            let hunk_node = tree
                .nodes
                .iter()
                .find(|node| node.id == hunk_id)
                .expect("hunk node id");
            assert_eq!(hunk_node.section.as_deref(), Some("diff"));
            assert_eq!(hunk_node.hunk_id.as_deref(), Some(hunk.id.as_str()));
            assert_eq!(hunk_node.new_line, Some(hunk.new_start));
            assert!(
                hunk.lines
                    .iter()
                    .enumerate()
                    .all(|(offset, _)| tree.nodes.iter().any(|node| {
                        node.id == format!("{hunk_id}/line:{offset}")
                            && node.section.as_deref() == Some("diff")
                    })),
                "line node ids and sections for {}",
                file.path
            );
            assert!(
                tree.nodes.iter().any(|node| node.kind == NodeKind::Hunk
                    && node.path.as_deref() == Some(file.path.as_str())
                    && node.hunk_id.as_deref() == Some(hunk.id.as_str())),
                "hunk node for {}",
                file.path
            );
            assert!(
                tree.line_nodes
                    .iter()
                    .any(|line| line.kind == NodeKind::Hunk
                        && line.path.as_deref() == Some(file.path.as_str())
                        && line.hunk_id.as_deref() == Some(hunk.id.as_str())),
                "hunk line node for {}",
                file.path
            );
        }
    }
    assert!(
        tree.line_nodes
            .iter()
            .any(|line| line.kind == NodeKind::Line
                && line.path.is_some()
                && line.hunk_id.is_some()),
        "line nodes carry the file path and hunk identity"
    );
}

#[test]
fn diff_view_honours_the_operator_and_empty_ranges() {
    let (fixture, _repo) = RepoFixture::new()
        .commit("base", [("base.txt", "base\n")])
        .commit("main tip", [("main.txt", "main\n")])
        .build();
    let base = fixture.git(&["rev-parse", "HEAD^"]).trim().to_string();

    // Diverge: `side` adds a file off `base`, so two-dot and three-dot differ.
    fixture.git(&["checkout", "-q", "-b", "side", "main~1"]);
    write(&fixture.path().join("side.txt"), "side\n");
    fixture.git(&["add", "side.txt"]);
    fixture.git(&["commit", "-q", "-m", "side change"]);
    let side = fixture.git(&["rev-parse", "HEAD"]).trim().to_string();
    fixture.git(&["checkout", "-q", "main"]);
    let main = fixture.git(&["rev-parse", "main"]).trim().to_string();

    let mut empty = DiffView::new(repo(&fixture), range(&base, &base, false)).unwrap();
    assert!(empty.files().is_empty(), "an empty range has no files");
    let empty_tree = empty.render(&ctx());
    assert!(
        !empty_tree
            .nodes
            .iter()
            .any(|node| matches!(node.kind, NodeKind::File | NodeKind::Hunk)),
        "an empty range renders no file or hunk sections"
    );
    assert!(!empty_tree.lines.join("\n").contains("@@"));

    let two_dot = DiffView::new(repo(&fixture), range(&side, &main, false)).unwrap();
    let three_dot = DiffView::new(repo(&fixture), range(&side, &main, true)).unwrap();
    let mut two_paths: Vec<&str> = two_dot
        .files()
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    let mut three_paths: Vec<&str> = three_dot
        .files()
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    two_paths.sort_unstable();
    three_paths.sort_unstable();
    assert_eq!(
        two_paths,
        vec!["main.txt", "side.txt"],
        "two-dot compares the endpoint trees"
    );
    assert_eq!(
        three_paths,
        vec!["main.txt"],
        "three-dot compares the merge base with the right endpoint"
    );
}

#[test]
fn an_unresolvable_endpoint_opens_a_readable_message_document() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();

    let opened = test.session_mut().open_with_args(
        "bad-diff",
        ViewKind::Other("diff".to_string()),
        Placement::Main,
        WIDE_VIEWPORT,
        Some(&serde_json::json!({ "from": "no-such-from", "to": "HEAD" })),
    );
    assert!(
        opened.is_ok(),
        "an unresolvable endpoint must open a message document, not a protocol error: {:?}",
        opened.err()
    );
    assert_eq!(
        test.session().views().get("bad-diff").unwrap().kind(),
        &ViewKind::Other("diff".to_string()),
        "the failed open still names the requested view kind"
    );
    let text = test.text_of("bad-diff").join("\n");
    assert!(
        text.contains("no-such-from") && text.contains("failed"),
        "the readable Git failure is rendered in place: {text}"
    );
}

#[test]
fn a_diff_open_without_endpoints_is_still_rejected() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();

    for (id, args) in [
        ("missing-from", serde_json::json!({ "to": "HEAD" })),
        ("missing-to", serde_json::json!({ "from": "HEAD" })),
    ] {
        let missing = test.session_mut().open_with_args(
            id,
            ViewKind::Other("diff".to_string()),
            Placement::Main,
            WIDE_VIEWPORT,
            Some(&args),
        );
        assert!(
            missing.is_err(),
            "{id}: a missing diff endpoint is still refused"
        );
    }
}

#[test]
fn quitting_the_diff_view_returns_focus_to_the_log() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .commit("tip", [("f.txt", "tip\n")])
        .build();
    let head = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();
    let parent = tmp.git(&["rev-parse", "HEAD^"]).trim().to_string();
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();

    test.press("l");
    test.press("l");
    let log_id = test.view_id().to_string();
    test.ack();

    let args = serde_json::json!({ "from": parent, "to": head, "operator": ".." });
    test.open_view_with_args(
        "diff-1",
        ViewKind::Other("diff".to_string()),
        Placement::Main,
        WIDE_VIEWPORT,
        &args,
    );
    let diff_id = test.view_id().to_string();
    assert_ne!(diff_id, log_id, "the diff view opens above the log");
    assert_eq!(
        test.session().views().get(&diff_id).unwrap().kind(),
        &ViewKind::Other("diff".to_string())
    );

    let result = test.press("q");
    assert!(
        result
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::PopView { view_id } if view_id == &diff_id)),
        "q pops the diff view: {:?}",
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
    assert!(test.session().views().get(&diff_id).is_none());
    assert!(test.session().views().get(&log_id).is_some());
}

fn config_with_context(context: u32) -> Config {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("config.toml");
    std::fs::write(&path, format!("[diff]\ncontext = {context}\n")).unwrap();
    magit_lsp::config::load_config(&magit_lsp::config::LoadOptions {
        config_path: Some(path),
        ..Default::default()
    })
    .unwrap()
}

/// Context (`' '`) lines under `section` for `path` in the focused tree.
fn context_lines(test: &TestSession, section: &str, path: &str) -> usize {
    test.tree()
        .line_nodes
        .iter()
        .filter(|node| {
            node.section.as_deref() == Some(section)
                && node.path.as_deref() == Some(path)
                && node.marker == Some(' ')
        })
        .count()
}

#[test]
fn configured_diff_context_reaches_staged_and_unstaged_per_file_diffs() {
    let (fixture, _repo) = RepoFixture::new()
        .commit(
            "base",
            [
                ("staged.txt", lines(10).to_string()),
                ("unstaged.txt", lines(10).to_string()),
            ],
        )
        .staged_file("staged.txt", lines(10).with(5, "staged change").to_string())
        .modify(
            "unstaged.txt",
            lines(10).with(5, "unstaged change").to_string(),
        )
        .build();
    let config = config_with_context(1);
    assert_eq!(config.diff.context, 1, "layered config sets the context");
    let mut test = TestSession::with_config(fixture.path().to_string_lossy(), config);
    test.open_status_view(STATUS_VIEWPORT);
    test.ack();

    // One line of context on each side of the single changed line.
    assert_eq!(context_lines(&test, "staged", "staged.txt"), 2);
    assert_eq!(context_lines(&test, "unstaged", "unstaged.txt"), 2);
    let text = test.text().join("\n");
    assert!(text.contains("@@ -4,3 +4,3 @@"), "{text}");

    // The patch-building diff re-read for staging uses the same context, so
    // the displayed hunk identity resolves and the change is staged.
    let line = test.goto_marker("unstaged.txt", '+');
    assert!(line > 0);
    let result = test.invoke_here("status.stage");
    assert!(
        message_texts(&result.effects).is_empty(),
        "{:?}",
        result.effects
    );
    assert!(
        !fixture
            .git(&["diff", "--cached", "--", "unstaged.txt"])
            .is_empty(),
        "the displayed hunk stages under the configured context"
    );
}

#[test]
fn configured_diff_context_reaches_the_range_diff_view() {
    let (fixture, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", lines(10).to_string())])
        .commit(
            "change",
            [("f.txt", lines(10).with(5, "changed").to_string())],
        )
        .build();
    let tip = fixture.git(&["rev-parse", "HEAD"]).trim().to_string();
    let base = fixture.git(&["rev-parse", "HEAD^"]).trim().to_string();
    let mut test =
        TestSession::with_config(fixture.path().to_string_lossy(), config_with_context(1));
    test.open_view_with_args(
        "diff-1",
        ViewKind::Other("diff".to_string()),
        Placement::Main,
        WIDE_VIEWPORT,
        &serde_json::json!({ "from": base, "to": tip, "operator": ".." }),
    );
    test.ack();

    assert_eq!(context_lines(&test, "diff", "f.txt"), 2);
}

#[test]
fn configured_diff_context_reaches_revision_detail() {
    let (fixture, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", lines(10).to_string())])
        .commit(
            "change",
            [("f.txt", lines(10).with(5, "changed").to_string())],
        )
        .build();
    let tip = fixture.git(&["rev-parse", "HEAD"]).trim().to_string();
    let mut test =
        TestSession::with_config(fixture.path().to_string_lossy(), config_with_context(1));
    test.open_view_with_args(
        "revision-1",
        ViewKind::Other("revision".to_string()),
        Placement::Main,
        WIDE_VIEWPORT,
        &serde_json::json!({ "oid": tip }),
    );
    test.ack();

    assert_eq!(context_lines(&test, "revision", "f.txt"), 2);
}

#[test]
fn default_diff_context_is_three_and_actions_share_it() {
    let config = Config::default();
    assert_eq!(config.diff.context, 3, "the unset default is three");
    let (fixture, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", lines(10).to_string())])
        .modify("f.txt", lines(10).with(5, "changed").to_string())
        .build();
    let mut test = TestSession::with_config(fixture.path().to_string_lossy(), config);
    test.open_status_view(STATUS_VIEWPORT);
    test.ack();

    // Three context lines on each side of the single changed line.
    assert_eq!(context_lines(&test, "unstaged", "f.txt"), 6);

    // The display diff and the patch-building diff both request `-U3`.
    let line = test.goto_marker("f.txt", '+');
    assert!(line > 0);
    let result = test.invoke_here("status.stage");
    assert!(
        message_texts(&result.effects).is_empty(),
        "{:?}",
        result.effects
    );
    assert!(!fixture.git(&["diff", "--cached", "--", "f.txt"]).is_empty());
}
