//! `definition` and `documentLink` navigation from the tree (R-1.4).

use magit_lsp_test_support as common;

use common::stdio::TestServer;
use common::*;
use lsp_types::Position;
use magit_lsp::file_uri::uri_from_path;
use magit_lsp::status_view::{self, StatusView};
use magit_lsp::tree::{NodeKind, Tree};
use magit_lsp::view::{Ctx, View, Viewport};
use serde_json::{json, Value};
use std::path::Path;

fn line_of(
    tree: &Tree,
    path: &str,
    kind: NodeKind,
    marker: Option<char>,
    text: Option<&str>,
) -> usize {
    tree.lines
        .iter()
        .enumerate()
        .find(|(index, _)| {
            let line = &tree.line_nodes[*index];
            let node = tree.node(&line.node).expect("line node");
            line.path.as_deref() == Some(path)
                && line.kind == kind
                && marker.is_none_or(|marker| line.marker == Some(marker))
                && text.is_none_or(|text| line.text.as_deref() == Some(text))
                && (kind != NodeKind::File || node.path.as_deref() == Some(path))
        })
        .map(|(index, _)| index)
        .unwrap_or_else(|| panic!("missing {kind:?} line for {path:?}"))
}

fn file_uri(root: &str, path: &str) -> String {
    uri_from_path(&Path::new(root).join(path))
        .expect("native path has a file URI")
        .as_str()
        .to_owned()
}

#[test]
fn staging_headers_and_bodies_uses_source_siblings_and_final_section_fallback() {
    use magit_lsp::config::Profile;
    for body in [false, true] {
        let (tmp, _) = RepoFixture::new()
            .commit("init", [("f.txt", lines(40).to_string())])
            .modify("f.txt", two_hunk_changes())
            .build();
        let (mut test, _) = TestSession::open_status(&tmp, Profile::Vim);
        test.ack();
        let first = test
            .tree()
            .nodes
            .iter()
            .find(|node| node.kind == NodeKind::Hunk && node.section.as_deref() == Some("unstaged"))
            .unwrap()
            .clone();
        let next = test.tree().sibling(&first.id, true).unwrap().id.clone();
        if body {
            test.goto_marker("f.txt", '+');
        } else {
            test.goto(first.start_line);
        }
        let result = test.invoke_here("status.stage");
        assert!(result.effects.is_empty());
        test.set_cursor(result.render.unwrap().cursor.unwrap());
        assert_eq!(test.focused_node().id, next, "body={body}");
        test.ack();
        let result = test.invoke_here("status.stage");
        assert!(result.effects.is_empty());
        test.set_cursor(result.render.unwrap().cursor.unwrap());
        assert_eq!(
            test.focused_node().id,
            "section:unstaged",
            "must not follow staged relocation"
        );
        assert!(tmp.git(&["diff"]).is_empty());
    }
}

#[test]
fn staging_final_sibling_falls_back_to_surviving_source_file() {
    use magit_lsp::config::Profile;
    let (tmp, _) = RepoFixture::new()
        .commit("init", [("f.txt", lines(40).to_string())])
        .modify("f.txt", two_hunk_changes())
        .build();
    let (mut test, _) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    let last = test
        .tree()
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Hunk && node.section.as_deref() == Some("unstaged"))
        .last()
        .unwrap()
        .start_line;
    test.goto(last);
    let result = test.invoke_here("status.stage");
    assert!(result.effects.is_empty());
    test.set_cursor(result.render.unwrap().cursor.unwrap());
    assert_eq!(test.focused_node().id, "unstaged/f.txt");
}

