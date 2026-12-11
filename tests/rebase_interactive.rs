use magit_lsp_test_support as common;

use common::stdio::{server_binary, TestServer};
use common::{git, write, RepoFixture, TestSession, STATUS_VIEWPORT};
use magit_lsp::config::Profile;
use magit_lsp::git::GitRepo;
use magit_lsp::rebase_plan::PreparedRebase;
use magit_lsp::rebase_sequence_editor::{command_for, SequenceEditorPolicy, PLAN_FILE_ENV};
use magit_lsp::rebase_todo::TodoAction;
use magit_lsp::rebase_todo_view::RebaseTodoView;
use serde_json::{json, Value};
use std::process::Command;
use tempfile::TempDir;

#[test]
fn sequence_editor_helper_copies_exact_bytes_for_paths_with_quotes() {
    magit_lsp_test_support::cargo_server_binary!();
    let dir = TempDir::new().unwrap();
    let source = dir.path().join("plan ' source");
    let destination = dir.path().join("todo ' destination");
    let bytes = b"pick abc\0def\n";
    std::fs::write(&source, bytes).unwrap();
    let status = Command::new(server_binary())
        .args(["--sequence-editor-helper", "prepared"])
        .arg(&destination)
        .env(PLAN_FILE_ENV, &source)
        .status()
        .unwrap();
    assert!(status.success());
    assert_eq!(std::fs::read(destination).unwrap(), bytes);
}

#[test]
fn an_invalid_explicit_helper_selection_fails_without_a_cargo_fallback() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "sequence_editor_helper_copies_exact_bytes_for_paths_with_quotes",
            "--nocapture",
        ])
        .env(common::stdio::SERVER_BINARY_ENV, "relative/magit-lsp")
        .output()
        .unwrap();
    assert!(
        !output.status.success(),
        "invalid helper selection succeeded"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("must be an absolute path"),
        "the helper selection was not refused: {stderr}"
    );
}

#[test]
fn sequence_editor_helper_fails_closed_on_missing_inputs_and_bad_arguments() {
    magit_lsp_test_support::cargo_server_binary!();
    let dir = TempDir::new().unwrap();
    let destination = dir.path().join("todo");
    std::fs::write(&destination, b"unrelated").unwrap();
    let binary = server_binary();
    for (args, source) in [
        (
            vec!["--sequence-editor-helper", "prepared"],
            Some(dir.path().join("source")),
        ),
        (
            vec!["--sequence-editor-helper", "prepared", "one", "extra"],
            Some(dir.path().join("source")),
        ),
        (vec!["--sequence-editor-helper", "prepared", "todo"], None),
        (
            vec!["--sequence-editor-helper", "prepared", "todo"],
            Some(dir.path().join("missing-source")),
        ),
    ] {
        let mut command = Command::new(&binary);
        command.args(args);
        if let Some(source) = source {
            command.env(PLAN_FILE_ENV, source);
        } else {
            command.env_remove(PLAN_FILE_ENV);
        }
        assert!(!command.current_dir(dir.path()).status().unwrap().success());
        assert_eq!(std::fs::read(&destination).unwrap(), b"unrelated");
    }
    let source = dir.path().join("source");
    std::fs::write(&source, b"plan").unwrap();
    assert!(!Command::new(&binary)
        .args(["--sequence-editor-helper", "prepared", "missing/todo"])
        .env(PLAN_FILE_ENV, source)
        .current_dir(dir.path())
        .status()
        .unwrap()
        .success());
    assert_eq!(std::fs::read(&destination).unwrap(), b"unrelated");

    let destination = dir.path().join("todo ' preserve");
    let bytes = b"# transformed\npick abc fixup! subject\0\n";
    std::fs::write(&destination, bytes).unwrap();
    assert!(Command::new(&binary)
        .args(["--sequence-editor-helper", "preserve"])
        .arg(&destination)
        .env_remove(PLAN_FILE_ENV)
        .status()
        .unwrap()
        .success());
    assert_eq!(std::fs::read(&destination).unwrap(), bytes);
    assert!(!Command::new(&binary)
        .args(["--sequence-editor-helper", "unknown"])
        .arg(&destination)
        .env_remove(PLAN_FILE_ENV)
        .status()
        .unwrap()
        .success());
}

#[test]
fn sequence_editor_command_quotes_spaces_and_apostrophes() {
    assert_eq!(
        command_for(
            std::path::Path::new("/tmp/a path/it's magit-lsp"),
            SequenceEditorPolicy::PreparedReplacement
        ),
        "'/tmp/a path/it'\\''s magit-lsp' --sequence-editor-helper prepared"
    );
}

fn repo() -> (TempDir, GitRepo, String) {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-b", "main"]);
    git(dir.path(), &["config", "user.name", "Test"]);
    git(dir.path(), &["config", "user.email", "test@example.com"]);
    write(&dir.path().join("file"), "zero\n");
    git(dir.path(), &["add", "file"]);
    git(dir.path(), &["commit", "-m", "zero"]);
    let base = git(dir.path(), &["rev-parse", "HEAD"]).trim().to_owned();
    for message in ["one", "two", "three"] {
        write(&dir.path().join("file"), &format!("{message}\n"));
        git(dir.path(), &["commit", "-am", message]);
    }
    let repo = GitRepo::open(dir.path()).unwrap();
    (dir, repo, base)
}

/// A repository whose `base..HEAD` range contains one merge commit.
fn merged_repo() -> (TempDir, GitRepo, String) {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-b", "main"]);
    git(dir.path(), &["config", "user.name", "Test"]);
    git(dir.path(), &["config", "user.email", "test@example.com"]);
    write(&dir.path().join("file"), "zero\n");
    git(dir.path(), &["add", "file"]);
    git(dir.path(), &["commit", "-m", "zero"]);
    let base = git(dir.path(), &["rev-parse", "HEAD"]).trim().to_owned();
    git(dir.path(), &["checkout", "-b", "side"]);
    write(&dir.path().join("side"), "side\n");
    git(dir.path(), &["add", "side"]);
    git(dir.path(), &["commit", "-m", "side"]);
    git(dir.path(), &["checkout", "main"]);
    write(&dir.path().join("main"), "main\n");
    git(dir.path(), &["add", "main"]);
    git(dir.path(), &["commit", "-m", "main"]);
    git(
        dir.path(),
        &["merge", "--no-ff", "side", "-m", "merge side"],
    );
    let repo = GitRepo::open(dir.path()).unwrap();
    (dir, repo, base)
}