#[test]
fn common_hierarchy_navigation_uses_headers_bodies_and_folded_nodes() {
    use magit_lsp::config::Profile;
    let (tmp, _repo) = RepoFixture::new()
        .commit(
            "init",
            [
                ("f.txt", lines(40).to_string()),
                ("g.txt", lines(40).to_string()),
            ],
        )
        .modify("f.txt", two_hunk_changes())
        .modify("g.txt", two_hunk_changes())
        .build();
    let (mut test, _) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    let body = test.goto_marker("f.txt", '+');
    let hunk = test.tree().navigation_node(body).unwrap().id.clone();
    assert_eq!(test.tree().node(&hunk).unwrap().kind, NodeKind::Hunk);
    let result = test.invoke_here("common.parent-section");
    test.set_cursor(result.render.unwrap().cursor.unwrap());
    assert_eq!(test.focused_node().id, "unstaged/f.txt");
    test.ack();
    let result = test.press("g j");
    test.set_cursor(result.render.unwrap().cursor.unwrap());
    assert_eq!(test.focused_node().id, "unstaged/g.txt");
    test.ack();
    let result = test.invoke_here("common.next-sibling");
    test.set_cursor(result.render.unwrap().cursor.unwrap());
    assert_eq!(test.focused_node().id, "unstaged/g.txt", "no wrapping");
    test.ack();
    test.invoke_here("common.hide-section");
    test.ack();
    let result = test.press("g k");
    test.set_cursor(result.render.unwrap().cursor.unwrap());
    assert_eq!(test.focused_node().id, "unstaged/f.txt");
    test.ack();
    let result = test.invoke_here("common.prev-sibling");
    test.set_cursor(result.render.unwrap().cursor.unwrap());
    assert_eq!(test.focused_node().id, "unstaged/f.txt");
    test.ack();
    let result = test.press("g u");
    test.set_cursor(result.render.unwrap().cursor.unwrap());
    assert_eq!(test.focused_node().id, "section:unstaged");
    test.ack();
    let result = test.invoke_here("common.parent-section");
    test.set_cursor(result.render.unwrap().cursor.unwrap());
    assert_eq!(
        test.focused_node().id,
        "section:unstaged",
        "root has no parent"
    );
    test.ack();
    let result = test.invoke_here("common.next-sibling");
    test.set_cursor(result.render.unwrap().cursor.unwrap());
    assert_eq!(test.focused_node().id, "section:untracked");

    // Hunk siblings are scoped to the containing file, including from bodies.
    test.invoke("common.show-all");
    test.ack();
    let hunks: Vec<_> = test
        .tree()
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Hunk && node.path.as_deref() == Some("f.txt"))
        .cloned()
        .collect();
    assert!(hunks.len() >= 2);
    test.goto_marker("f.txt", '+');
    let result = test.invoke_here("common.next-sibling");
    test.set_cursor(result.render.unwrap().cursor.unwrap());
    assert_eq!(test.focused_node().id, hunks[1].id);
    test.ack();
    let result = test.invoke_here("common.prev-sibling");
    test.set_cursor(result.render.unwrap().cursor.unwrap());
    assert_eq!(test.focused_node().id, hunks[0].id);
    test.ack();
    test.goto(0);
    let result = test.invoke_here("common.next-sibling");
    assert_eq!(
        result.render.unwrap().cursor.unwrap().line,
        0,
        "nonstructural header is inert"
    );
}

#[test]
fn hierarchy_targets_use_retained_ids_after_refresh_and_reject_stale_coordinates() {
    use magit_lsp::config::Profile;
    use magit_lsp::protocol::Cursor;
    for (command, origin, target) in [
        ("common.next-sibling", "b.txt", "untracked/c.txt"),
        ("common.next-sibling", "c.txt", "untracked/c.txt"),
        ("common.prev-sibling", "c.txt", "untracked/b.txt"),
        ("common.prev-sibling", "b.txt", "untracked/b.txt"),
        ("common.parent-section", "b.txt", "section:untracked"),
    ] {
        let (tmp, _repo) = RepoFixture::new()
            .commit("init", [("base.txt", "base\n")])
            .build();
        write(&tmp.path().join("b.txt"), "b\n");
        write(&tmp.path().join("c.txt"), "c\n");
        let (mut test, initial) = TestSession::open_status(&tmp, Profile::Vim);
        test.ack();
        let cursor = Cursor {
            line: test.goto_file("untracked", origin),
            column: 0,
        };
        write(&tmp.path().join("a.txt"), "inserted\n");
        test.refresh().unwrap();
        let result = test.invoke_at_version(command, initial.version, Some(cursor), None, None);
        test.set_cursor(result.render.unwrap().cursor.unwrap());
        assert_eq!(test.focused_node().id, target, "{command}");
        test.ack();
        let status_before_stale = tmp.git(&["status", "--porcelain"]);
        let result = test.invoke_at_version(command, initial.version, Some(cursor), None, None);
        let recovery = result
            .render
            .expect("stale positional request refreshes the view");
        assert_eq!(recovery.version, test.version());
        assert_eq!(
            message_texts(&result.effects),
            vec![magit_lsp::errors::STALE_VIEW]
        );
        assert_eq!(tmp.git(&["status", "--porcelain"]), status_before_stale);
    }
}

#[test]
fn visit_uses_the_requested_render_and_refuses_a_discarded_version() {
    use magit_lsp::config::Profile;
    use magit_lsp::protocol::{Cursor, Effect};
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("base.txt", "base\n")])
        .build();
    write(&tmp.path().join("b.txt"), "original\n");
    let (mut test, initial) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    let line = test.goto_file("untracked", "b.txt");
    write(&tmp.path().join("a.txt"), "inserted\n");
    test.refresh().expect("unacked render");
    assert_eq!(test.tree().line_nodes[line].path.as_deref(), Some("a.txt"));
    let cursor = Cursor { line, column: 0 };
    let root = tmp.path().to_string_lossy();
    for (version, path) in [(test.version(), "a.txt"), (initial.version, "b.txt")] {
        let result = test.invoke_at_version("common.visit", version, Some(cursor), None, None);
        assert_eq!(
            result.effects,
            vec![Effect::VisitFile {
                uri: file_uri(&root, path),
                line: 0,
                column: 0,
            }]
        );
    }
    test.ack();
    let refused = test.invoke_at_version("common.visit", initial.version, Some(cursor), None, None);
    assert_eq!(
        message_texts(&refused.effects),
        vec![magit_lsp::errors::STALE_VIEW]
    );
    assert_eq!(tmp.git(&["diff", "--cached"]), "");
}

#[test]
fn jump_uses_structured_headers_and_exact_render_version() {
    use magit_lsp::config::Profile;
    use magit_lsp::protocol::Cursor;
    let (tmp, _) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES), ("g.txt", TEN_LINES)])
        .modify_standard()
        .modify("g.txt", standard_changes())
        .build();
    for profile in [Profile::Standard, Profile::Vim] {
        let (mut test, _) = TestSession::open_status(&tmp, profile);
        let tree = test.tree().clone();
        for (kind, node_kind) in [
            ("section", NodeKind::Section),
            ("file", NodeKind::File),
            ("hunk", NodeKind::Hunk),
        ] {
            let headers: Vec<_> = tree
                .line_nodes
                .iter()
                .enumerate()
                .filter(|(line, owner)| {
                    owner.kind == node_kind
                        && tree.node(&owner.node).expect("node").start_line == *line
                })
                .map(|(line, _)| line)
                .collect();
            assert!(headers.len() >= 2, "fixture needs multiple {kind} targets");
            for from in [0, tree.lines.len() - 1]
                .into_iter()
                .chain(headers.iter().copied())
            {
                for dir in [1, -1] {
                    let expected = if dir == 1 {
                        headers.iter().copied().find(|line| *line > from)
                    } else {
                        headers.iter().rev().copied().find(|line| *line < from)
                    }
                    .unwrap_or(from);
                    // Each invoke renders a new version; send the version actually displayed.
                    test.ack();
                    let result = test.invoke_at_version(
                        "common.jump",
                        test.version(),
                        Some(Cursor {
                            line: from,
                            column: 0,
                        }),
                        None,
                        Some(json!({"kind": kind, "dir": dir})),
                    );
                    assert!(message_texts(&result.effects).is_empty(), "{kind} {dir}");
                    assert_eq!(
                        result
                            .render
                            .expect("jump render")
                            .cursor
                            .expect("cursor")
                            .line,
                        expected,
                        "{kind} {dir} from {from}"
                    );
                }
            }
        }
        for (args, message) in [
            (
                json!({"kind":"bogus","dir":1}),
                "Jump kind must be section, file or hunk",
            ),
            (
                json!({"kind":"hunk","dir":0}),
                "Jump direction must be 1 or -1",
            ),
            (
                json!({"kind":"file","dir":2}),
                "Jump direction must be 1 or -1",
            ),
            (
                json!({"kind":"section","dir":"-1"}),
                "Jump direction must be 1 or -1",
            ),
            (json!({}), "Jump kind must be section, file or hunk"),
        ] {
            test.ack();
            let result = test.invoke_at_version(
                "common.jump",
                test.version(),
                Some(Cursor { line: 0, column: 0 }),
                None,
                Some(args),
            );
            assert_eq!(message_texts(&result.effects), vec![message]);
        }
    }
}