/// Poll a detached worker's repository result until `condition` holds.
fn wait_for_repository(condition: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !condition() {
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for the detached rebase worker"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

fn state(dir: &std::path::Path) -> (String, String, Vec<u8>, Vec<u8>, String, String, bool) {
    (
        git(dir, &["rev-parse", "HEAD"]),
        git(dir, &["write-tree"]),
        std::fs::read(dir.join("file")).unwrap(),
        std::fs::read(dir.join(".git/HEAD")).unwrap(),
        git(dir, &["status", "--porcelain"]),
        git(dir, &["show-ref"]),
        dir.join(".git/rebase-merge").exists() || dir.join(".git/rebase-apply").exists(),
    )
}

/// Open a tall status view and acknowledge its fresh render.
fn open_status_view(server: &mut TestServer, id: i64, path: &std::path::Path) -> (String, u64) {
    server.send(
        json!({"jsonrpc":"2.0","id":id,"method":"view/open","params":{
        "kind":"status","args":{"repo_path": path.to_string_lossy()},
        "viewport":{"cols":100,"rows":60}}}),
    );
    let opened = server.response_with_id(id);
    let view_id = opened["result"]["id"]
        .as_str()
        .expect("view id")
        .to_string();
    let render = server.recv();
    assert_eq!(render["method"], json!("view/render"), "{render}");
    let keymap = server.recv();
    assert_eq!(keymap["method"], json!("view/keymap"), "{keymap}");
    let ready = server.wait_for_view_render_after(
        &view_id,
        render["params"]["version"]
            .as_u64()
            .expect("initial render version"),
    );
    let version = ready["params"]["version"]
        .as_u64()
        .expect("ready render version");
    server.send(json!({"jsonrpc":"2.0","method":"view/rendered","params":{
        "viewId":view_id,"version":version}}));
    (view_id, version)
}

/// Acknowledge a view the server pushed and return its rendered text lines.
fn open_pushed_view(server: &mut TestServer, view: &str) -> Vec<String> {
    let mut render = false;
    let mut keymap = false;
    let mut version = None;
    let mut text = Vec::new();
    while !render || !keymap {
        let message = server.recv();
        if message["params"]["viewId"] == view {
            if message["method"] == "view/render" {
                render = true;
                version = message["params"]["version"].as_u64();
                text = message["params"]["text"]
                    .as_array()
                    .map(|lines| {
                        lines
                            .iter()
                            .filter_map(|line| line.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
            }
            keymap |= message["method"] == "view/keymap";
        }
    }
    server.send(json!({"jsonrpc":"2.0","method":"view/rendered","params":{
        "viewId":view,"version":version.unwrap()}}));
    text
}

/// Press one key at `line` in `view` and return the response.
fn press_key(
    server: &mut TestServer,
    id: i64,
    view: &str,
    version: u64,
    key: &str,
    line: u64,
) -> Value {
    server.send(
        json!({"jsonrpc":"2.0","id":id,"method":"view/key","params":{
        "viewId":view,"version":version,"key":key,"editorMode":"normal",
        "cursor":{"line":line,"column":0}}}),
    );
    server.response_with_id(id)
}

/// The id of the view a response pushed when it acted.
fn pushed_view(response: &Value) -> String {
    response["result"]["effects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|effect| effect["type"] == "pushView")
        .expect("pushView")["descriptor"]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[test]
fn exclusive_base_plan_has_full_oid_membership_and_discard_is_read_only() {
    let (dir, repo, base) = repo();
    let before = state(dir.path());
    let mut plan = PreparedRebase::prepare(&repo, &base, &[]).unwrap();
    assert_eq!(plan.entries().len(), 3);
    assert!(plan.entries().iter().all(|entry| entry.oid.len() == 40));
    let chosen = plan.entries()[1].oid.clone();
    plan.set_action(&chosen, TodoAction::Edit).unwrap();
    plan.move_before(&chosen, None).unwrap();
    plan.validate_launch(&repo).unwrap();
    drop(plan);
    assert_eq!(state(dir.path()), before);
}

#[test]
fn prepared_message_actions_refuse_before_launch_without_mutation() {
    magit_lsp_test_support::cargo_server_binary!();
    let (dir, repo, base) = repo();
    let baseline = state(dir.path());
    for action in [TodoAction::Reword, TodoAction::Squash] {
        let mut plan = PreparedRebase::prepare(&repo, &base, &[]).unwrap();
        let chosen = plan.entries()[1].oid.clone();
        plan.set_action(&chosen, action).unwrap();
        let entries = plan.entries().to_vec();
        plan.validate_launch(&repo).unwrap();
        let error = plan
            .launch_outcome(&repo, server_binary().as_path(), &[])
            .unwrap_err();
        assert!(error.to_string().contains("managed commit-message editor"));
        assert_eq!(plan.entries(), entries);
        assert_eq!(state(dir.path()), baseline);
    }
}

#[test]
fn prepared_plan_rejected_edits_preserve_complete_entries() {
    let (_dir, repo, base) = repo();
    let mut plan = PreparedRebase::prepare(&repo, &base, &[]).unwrap();
    let ids = plan
        .entries()
        .iter()
        .map(|entry| entry.oid.clone())
        .collect::<Vec<_>>();

    let before = plan.entries().to_vec();
    assert!(plan.move_before(&ids[0], Some("unknown")).is_err());
    assert_eq!(plan.entries(), before);
    assert!(plan.move_before(&ids[0], Some(&ids[0])).is_err());
    assert_eq!(plan.entries(), before);

    plan.set_action(&ids[1], TodoAction::Fixup).unwrap();
    let before = plan.entries().to_vec();
    assert!(plan.move_before(&ids[0], None).is_err());
    assert_eq!(plan.entries(), before);

    plan.set_action(&ids[0], TodoAction::Reword).unwrap();
    let before = plan.entries().to_vec();
    assert!(plan.set_action(&ids[0], TodoAction::Squash).is_err());
    assert_eq!(plan.entries(), before);
}

#[test]
fn launch_uses_edited_order_and_drop_despite_autosquash_config() {
    magit_lsp_test_support::cargo_server_binary!();
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-b", "main"]);
    git(dir.path(), &["config", "user.name", "Test"]);
    git(dir.path(), &["config", "user.email", "test@example.com"]);
    write(&dir.path().join("base"), "base\n");
    git(dir.path(), &["add", "."]);
    git(dir.path(), &["commit", "-m", "base"]);
    let base = git(dir.path(), &["rev-parse", "HEAD"]).trim().to_owned();
    for (name, value) in [("one", "1"), ("two", "2"), ("three", "3")] {
        write(&dir.path().join(name), value);
        git(dir.path(), &["add", name]);
        git(dir.path(), &["commit", "-m", name]);
    }
    let repo = GitRepo::open(dir.path()).unwrap();
    git(dir.path(), &["config", "rebase.autoSquash", "true"]);
    let mut plan = PreparedRebase::prepare(&repo, &base, &[]).unwrap();
    let oids = plan
        .entries()
        .iter()
        .map(|entry| entry.oid.clone())
        .collect::<Vec<_>>();
    plan.set_action(&oids[1], TodoAction::Drop).unwrap();
    plan.move_before(&oids[2], Some(&oids[0])).unwrap();
    plan.launch(&repo, server_binary().as_path()).unwrap();
    assert_eq!(
        git(
            dir.path(),
            &["rev-list", "--reverse", &format!("{base}..HEAD")]
        )
        .lines()
        .count(),
        2
    );
    assert_eq!(git(dir.path(), &["show", "HEAD:three"]).trim(), "3");
    assert_eq!(
        git(dir.path(), &["log", "-3", "--format=%s", "--reverse"])
            .lines()
            .collect::<Vec<_>>(),
        vec!["base", "three", "one"]
    );
    assert!(!dir.path().join("two").exists());
}

#[test]
fn prepared_plan_refuses_same_oid_branch_switch_and_detach() {
    magit_lsp_test_support::cargo_server_binary!();
    for detach in [false, true] {
        let (dir, repo, base) = repo();
        let mut plan = PreparedRebase::prepare(&repo, &base, &[]).unwrap();
        let oid = plan.entries()[1].oid.clone();
        plan.set_action(&oid, TodoAction::Drop).unwrap();
        let head = git(dir.path(), &["rev-parse", "HEAD"]);
        if detach {
            git(dir.path(), &["checkout", "--detach", "HEAD"]);
        } else {
            git(dir.path(), &["branch", "side", head.trim()]);
            git(dir.path(), &["checkout", "side"]);
        }
        let before = state(dir.path());
        let entries = plan.entries().to_vec();
        let error = plan.launch(&repo, server_binary().as_path()).unwrap_err();
        assert!(error.to_string().contains("HEAD attachment changed"));
        assert_eq!(plan.entries(), entries);
        assert_eq!(state(dir.path()), before);
    }
}

fn conflicting_plan() -> (TempDir, GitRepo, String, PreparedRebase) {
    conflicting_plan_with(&[])
}

fn conflicting_plan_with(arguments: &[String]) -> (TempDir, GitRepo, String, PreparedRebase) {
    let dir = TempDir::new().unwrap();
    git(dir.path(), &["init", "-b", "main"]);
    git(dir.path(), &["config", "user.name", "Test"]);
    git(dir.path(), &["config", "user.email", "test@example.com"]);
    write(&dir.path().join("file"), "base\n");
    git(dir.path(), &["add", "file"]);
    git(dir.path(), &["commit", "-m", "base"]);
    let base = git(dir.path(), &["rev-parse", "HEAD"]).trim().to_owned();
    for (content, message) in [("first\n", "first"), ("second\n", "second")] {
        write(&dir.path().join("file"), content);
        git(dir.path(), &["commit", "-am", message]);
    }
    let repo = GitRepo::open(dir.path()).unwrap();
    let mut plan = PreparedRebase::prepare(&repo, &base, arguments).unwrap();
    let entries = plan
        .entries()
        .iter()
        .map(|entry| entry.oid.clone())
        .collect::<Vec<_>>();
    plan.move_before(&entries[1], Some(&entries[0])).unwrap();
    (dir, repo, base, plan)
}

#[test]
fn edited_plan_conflict_survives_resolution_and_continue() {
    magit_lsp_test_support::cargo_server_binary!();
    let (dir, repo, _base, plan) = conflicting_plan();
    let error = plan.launch(&repo, server_binary().as_path()).unwrap_err();
    assert!(!error.to_string().trim().is_empty());
    assert_eq!(
        git(dir.path(), &["show", "-s", "--format=%s", "HEAD"]).trim(),
        "base"
    );
    assert_eq!(
        git(dir.path(), &["status", "--porcelain"]).trim(),
        "UU file"
    );
    let conflicted = String::from_utf8(std::fs::read(dir.path().join("file")).unwrap()).unwrap();
    assert!(conflicted.starts_with("<<<<<<< HEAD\nbase\n=======\nsecond\n>>>>>>> "));
    assert!(repo.rebase_state().unwrap().unwrap().conflicted);
    while repo.rebase_state().unwrap().is_some() {
        write(&dir.path().join("file"), "resolved\n");
        git(dir.path(), &["add", "file"]);
        repo.rebase_continue().unwrap_or_else(|error| {
            assert!(repo.rebase_state().unwrap().unwrap().conflicted, "{error}");
        });
    }
    assert_eq!(git(dir.path(), &["show", "HEAD:file"]).trim(), "resolved");
    assert_eq!(
        git(dir.path(), &["log", "-3", "--format=%s", "--reverse"])
            .lines()
            .collect::<Vec<_>>(),
        vec!["base", "second"]
    );
    assert_eq!(repo.rebase_state().unwrap(), None);
}

#[test]
fn edited_plan_conflict_abort_restores_original_repository() {
    magit_lsp_test_support::cargo_server_binary!();
    let (dir, repo, _, plan) = conflicting_plan();
    let before = state(dir.path());
    assert!(plan.launch(&repo, server_binary().as_path()).is_err());
    assert!(repo.rebase_state().unwrap().is_some());
    repo.rebase_abort().unwrap();
    assert_eq!(state(dir.path()), before);
    assert_eq!(repo.rebase_state().unwrap(), None);
}

#[test]
fn intentional_edit_pause_abort_restores_original_repository() {
    magit_lsp_test_support::cargo_server_binary!();
    let (dir, repo, _, mut plan) = conflicting_plan();
    let entries = plan
        .entries()
        .iter()
        .map(|entry| entry.oid.clone())
        .collect::<Vec<_>>();
    plan.move_before(&entries[1], Some(&entries[0])).unwrap();
    let first = plan.entries()[0].oid.clone();
    plan.set_action(&first, TodoAction::Edit).unwrap();
    let before = state(dir.path());
    plan.launch(&repo, server_binary().as_path()).unwrap();
    assert_eq!(git(dir.path(), &["status", "--porcelain"]), "");
    assert!(!repo.rebase_state().unwrap().unwrap().conflicted);
    repo.rebase_abort().unwrap();
    assert_eq!(state(dir.path()), before);
    assert_eq!(repo.rebase_state().unwrap(), None);
}

#[test]
fn prepared_todo_view_edits_in_memory_and_cannot_save_paused_file() {
    let (dir, repo, base) = repo();
    let before = state(dir.path());
    let plan = PreparedRebase::prepare(&repo, &base, &[]).unwrap();
    let membership = plan
        .entries()
        .iter()
        .map(|entry| entry.oid.clone())
        .collect::<Vec<_>>();
    let mut view = RebaseTodoView::prepared(repo, plan);
    let tree = view.render();
    assert_eq!(
        tree.nodes
            .iter()
            .map(|node| node.commit.clone().unwrap())
            .collect::<Vec<_>>(),
        membership
    );
    view.set_action(&membership[1], TodoAction::Reword).unwrap();
    view.move_before(&membership[2], Some(&membership[0]))
        .unwrap();
    assert_eq!(
        view.render()
            .nodes
            .iter()
            .map(|node| node.commit.clone().unwrap())
            .collect::<Vec<_>>(),
        vec![
            membership[2].clone(),
            membership[0].clone(),
            membership[1].clone()
        ]
    );
    assert!(view
        .save()
        .unwrap_err()
        .to_string()
        .contains("cannot be saved"));
    drop(view);
    assert_eq!(state(dir.path()), before);
}

#[test]
fn interactive_rebase_confirmation_opens_prepared_rows_for_selected_base() {
    let (dir, repo, base) = repo();
    let expected = PreparedRebase::prepare(&repo, &base, &[])
        .unwrap()
        .entries()
        .iter()
        .map(|entry| entry.oid.clone())
        .collect::<Vec<_>>();
    let mut test = TestSession::new(dir.path().to_string_lossy(), Profile::Standard);
    test.open_status_view(STATUS_VIEWPORT);
    test.press("r");
    assert_eq!(
        *test.session.views().get(test.view_id()).unwrap().kind(),
        magit_lsp::view::ViewKind::Menu("menu.rebase".to_string())
    );
    let selected = test.press("i");
    assert_eq!(
        *test.session.views().get(test.view_id()).unwrap().kind(),
        magit_lsp::view::ViewKind::Log,
        "effects: {:?}",
        selected.effects
    );
    test.ack();
    let selected_base = test
        .tree()
        .line_nodes
        .iter()
        .position(|line| {
            test.tree().node(&line.node).is_some_and(|node| {
                node.kind == magit_lsp::tree::NodeKind::Commit
                    && node.commit.as_deref() == Some(base.as_str())
            })
        })
        .unwrap();
    test.set_cursor(magit_lsp::protocol::Cursor {
        line: selected_base,
        column: 0,
    });
    let confirmed = test.invoke_here("common.confirm");
    assert_eq!(
        *test.session.views().get(test.view_id()).unwrap().kind(),
        magit_lsp::view::ViewKind::RebaseTodo,
        "effects: {:?}",
        confirmed.effects
    );
    let rows = test
        .tree()
        .nodes
        .iter()
        .filter_map(|node| node.commit.clone())
        .collect::<Vec<_>>();
    assert_eq!(rows, expected);
    assert!(rows.iter().all(|oid| oid.len() == 40));
}

#[test]
fn edited_initial_rebase_cancel_preserves_repository_and_restores_caller() {
    let (dir, _repo, base) = repo();
    let before = state(dir.path());
    let mut test = TestSession::new(dir.path().to_string_lossy(), Profile::Standard);
    test.open_status_view(STATUS_VIEWPORT);
    test.press("r");
    test.press("i");
    test.ack();
    let selected_base = test
        .tree()
        .line_nodes
        .iter()
        .position(|line| {
            test.tree().node(&line.node).is_some_and(|node| {
                node.kind == magit_lsp::tree::NodeKind::Commit
                    && node.commit.as_deref() == Some(base.as_str())
            })
        })
        .unwrap();
    test.set_cursor(magit_lsp::protocol::Cursor {
        line: selected_base,
        column: 0,
    });
    test.invoke_here("common.confirm");
    let first = test
        .tree()
        .nodes
        .iter()
        .find(|node| node.commit.is_some())
        .unwrap()
        .commit
        .clone()
        .unwrap();
    let row = test
        .tree()
        .line_nodes
        .iter()
        .position(|line| {
            test.tree()
                .node(&line.node)
                .is_some_and(|node| node.commit.as_deref() == Some(first.as_str()))
        })
        .unwrap();
    test.set_cursor(magit_lsp::protocol::Cursor {
        line: row,
        column: 0,
    });
    test.press("r");
    assert!(test
        .tree()
        .nodes
        .iter()
        .any(|node| node.commit.as_deref() == Some(first.as_str())
            && node.status.as_deref() == Some("reword")));
    test.press("Escape");
    assert_eq!(test.view_id(), "v1");
    assert_eq!(state(dir.path()), before);
    let refresh = test.invoke("common.refresh");
    assert!(common::message_texts(&refresh.effects).is_empty());
    assert_eq!(
        *test.session.views().get(test.view_id()).unwrap().kind(),
        magit_lsp::view::ViewKind::Status
    );
}

#[test]
fn initial_rebase_selector_cancel_and_stale_preparation_keep_caller_usable() {
    let (dir, _, _) = repo();
    let before = state(dir.path());
    let mut test = TestSession::new(dir.path().to_string_lossy(), Profile::Standard);
    test.open_status_view(STATUS_VIEWPORT);
    test.press("r");
    test.press("i");
    test.press("Escape");
    assert_eq!(test.view_id(), "v1");
    assert_eq!(state(dir.path()), before);
    let refresh = test.invoke("common.refresh");
    assert!(common::message_texts(&refresh.effects).is_empty());
    assert_eq!(
        *test.session.views().get(test.view_id()).unwrap().kind(),
        magit_lsp::view::ViewKind::Status
    );
}

#[test]
fn initial_rebase_invalid_selection_keeps_caller_usable() {
    let (dir, _, _) = repo();
    let before = state(dir.path());
    let mut test = TestSession::new(dir.path().to_string_lossy(), Profile::Standard);
    test.open_status_view(STATUS_VIEWPORT);
    test.press("r");
    test.press("i");
    test.ack();
    test.set_cursor(magit_lsp::protocol::Cursor { line: 0, column: 0 });
    let invalid = test.invoke_here("common.confirm");
    assert!(
        common::message_texts(&invalid.effects)
            .iter()
            .any(|message| !message.trim().is_empty()),
        "effects: {:?}",
        invalid.effects
    );
    assert_eq!(
        *test.session.views().get(test.view_id()).unwrap().kind(),
        magit_lsp::view::ViewKind::Log
    );
    assert_eq!(state(dir.path()), before);
    assert!(common::message_texts(&test.invoke("common.refresh").effects).is_empty());
}

#[test]
fn initial_rebase_preparation_failure_keeps_caller_usable() {
    let (dir, _, base) = repo();
    let mut test = TestSession::new(dir.path().to_string_lossy(), Profile::Standard);
    test.open_status_view(STATUS_VIEWPORT);
    test.press("r");
    test.press("i");
    test.ack();
    write(&dir.path().join("file"), "changed after selector opened\n");
    let before = state(dir.path());
    let selected_base = test
        .tree()
        .line_nodes
        .iter()
        .position(|line| {
            test.tree().node(&line.node).is_some_and(|node| {
                node.kind == magit_lsp::tree::NodeKind::Commit
                    && node.commit.as_deref() == Some(base.as_str())
            })
        })
        .unwrap();
    test.set_cursor(magit_lsp::protocol::Cursor {
        line: selected_base,
        column: 0,
    });
    let result = test.invoke_here("common.confirm");
    assert!(
        common::message_texts(&result.effects)
            .iter()
            .any(|message| message.contains("cannot prepare rebase")),
        "effects: {:?}",
        result.effects
    );
    assert_eq!(state(dir.path()), before);
    assert_eq!(
        *test.session.views().get(test.view_id()).unwrap().kind(),
        magit_lsp::view::ViewKind::Log
    );
    assert!(common::message_texts(&test.invoke("common.refresh").effects).is_empty());
}

#[test]
fn invalid_and_stale_inputs_fail_without_losing_plan_or_writing_repository() {
    magit_lsp_test_support::cargo_server_binary!();
    let (dir, repo, base) = repo();
    assert!(PreparedRebase::prepare(&repo, "not-a-revision", &[]).is_err());
    let mut head_plan = PreparedRebase::prepare(&repo, &base, &[]).unwrap();
    let head_edit = head_plan.entries()[0].oid.clone();
    head_plan.set_action(&head_edit, TodoAction::Edit).unwrap();
    write(&dir.path().join("file"), "head-change\n");
    git(dir.path(), &["commit", "-am", "head-change"]);
    let head_instructions = head_plan.entries().to_vec();
    assert!(head_plan
        .validate_launch(&repo)
        .unwrap_err()
        .to_string()
        .contains("HEAD changed"));
    assert_eq!(head_plan.entries(), head_instructions);
    let stale_state = state(dir.path());
    assert!(head_plan
        .launch(&repo, server_binary().as_path())
        .unwrap_err()
        .to_string()
        .contains("HEAD changed"));
    assert_eq!(head_plan.entries(), head_instructions);
    assert_eq!(state(dir.path()), stale_state);
    git(dir.path(), &["reset", "--hard", "HEAD~1"]);
    let mut plan = PreparedRebase::prepare(&repo, &base, &[]).unwrap();
    let chosen = plan.entries()[0].oid.clone();
    plan.set_action(&chosen, TodoAction::Edit).unwrap();
    write(&dir.path().join("file"), "external\n");
    let edited = plan.entries().to_vec();
    assert!(plan
        .validate_launch(&repo)
        .unwrap_err()
        .to_string()
        .contains("changes"));
    assert_eq!(plan.entries(), edited);
    git(dir.path(), &["checkout", "--", "file"]);
    write(&dir.path().join("file"), "changed-index\n");
    git(dir.path(), &["add", "file"]);
    assert!(plan.validate_launch(&repo).is_err());
    assert_eq!(plan.entries(), edited);
}

#[test]
fn merge_base_and_active_operation_are_rejected_readably() {
    let (dir, repo, _) = repo();
    let head = git(dir.path(), &["rev-parse", "HEAD"]).trim().to_owned();
    assert!(PreparedRebase::prepare(&repo, &head, &[])
        .unwrap_err()
        .to_string()
        .contains("no commits"));
    let output = std::process::Command::new("git")
        .args(["rebase", "-i", "HEAD~2"])
        .current_dir(dir.path())
        .env("GIT_SEQUENCE_EDITOR", "sed -i.bak '1s/^pick /edit /'")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "rebase fixture: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(PreparedRebase::prepare(&repo, "HEAD~1", &[])
        .unwrap_err()
        .to_string()
        .contains("operation"));
    git(dir.path(), &["rebase", "--abort"]);
}

#[test]
fn nonlinear_replay_range_is_rejected() {
    let (dir, repo, base) = repo();
    git(dir.path(), &["branch", "side", &base]);
    git(dir.path(), &["checkout", "side"]);
    write(&dir.path().join("side"), "side\n");
    git(dir.path(), &["add", "side"]);
    git(dir.path(), &["commit", "-m", "side"]);
    git(dir.path(), &["checkout", "main"]);
    git(dir.path(), &["merge", "--no-ff", "side", "-m", "merge"]);
    assert!(PreparedRebase::prepare(&repo, &base, &[])
        .unwrap_err()
        .to_string()
        .contains("linear"));
}

#[test]
fn prepared_merge_plan_accepts_topology_edits_and_rejects_identity_changes() {
    magit_lsp_test_support::cargo_server_binary!();
    let flags = vec!["--rebase-merges".to_string()];
    let (dir, repo, base) = merged_repo();
    let merge = git(
        dir.path(),
        &["rev-list", "--merges", &format!("{base}..HEAD")],
    )
    .trim()
    .to_owned();
    let independent = PreparedRebase::prepare(&repo, &base, &flags)
        .unwrap()
        .entries()
        .iter()
        .filter(|entry| entry.oid != merge)
        .map(|entry| entry.oid.clone())
        .collect::<Vec<_>>();
    assert_eq!(independent.len(), 2);

    // Reordering commits around the merge keeps its identity and topology.
    let mut plan = PreparedRebase::prepare(&repo, &base, &flags).unwrap();
    plan.move_before(&independent[1], Some(&independent[0]))
        .unwrap();
    plan.validate_launch(&repo).unwrap();
    plan.launch(&repo, server_binary().as_path()).unwrap();
    assert_eq!(
        git(
            dir.path(),
            &["rev-list", "--count", "--merges", &format!("{base}..HEAD")]
        )
        .trim(),
        "1"
    );
    assert!(git(
        dir.path(),
        &["log", "--merges", "--format=%s", &format!("{base}..HEAD")]
    )
    .contains("merge side"));

    // A merge identity cannot be dropped, retargeted or reordered past a parent.
    let (dir, repo, base) = merged_repo();
    let merge = git(
        dir.path(),
        &["rev-list", "--merges", &format!("{base}..HEAD")],
    )
    .trim()
    .to_owned();
    let mut plan = PreparedRebase::prepare(&repo, &base, &flags).unwrap();
    let before = plan.entries().to_vec();
    for action in [TodoAction::Drop, TodoAction::Edit] {
        assert!(plan.set_action(&merge, action).is_err());
        assert_eq!(plan.entries(), before);
    }
    let first = plan.entries()[0].oid.clone();
    plan.move_before(&merge, Some(&first)).unwrap();
    assert!(plan
        .validate_launch(&repo)
        .unwrap_err()
        .to_string()
        .contains("merge parent ordering"));
    assert_eq!(dir.path().join(".git/rebase-merge").exists(), false);
}

#[test]
fn menu_selected_rebase_flags_reach_the_launched_git_rebase() {
    magit_lsp_test_support::cargo_server_binary!();
    let (tmp, _) = RepoFixture::new()
        .commit("base", [("base", "base\n")])
        .commit("one", [("one", "1\n")])
        .commit("two", [("two", "2\n")])
        .commit("three", [("three", "3\n")])
        .build();
    let base = tmp.git(&["rev-parse", "HEAD~3"]).trim().to_owned();
    let snapshot = || {
        (
            tmp.git(&["rev-parse", "HEAD"]),
            tmp.git(&["symbolic-ref", "HEAD"]),
            tmp.git(&["write-tree"]),
            tmp.git(&["ls-files", "--stage"]),
            tmp.git(&["status", "--porcelain"]),
            tmp.git(&["show-ref"]),
            tmp.path().join(".git/rebase-merge").exists()
                || tmp.path().join(".git/rebase-apply").exists(),
        )
    };
    let before = snapshot();
    // Keep the trace outside the worktree so the status view does not refresh
    // (and invalidate the menu origin) as the trace file grows.
    let trace_dir = TempDir::new().unwrap();
    let trace = trace_dir.path().join("trace.jsonl");
    let mut server = TestServer::spawn(&[("GIT_TRACE2_EVENT", trace.to_str().unwrap())]);
    assert!(server.initialize_rich(json!({}))["error"].is_null());
    let (status, status_version) = open_status_view(&mut server, 2, tmp.path());

    // Toggle the rebase menu's --signoff switch, then pick the interactive action.
    let menu = pushed_view(&press_key(&mut server, 3, &status, status_version, "r", 0));
    let menu_text = open_pushed_view(&mut server, &menu);
    if menu_text
        .iter()
        .any(|line| line.contains("arguments hidden"))
    {
        press_key(&mut server, 4, &menu, 1, "-", 0);
    }
    press_key(&mut server, 5, &menu, 1, "-", 0);
    press_key(&mut server, 6, &menu, 1, "s", 0);
    let selected = press_key(&mut server, 7, &menu, 1, "i", 0);
    let selector = pushed_view(&selected);
    open_pushed_view(&mut server, &selector);

    // Pick the exclusive base by its server-owned object id.
    let mut base_line = None;
    for line in 0..200 {
        let id = 100 + line as i64;
        server.send(
            json!({"jsonrpc":"2.0","id":id,"method":"view/invoke","params":{
            "viewId":selector,"command":"common.copy-value","version":1,
            "cursor":{"line":line,"column":0}}}),
        );
        let copied = server.response_with_id(id);
        if copied["result"]["effects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|effect| effect["type"] == "clipboard" && effect["text"] == base)
        {
            base_line = Some(line);
            break;
        }
    }
    let base_line = base_line.expect("server-owned base identity");
    server.send(
        json!({"jsonrpc":"2.0","id":400,"method":"view/invoke","params":{
        "viewId":selector,"command":"common.confirm","version":1,
        "cursor":{"line":base_line,"column":0}}}),
    );
    let confirmed = server.response_with_id(400);
    let todo = pushed_view(&confirmed);
    open_pushed_view(&mut server, &todo);

    // Edit the plan (drop the last commit) and submit it.
    press_key(&mut server, 500, &todo, 1, "d", 2);
    let submitted = press_key(&mut server, 501, &todo, 1, "ctrl+s", 0);
    if !cfg!(unix) {
        // Managed drafts require Unix, so the prepared submit is refused
        // asynchronously before Git runs: the repository keeps its exact
        // pre-submit state.
        let mut observed = std::mem::take(&mut server.notifications);
        observed.extend(server.drain_notifications());
        assert!(
            observed
                .iter()
                .any(|message| message["method"] == "window/showMessage"
                    && message["params"]["message"]
                        .as_str()
                        .is_some_and(|text| text.contains("managed commit drafts require Unix"))),
            "the Unix-only refusal was not delivered: {observed:#?}"
        );
        assert_eq!(snapshot(), before, "refused submit mutated the repo");
        server.send(json!({"jsonrpc":"2.0","id":600,"method":"view/resync",
            "params":{"viewId":status}}));
        let resynced = server.response_with_id(600);
        assert!(resynced["error"].is_null(), "transport stalled: {resynced}");
        server.shutdown_and_exit();
        assert!(server.finish(std::time::Duration::from_secs(10)).success());
        return;
    }
    let effects = submitted["result"]["effects"].as_array().unwrap();
    assert!(
        effects
            .iter()
            .any(|effect| effect["type"] == "popView" && effect["viewId"] == todo),
        "{submitted}"
    );
    assert!(
        effects
            .iter()
            .any(|effect| effect["type"] == "focusView" && effect["viewId"] == status),
        "{submitted}"
    );
    // The `sid` values of the exact `--signoff` invocations started so far.
    let started_sids = |events: &str| {
        let mut sids = std::collections::HashSet::new();
        for line in events.lines() {
            let Ok(event) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let launches = event["event"] == "start"
                && event["argv"].as_array().is_some_and(|argv| {
                    argv.iter().any(|arg| arg == "rebase")
                        && argv.iter().any(|arg| arg == "--signoff")
                });
            if launches {
                if let Some(sid) = event["sid"].as_str() {
                    sids.insert(sid.to_owned());
                }
            }
        }
        sids
    };
    // Exit codes of the exact invocations above, by `sid`.
    let exit_codes = |events: &str| {
        let started = started_sids(events);
        let mut codes = Vec::new();
        for line in events.lines() {
            let Ok(event) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if event["event"] == "exit"
                && event["sid"]
                    .as_str()
                    .is_some_and(|sid| started.contains(sid))
            {
                codes.push(event["code"].to_string());
            }
        }
        codes
    };
    // The exact invocation terminated (successfully or not); pairing the
    // terminal `exit` with the launch `sid` avoids both pre-start and
    // mid-rebase false positives from the subject poll.
    let terminated = |events: &str| !exit_codes(events).is_empty();
    let succeeded = |events: &str| exit_codes(events).iter().any(|code| code == "0");
    wait_for_repository(|| {
        std::fs::read_to_string(&trace)
            .map(|events| terminated(&events))
            .unwrap_or(false)
    });
    let events = std::fs::read_to_string(&trace).unwrap_or_default();
    let tail: Vec<_> = events.lines().rev().take(20).collect();
    assert!(
        succeeded(&events),
        "the exact --signoff invocation did not succeed (exits {:?}): {}",
        exit_codes(&events),
        tail.join("\n")
    );
    assert_eq!(
        tmp.git(&["log", "--format=%s", "--reverse", &format!("{base}..HEAD")]),
        "one\ntwo\n",
        "final graph missing after successful rebase; exits {:?}:\n{}",
        exit_codes(&events),
        tail.join("\n")
    );
    let bodies = tmp.git(&["log", "--format=%B", &format!("{base}..HEAD")]);
    assert_eq!(
        bodies
            .matches("Signed-off-by: Test User <test@example.com>")
            .count(),
        2,
        "the menu-selected --signoff never reached git rebase: {bodies}"
    );
    assert_eq!(
        tmp.git(&["symbolic-ref", "HEAD"]).trim(),
        "refs/heads/main",
        "branch not restored after successful rebase: {}",
        tmp.git(&["symbolic-ref", "HEAD"])
    );
    assert!(
        !tmp.path().join(".git/rebase-merge").exists()
            && !tmp.path().join(".git/rebase-apply").exists(),
        "rebase state remains after successful rebase; exits {:?}:\n{}",
        exit_codes(&events),
        tail.join("\n")
    );
    server.shutdown_and_exit();
    assert!(server.finish(std::time::Duration::from_secs(10)).success());
}

#[test]
fn rebase_merges_menu_flag_launches_and_recreates_the_merge() {
    magit_lsp_test_support::cargo_server_binary!();
    let (tmp, _repo, base) = merged_repo();
    let before = state(tmp.path());
    // Keep the trace outside the worktree so the status view does not refresh
    // (and invalidate the menu origin) as the trace file grows.
    let trace_dir = TempDir::new().unwrap();
    let trace = trace_dir.path().join("trace.jsonl");
    let mut server = TestServer::spawn(&[("GIT_TRACE2_EVENT", trace.to_str().unwrap())]);
    assert!(server.initialize_rich(json!({}))["error"].is_null());
    let (status, status_version) = open_status_view(&mut server, 2, tmp.path());

    // Toggle the rebase menu's --rebase-merges switch, then pick the interactive action.
    let menu = pushed_view(&press_key(&mut server, 3, &status, status_version, "r", 0));
    let menu_text = open_pushed_view(&mut server, &menu);
    if menu_text
        .iter()
        .any(|line| line.contains("arguments hidden"))
    {
        press_key(&mut server, 4, &menu, 1, "-", 0);
    }
    press_key(&mut server, 5, &menu, 1, "-", 0);
    press_key(&mut server, 6, &menu, 1, "r", 0);
    let selected = press_key(&mut server, 7, &menu, 1, "i", 0);
    assert!(
        selected["result"]["effects"]
            .as_array()
            .unwrap()
            .iter()
            .all(|effect| effect["type"] != "message"),
        "-r warned instead of opening a base selector: {selected}"
    );
    let selector = pushed_view(&selected);
    open_pushed_view(&mut server, &selector);

    // Pick the exclusive base by its server-owned object id.
    let mut base_line = None;
    for line in 0..200 {
        let id = 100 + line as i64;
        server.send(
            json!({"jsonrpc":"2.0","id":id,"method":"view/invoke","params":{
            "viewId":selector,"command":"common.copy-value","version":1,
            "cursor":{"line":line,"column":0}}}),
        );
        let copied = server.response_with_id(id);
        if copied["result"]["effects"]
            .as_array()
            .unwrap()
            .iter()
            .any(|effect| effect["type"] == "clipboard" && effect["text"] == base)
        {
            base_line = Some(line);
            break;
        }
    }
    let base_line = base_line.expect("server-owned base identity");
    server.send(
        json!({"jsonrpc":"2.0","id":400,"method":"view/invoke","params":{
        "viewId":selector,"command":"common.confirm","version":1,
        "cursor":{"line":base_line,"column":0}}}),
    );
    let confirmed = server.response_with_id(400);
    let todo = pushed_view(&confirmed);
    open_pushed_view(&mut server, &todo);

    let submitted = press_key(&mut server, 500, &todo, 1, "ctrl+s", 0);
    if !cfg!(unix) {
        // Managed drafts require Unix, so the prepared submit is refused
        // asynchronously before Git runs: the repository keeps its exact
        // pre-submit state and no launch is ever recorded.
        assert!(
            submitted["result"]["effects"]
                .as_array()
                .unwrap()
                .iter()
                .all(|effect| effect["type"] != "message"),
            "refusal arrived as a response effect instead of window/showMessage: {submitted}"
        );
        let mut observed = std::mem::take(&mut server.notifications);
        observed.extend(server.drain_notifications());
        assert!(
            observed
                .iter()
                .any(|message| message["method"] == "window/showMessage"
                    && message["params"]["message"]
                        .as_str()
                        .is_some_and(|text| text.contains("managed commit drafts require Unix"))),
            "the Unix-only refusal was not delivered: {observed:#?}"
        );
        assert_eq!(state(tmp.path()), before, "refused submit mutated the repo");
        server.send(json!({"jsonrpc":"2.0","id":600,"method":"view/resync",
            "params":{"viewId":status}}));
        let resynced = server.response_with_id(600);
        assert!(resynced["error"].is_null(), "transport stalled: {resynced}");
        server.shutdown_and_exit();
        assert!(server.finish(std::time::Duration::from_secs(10)).success());
        return;
    }
    assert!(
        submitted["result"]["effects"]
            .as_array()
            .unwrap()
            .iter()
            .all(|effect| effect["type"] != "message"),
        "launch reported an error: {submitted}"
    );
    // The `sid` values of the exact `--rebase-merges` invocations started so far.
    let started_sids = |events: &str| {
        let mut sids = std::collections::HashSet::new();
        for line in events.lines() {
            let Ok(event) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let launches = event["event"] == "start"
                && event["argv"].as_array().is_some_and(|argv| {
                    argv.iter().any(|arg| arg == "rebase")
                        && argv.iter().any(|arg| arg == "--rebase-merges")
                });
            if launches {
                if let Some(sid) = event["sid"].as_str() {
                    sids.insert(sid.to_owned());
                }
            }
        }
        sids
    };
    // Exit codes of the exact invocations above, by `sid`.
    let exit_codes = |events: &str| {
        let started = started_sids(events);
        let mut codes = Vec::new();
        for line in events.lines() {
            let Ok(event) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if event["event"] == "exit"
                && event["sid"]
                    .as_str()
                    .is_some_and(|sid| started.contains(sid))
            {
                codes.push(event["code"].to_string());
            }
        }
        codes
    };
    // The exact invocation terminated (successfully or not); pairing the
    // terminal `exit` with the launch `sid` avoids both pre-start and
    // mid-rebase false positives from the merge-count poll.
    let terminated = |events: &str| !exit_codes(events).is_empty();
    let succeeded = |events: &str| exit_codes(events).iter().any(|code| code == "0");
    wait_for_repository(|| {
        std::fs::read_to_string(&trace)
            .map(|events| terminated(&events))
            .unwrap_or(false)
    });
    let events = std::fs::read_to_string(&trace).unwrap_or_default();
    let tail: Vec<_> = events.lines().rev().take(20).collect();
    assert!(
        succeeded(&events),
        "the exact --rebase-merges invocation did not succeed (exits {:?}): {}",
        exit_codes(&events),
        tail.join("\n")
    );
    assert_eq!(
        git(
            tmp.path(),
            &["rev-list", "--count", "--merges", &format!("{base}..HEAD")]
        )
        .trim(),
        "1",
        "final one-merge graph missing after successful rebase; exits {:?}:\n{}",
        exit_codes(&events),
        tail.join("\n")
    );
    assert_eq!(
        git(tmp.path(), &["symbolic-ref", "HEAD"]).trim(),
        "refs/heads/main",
        "branch not restored after successful rebase: {}",
        git(tmp.path(), &["symbolic-ref", "HEAD"])
    );
    assert!(
        !tmp.path().join(".git/rebase-merge").exists()
            && !tmp.path().join(".git/rebase-apply").exists(),
        "rebase state remains after successful rebase"
    );
    server.shutdown_and_exit();
    assert!(server.finish(std::time::Duration::from_secs(10)).success());

    assert!(
        succeeded(&events),
        "--rebase-merges never reached git rebase: {}",
        tail.join("\n")
    );
}

#[test]
fn prepared_flags_keep_message_edit_refusal_and_conflict_abort_routing() {
    magit_lsp_test_support::cargo_server_binary!();
    let flags = vec!["--signoff".to_string()];

    // Message editing stays refused before any launch, with the repository untouched.
    let (dir, repo, base) = repo();
    let baseline = state(dir.path());
    let mut plan = PreparedRebase::prepare(&repo, &base, &flags).unwrap();
    let chosen = plan.entries()[1].oid.clone();
    plan.set_action(&chosen, TodoAction::Reword).unwrap();
    plan.validate_launch(&repo).unwrap();
    let error = plan
        .launch_outcome(&repo, server_binary().as_path(), &[])
        .unwrap_err();
    assert!(error.to_string().contains("managed commit-message editor"));
    assert_eq!(state(dir.path()), baseline);

    // A conflicted launch still pauses for the existing abort path.
    let (dir, repo, _base, plan) = conflicting_plan_with(&flags);
    let baseline = state(dir.path());
    assert!(plan.launch(&repo, server_binary().as_path()).is_err());
    assert!(repo.rebase_state().unwrap().unwrap().conflicted);
    repo.rebase_abort().unwrap();
    assert_eq!(state(dir.path()), baseline);
    assert_eq!(repo.rebase_state().unwrap(), None);
}

#[test]
fn unsafe_rebase_menu_flags_warn_and_leave_the_repository_untouched() {
    for (key, flag) in [("p", "--preserve-merges"), ("A", "--autosquash")] {
        let (dir, _repo, _base) = repo();
        let before = state(dir.path());
        let mut test = TestSession::new(dir.path().to_string_lossy(), Profile::Standard);
        test.open_status_view(STATUS_VIEWPORT);
        test.press("r");
        if test
            .text()
            .iter()
            .any(|line| line.contains("arguments hidden"))
        {
            test.press("-");
        }
        test.press("-");
        test.press(key);
        let refused = test.press("i");
        let texts = common::message_texts(&refused.effects);
        assert!(
            texts.iter().any(|text| text.contains(flag)),
            "{key} did not warn naming {flag}: {texts:?}"
        );
        assert!(
            !matches!(
                test.session.views().get(test.view_id()).unwrap().kind(),
                magit_lsp::view::ViewKind::Log
            ),
            "{key} opened a base selection"
        );
        assert!(
            refused
                .effects
                .iter()
                .all(|effect| !matches!(effect, magit_lsp::protocol::Effect::PushView { .. })),
            "{key} launched something: {:?}",
            refused.effects
        );
        assert_eq!(state(dir.path()), before, "{key} touched the repository");
    }

    // The --exec option value is refused the same way.
    let (dir, _repo, _base) = repo();
    let before = state(dir.path());
    let mut test = TestSession::new(dir.path().to_string_lossy(), Profile::Standard);
    test.open_status_view(STATUS_VIEWPORT);
    test.press("r");
    if test
        .text()
        .iter()
        .any(|line| line.contains("arguments hidden"))
    {
        test.press("-");
    }
    test.ui().reply_text(Some("echo hi".to_string()));
    test.press("=");
    test.press_ui("x");
    let refused = test.press("i");
    let texts = common::message_texts(&refused.effects);
    assert!(
        texts.iter().any(|text| text.contains("--exec")),
        "the exec option did not warn naming --exec: {texts:?}"
    );
    assert_eq!(state(dir.path()), before, "--exec touched the repository");
}

/// The exact prepared entries as `(action, oid, subject)` tuples.
fn intended(plan: &PreparedRebase) -> Vec<(TodoAction, String, String)> {
    plan.entries()
        .iter()
        .map(|entry| (entry.action, entry.oid.clone(), entry.subject.clone()))
        .collect()
}

#[cfg(unix)]
#[test]
fn prepared_reword_edits_through_registered_message_bridge_and_cancel_restores_state() {
    magit_lsp_test_support::cargo_server_binary!();
    use magit_lsp::editor::{registry, start_listener, Reply};
    use magit_lsp::protocol::{DraftFinishReason, Effect};
    use std::sync::{mpsc, Arc};
    use std::time::Duration;

    let (effects_tx, effects_rx) = mpsc::channel();
    let socket = start_listener(
        Arc::new(move |effects| {
            let _ = effects_tx.send(effects);
        }),
        Arc::new(|_| None),
    )
    .expect("editor bridge listener");

    // A confirmed reword message reaches Git through a registered scope draft.
    let (dir, first_repo, base) = repo();
    let mut plan = PreparedRebase::prepare(&first_repo, &base, &[]).unwrap();
    let chosen = plan.entries()[1].oid.clone();
    plan.set_action(&chosen, TodoAction::Reword).unwrap();
    let intended_entries = intended(&plan);
    let operation = magit_lsp::git::RepositoryOperation::PreparedRebase(Box::new(plan.clone()));
    let owner = "prepared-reword-confirm";
    let scope = Arc::new(
        registry()
            .scope(dir.path().to_str().unwrap(), owner)
            .unwrap(),
    );
    let worker_scope = scope.clone();
    let repo_path = dir.path().to_string_lossy().into_owned();
    let worker = std::thread::spawn(move || {
        magit_lsp::editor::execute_operation_scoped(
            &repo_path,
            "",
            socket,
            &operation,
            &server_binary(),
            Some(&worker_scope),
        )
        .unwrap()
    });
    let effects = effects_rx.recv_timeout(Duration::from_secs(20)).unwrap();
    let (run, uri) = effects
        .into_iter()
        .find_map(|effect| match effect {
            Effect::EditDocument { run_id, uri, .. } => Some((run_id, uri)),
            _ => None,
        })
        .expect("prepared reword message edit");
    registry()
        .apply(owner, &run, &uri, |draft, context| {
            let text = draft.live().unwrap().text().to_string();
            draft.did_open(context, 1, text.as_bytes())?;
            draft.did_change(context, 2, b"rewritten subject\n")?;
            // Stale versions and rejected acknowledgements keep the live text.
            assert!(draft.did_change(context, 2, b"stale\n").is_err());
            assert!(draft
                .finish(context, 1, DraftFinishReason::Confirm)
                .is_err());
            assert_eq!(draft.live().unwrap().text(), "rewritten subject\n");
            // Detached transport retains the same text and ownership.
            draft.did_close(context)?;
            assert_eq!(draft.live().unwrap().text(), "rewritten subject\n");
            draft.did_open(context, 2, b"rewritten subject\n")?;
            draft.finish(context, 2, DraftFinishReason::Confirm)?;
            Ok(())
        })
        .unwrap();
    match worker.join().unwrap() {
        magit_lsp::git::RepositoryOperationOutcome::PreparedRebase(Ok(())) => {}
        outcome => panic!("unexpected prepared reword outcome: {outcome:?}"),
    }
    assert_eq!(intended(&plan), intended_entries, "plan entries changed");
    assert_eq!(
        git(
            dir.path(),
            &["log", "--format=%s", "--reverse", &format!("{base}..HEAD")]
        ),
        "one\nrewritten subject\nthree\n"
    );
    assert_eq!(git(dir.path(), &["show", "HEAD~1:file"]), "two\n");
    drop(scope);

    // Cancelling the correlated draft leaves the intended plan intact, and the
    // paused rebase aborts back to the captured repository state.
    let (dir, second_repo, base) = repo();
    let mut plan = PreparedRebase::prepare(&second_repo, &base, &[]).unwrap();
    let chosen = plan.entries()[1].oid.clone();
    plan.set_action(&chosen, TodoAction::Reword).unwrap();
    let intended_entries = intended(&plan);
    let baseline = state(dir.path());
    let operation = magit_lsp::git::RepositoryOperation::PreparedRebase(Box::new(plan.clone()));
    let owner = "prepared-reword-cancel";
    let scope = Arc::new(
        registry()
            .scope(dir.path().to_str().unwrap(), owner)
            .unwrap(),
    );
    let worker_scope = scope.clone();
    let repo_path = dir.path().to_string_lossy().into_owned();
    let worker = std::thread::spawn(move || {
        magit_lsp::editor::execute_operation_scoped(
            &repo_path,
            "",
            socket,
            &operation,
            &server_binary(),
            Some(&worker_scope),
        )
        .unwrap()
    });
    let effects = effects_rx.recv_timeout(Duration::from_secs(20)).unwrap();
    let run = effects
        .into_iter()
        .find_map(|effect| match effect {
            Effect::EditDocument { run_id, .. } => Some(run_id),
            _ => None,
        })
        .expect("prepared reword cancel edit");
    assert!(
        registry().resolve(&run, Reply::Abort),
        "the correlated draft abort resolved the run"
    );
    match worker.join().unwrap() {
        magit_lsp::git::RepositoryOperationOutcome::PreparedRebase(Err(_)) => {}
        outcome => panic!("unexpected cancelled prepared reword outcome: {outcome:?}"),
    }
    assert_eq!(intended(&plan), intended_entries, "cancelled plan changed");
    if second_repo.rebase_state().unwrap().is_some() {
        second_repo.rebase_abort().unwrap();
    }
    assert_eq!(state(dir.path()), baseline);
    assert_eq!(second_repo.rebase_state().unwrap(), None);
}