#[test]
fn jump_uses_retained_render_until_ack_then_refuses_it() {
    use magit_lsp::config::Profile;
    use magit_lsp::protocol::Cursor;
    let (tmp, _) = RepoFixture::new()
        .commit("init", [("base.txt", "base\n")])
        .build();
    write(&tmp.path().join("b.txt"), "original\n");
    let (mut test, initial) = TestSession::open_status(&tmp, Profile::Standard);
    test.ack();
    let old_file = test.goto_file("untracked", "b.txt");
    let old_tree = test.tree().clone();
    write(&tmp.path().join("a.txt"), "new\n");
    test.refresh().expect("unacked render");
    let new_tree = test.tree().clone();
    let new_file = line_of(&new_tree, "b.txt", NodeKind::File, None, None);
    assert_ne!(old_file, new_file);
    let args = Some(json!({"kind":"file","dir":1}));
    let old_cursor = line_of(&old_tree, "b.txt", NodeKind::File, None, None).saturating_sub(1);
    let new_cursor = line_of(&new_tree, "a.txt", NodeKind::File, None, None);
    let new_target = test.invoke_at_version(
        "common.jump",
        test.version(),
        Some(Cursor {
            line: new_cursor,
            column: 0,
        }),
        None,
        args.clone(),
    );
    let old_target = test.invoke_at_version(
        "common.jump",
        initial.version,
        Some(Cursor {
            line: old_cursor,
            column: 0,
        }),
        None,
        args.clone(),
    );
    let old_target = old_target
        .render
        .expect("old render")
        .cursor
        .expect("old cursor")
        .line;
    let new_target = new_target
        .render
        .expect("new render")
        .cursor
        .expect("new cursor")
        .line;
    assert_eq!(
        old_target, old_file,
        "retained old tree strictly advances to its file"
    );
    assert_eq!(
        new_target, new_file,
        "strict next from the shifted a file targets b"
    );
    assert_ne!(old_target, new_target);
    test.ack();
    let stale = test.invoke_at_version(
        "common.jump",
        initial.version,
        Some(Cursor {
            line: old_file,
            column: 0,
        }),
        None,
        args,
    );
    assert_eq!(
        message_texts(&stale.effects),
        vec![magit_lsp::errors::STALE_VIEW]
    );
}

#[test]
fn definition_targets_the_new_side_of_the_worktree_file() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    let tree = status_view::build(&repo.status().expect("status"));
    let root = tmp.path().to_string_lossy().to_string();

    let file_line = line_of(&tree, "f.txt", NodeKind::File, None, None);
    let location = tree
        .definition(&root, Position::new(file_line as u32, 0))
        .expect("file line visits the file");
    assert_eq!(location.uri.as_str(), file_uri(&root, "f.txt"));
    assert_eq!(location.range.start.line, 0);

    let hunk_line = line_of(&tree, "f.txt", NodeKind::Hunk, None, None);
    let hunk = tree
        .definition(&root, Position::new(hunk_line as u32, 0))
        .expect("hunk header visits the hunk start");
    assert_eq!(hunk.range.start.line, 0, "hunk new_start is line 1");

    let added = tree
        .definition(
            &root,
            Position::new(
                line_of(
                    &tree,
                    "f.txt",
                    NodeKind::Line,
                    Some('+'),
                    Some("line3 CHANGED"),
                ) as u32,
                0,
            ),
        )
        .expect("added line");
    assert_eq!(added.range.start.line, 2);

    let added_second = tree
        .definition(
            &root,
            Position::new(
                line_of(&tree, "f.txt", NodeKind::Line, Some('+'), Some("NEW line")) as u32,
                0,
            ),
        )
        .expect("added line");
    assert_eq!(added_second.range.start.line, 5);

    let removed = tree
        .definition(
            &root,
            Position::new(
                line_of(&tree, "f.txt", NodeKind::Line, Some('-'), Some("line3")) as u32,
                0,
            ),
        )
        .expect("removed line");
    assert_eq!(removed.range.start.line, 1, "nearest preceding new line");

    let removed_late = tree
        .definition(
            &root,
            Position::new(
                line_of(&tree, "f.txt", NodeKind::Line, Some('-'), Some("line8")) as u32,
                0,
            ),
        )
        .expect("removed line");
    assert_eq!(removed_late.range.start.line, 7);
}

#[test]
fn definition_visits_untracked_files_and_skips_deleted_ones() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("gone.txt", "a\n"), ("f.txt", TEN_LINES)])
        .build();
    std::fs::remove_file(tmp.path().join("gone.txt")).expect("delete gone.txt");
    write(&tmp.path().join("new.txt"), "new\n");

    let tree = status_view::build(&repo.status().expect("status"));
    let root = tmp.path().to_string_lossy().to_string();

    let deleted = line_of(&tree, "gone.txt", NodeKind::File, None, None);
    assert!(
        tree.definition(&root, Position::new(deleted as u32, 0))
            .is_none(),
        "a deleted file has no worktree file to visit"
    );

    let untracked = line_of(&tree, "new.txt", NodeKind::File, None, None);
    let location = tree
        .definition(&root, Position::new(untracked as u32, 0))
        .expect("untracked file is visited");
    assert_eq!(location.uri.as_str(), file_uri(&root, "new.txt"));
    assert_eq!(location.range.start.line, 0);
}

#[test]
fn document_links_point_paths_at_worktree_files() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .rename("f.txt", "renamed file.txt")
        .modify("renamed file.txt", standard_changes())
        .build();
    write(&tmp.path().join("new.txt"), "new\n");

    let tree = status_view::build(&repo.status().expect("status"));
    let root = tmp.path().to_string_lossy().to_string();
    let links = tree.document_links(&root);
    assert_eq!(links.len(), tree.links.len());

    let renamed_line = line_of(&tree, "renamed file.txt", NodeKind::File, None, None);
    let link = links
        .iter()
        .find(|link| link.range.start.line == renamed_line as u32)
        .expect("a link on the renamed file line");
    assert_eq!(
        link.target.as_ref().expect("file target").as_str(),
        file_uri(&root, "renamed file.txt")
    );
    assert_eq!(link.range.start.character, 4);
    assert_eq!(
        link.range.end.character,
        4 + "renamed file.txt".len() as u32
    );
}

#[test]
fn positional_lsp_requests_use_only_the_acknowledged_render() {
    magit_lsp_test_support::cargo_server_binary!();
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let mut server = TestServer::spawn(&[]);
    server.auto_respond_to_progress_create();
    let initialized = server.initialize_rich(json!({}));
    assert!(initialized["error"].is_null(), "{initialized}");
    server.send(json!({
        "jsonrpc": "2.0", "id": 2, "method": "view/open",
        "params": {"kind": "status", "args": {"repo_path": tmp.path().to_string_lossy()},
            "viewport": {"cols": 80, "rows": 24}},
    }));
    let opened = server.response_with_id(2);
    let view_id = opened["result"]["id"]
        .as_str()
        .expect("view id")
        .to_string();
    let uri = opened["result"]["uri"]
        .as_str()
        .expect("view URI")
        .to_string();
    // Opening is asynchronous: the first render is a loading placeholder with
    // no structure, and the acquired status arrives as a later render. Take
    // that ready render as the acknowledged baseline so the expected symbols
    // match the structure the server actually published.
    let loading_render = server
        .notifications
        .iter()
        .find(|message| message["method"] == json!("view/render"))
        .cloned()
        .unwrap_or_else(|| loop {
            let message = server.recv();
            if message["method"] == json!("view/render") {
                break message;
            }
        });
    let loading_version = loading_render["params"]["version"]
        .as_u64()
        .expect("loading version");
    let initial_render = server.wait_for_view_render_after(&view_id, loading_version);
    assert!(
        initial_render["params"]["text"]
            .to_string()
            .contains("Head:"),
        "status completion was not published: {initial_render}"
    );
    let ready = initial_render["params"]["version"]
        .as_u64()
        .expect("ready version");
    assert!(
        loading_version < ready,
        "loading render must precede status"
    );
    server.send(json!({"jsonrpc":"2.0", "method":"view/rendered", "params":{"viewId":view_id,"version":ready}}));
    // The fresh rich render starts with its sections closed. Open them so the
    // acknowledged baseline has the full structure the symbols below describe.
    server.send(json!({"jsonrpc":"2.0", "id":3, "method":"view/invoke",
        "params":{"viewId":view_id,"command":"common.show-all"}}));
    let opened = server.response_with_id(3);
    assert_eq!(opened["result"]["effects"], json!([]), "{opened}");
    let expanded = server.wait_for_view_render_after(&view_id, ready);
    let v1 = expanded["params"]["version"].as_u64().expect("v1 version");
    // The oracle renders through a real status view so its lines carry the
    // same key-hint offset the server publishes; the tree-only builder has
    // no hint line and would pin every symbol one line too early.
    let oracle_ctx = Ctx {
        viewport: Viewport::default(),
        pending: &[],
    };
    let mut v1_view = StatusView::open(&tmp.path().to_string_lossy()).expect("oracle status view");
    let v1_tree = v1_view.render(&oracle_ctx);
    let v1_symbols = v1_tree.document_symbols();
    server.send(json!({"jsonrpc":"2.0", "method":"view/rendered", "params":{"viewId":view_id,"version":v1}}));

    write(&tmp.path().join("new.txt"), "new file\n");
    server.send(json!({"jsonrpc":"2.0", "id":4, "method":"view/invoke",
        "params":{"viewId":view_id,"command":"common.refresh"}}));
    let refreshed = server.response_with_id(4);
    assert_eq!(refreshed["result"]["effects"], json!([]), "{refreshed}");
    let v2_render = server.wait_for_view_render_after(&view_id, v1);
    let v2 = v2_render["params"]["version"].as_u64().expect("v2 version");
    assert!(
        v1 < v2,
        "refresh render must follow the acknowledged baseline"
    );
    let mut v2_view = StatusView::open(&tmp.path().to_string_lossy()).expect("oracle status view");
    let v2_tree = v2_view.render(&oracle_ctx);
    let new_file_line = line_of(&v2_tree, "new.txt", NodeKind::File, None, None);
    let v2_symbols = v2_tree.document_symbols();
    assert!(!v2_symbols.is_empty());

    let definition_request = |id| {
        json!({"jsonrpc":"2.0","id":id,"method":"textDocument/definition",
        "params":{"textDocument":{"uri":uri},"position":{"line":new_file_line,"character":0}}})
    };
    let symbols_request = |id| {
        json!({"jsonrpc":"2.0","id":id,"method":"textDocument/documentSymbol",
        "params":{"textDocument":{"uri":uri}}})
    };
    server.send(definition_request(5));
    let def_v1 = server.response_with_id(5);
    assert!(def_v1["error"].is_null(), "{def_v1}");
    assert_eq!(
        def_v1["result"],
        Value::Null,
        "unacked v2 must not affect definition: {def_v1}"
    );
    server.send(symbols_request(6));
    let symbols_v1 = server.response_with_id(6);
    assert!(symbols_v1["error"].is_null(), "{symbols_v1}");
    assert_eq!(
        symbols_v1["result"],
        json!(v1_symbols),
        "unacked v2 must not affect symbols: {symbols_v1}"
    );

    server.send(
        json!({"jsonrpc":"2.0","method":"view/rendered","params":{"viewId":view_id,"version":v2}}),
    );
    server.send(definition_request(7));
    let def_v2 = server.response_with_id(7);
    assert_eq!(
        def_v2["result"]["uri"],
        json!(file_uri(&tmp.path().to_string_lossy(), "new.txt")),
        "{def_v2}"
    );
    server.send(symbols_request(8));
    let symbols_v2 = server.response_with_id(8);
    assert_eq!(symbols_v2["result"], json!(v2_symbols));
    assert_ne!(symbols_v1["result"], symbols_v2["result"]);

    server.shutdown_and_exit();
    let status = server.finish(std::time::Duration::from_secs(10));
    assert!(status.success(), "server exited: {status:?}");
}
