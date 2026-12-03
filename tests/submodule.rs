//! Submodule read path: the status Modules section, the list reader and the
//! `submodule.list` command (R-8.2, read-only part).

use magit_lsp_test_support as common;

use common::*;
use magit_lsp::config::Profile;
use magit_lsp::git::GitRepo;
use std::path::{Path, PathBuf};

/// Create a small origin repository to add as a submodule.
fn origin_repo(parent: &Path) -> PathBuf {
    let dir = parent.join("origin");
    std::fs::create_dir_all(&dir).expect("create origin");
    common::git(&dir, &["init", "-q"]);
    common::write(&dir.join("lib.txt"), "one\n");
    common::git(&dir, &["add", "lib.txt"]);
    common::git(&dir, &["commit", "-qm", "origin"]);
    dir
}

/// Add `origin` as a submodule at `path` and commit the registration.
fn add_submodule(fixture: &RepoFixture, origin: &Path, path: &str) {
    fixture.git(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-q",
        origin.to_str().expect("origin path"),
        path,
    ]);
    fixture.git(&["commit", "-qm", &format!("add {path}")]);
}

/// Advance the checked-out submodule past the commit the superproject records.
fn advance_submodule(fixture: &RepoFixture, path: &str) {
    let module = fixture.path().join(path);
    common::write(&module.join("lib.txt"), "two\n");
    common::git(&module, &["commit", "-qam", "advance"]);
}

fn module_rows(test: &TestSession) -> Vec<(String, String)> {
    test.tree()
        .nodes
        .iter()
        .filter(|node| node.section.as_deref() == Some("modules"))
        .filter_map(|node| Some((node.path.clone()?, node.status.clone().unwrap_or_default())))
        .collect()
}

#[test]
fn status_view_renders_a_module_row_for_each_submodule_state() {
    let origin_parent = tempfile::TempDir::new().expect("origin parent");
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", "base\n")])
        .build();
    let origin = origin_repo(origin_parent.path());
    add_submodule(&tmp, &origin, "clean-module");
    add_submodule(&tmp, &origin, "modified-module");
    add_submodule(&tmp, &origin, "uninitialized-module");
    advance_submodule(&tmp, "modified-module");
    tmp.git(&["submodule", "deinit", "-q", "-f", "uninitialized-module"]);

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let text = test.text();
    assert!(
        text.iter().any(|line| line == "Modules (3)"),
        "Modules section header: {text:?}"
    );
    for row in [
        "  clean clean-module",
        "  modified modified-module",
        "  uninitialized uninitialized-module",
    ] {
        assert!(text.iter().any(|line| line == row), "row {row:?}: {text:?}");
    }

    let section = test
        .tree()
        .node("section:modules")
        .expect("structured Modules section");
    assert_eq!(section.kind, magit_lsp::tree::NodeKind::Section);
    assert_eq!(section.section.as_deref(), Some("modules"));
    assert_eq!(section.children.len(), 3);
    assert_eq!(
        module_rows(&test),
        vec![
            ("clean-module".to_string(), "clean".to_string()),
            ("modified-module".to_string(), "modified".to_string()),
            (
                "uninitialized-module".to_string(),
                "uninitialized".to_string()
            ),
        ]
    );
}

#[test]
fn uninitialized_only_repository_still_lists_its_module() {
    let origin_parent = tempfile::TempDir::new().expect("origin parent");
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", "base\n")])
        .build();
    let origin = origin_repo(origin_parent.path());
    add_submodule(&tmp, &origin, "vendor/lib");
    tmp.git(&["submodule", "deinit", "-q", "-f", "vendor/lib"]);

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let text = test.text();
    assert!(
        text.iter().any(|line| line == "Modules (1)"),
        "Modules section header: {text:?}"
    );
    assert!(
        text.iter().any(|line| line == "  uninitialized vendor/lib"),
        "uninitialized row: {text:?}"
    );
}

#[test]
fn repository_without_submodules_renders_no_modules_section() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", "base\n")])
        .build();

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let text = test.text();
    assert!(
        text.iter().any(|line| line == "Working tree clean"),
        "ordinary status still renders: {text:?}"
    );
    assert!(
        text.iter().all(|line| !line.starts_with("Modules")),
        "no empty Modules section: {text:?}"
    );
    assert!(test.tree().node("section:modules").is_none());
}

#[test]
fn submodule_list_returns_structured_entries_for_a_populated_repository() {
    let origin_parent = tempfile::TempDir::new().expect("origin parent");
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", "base\n")])
        .build();
    let origin = origin_repo(origin_parent.path());
    add_submodule(&tmp, &origin, "vendor/lib");

    let entries = GitRepo::open(tmp.path())
        .expect("open repository")
        .submodule_list()
        .expect("list submodules");
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].path, "vendor/lib");
    assert_eq!(entries[0].state.as_str(), "clean");
    assert!(entries[0]
        .head
        .as_deref()
        .is_some_and(|head| head.len() == 40));

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let result = test.invoke("submodule.list");
    assert!(
        result.render.is_some(),
        "the command re-renders the status view"
    );
    assert!(message_texts(&result.effects).is_empty());
    assert_eq!(
        module_rows(&test),
        vec![("vendor/lib".to_string(), "clean".to_string())]
    );
}

#[test]
fn submodule_list_reports_a_message_when_no_submodules_exist() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", "base\n")])
        .build();

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let result = test.invoke("submodule.list");
    let messages = message_texts(&result.effects);
    assert!(
        messages
            .iter()
            .any(|message| message.contains("No submodules")),
        "message, not error: {messages:?}"
    );
    assert!(module_rows(&test).is_empty());
}

#[test]
fn read_path_leaves_head_index_and_worktree_unchanged() {
    let origin_parent = tempfile::TempDir::new().expect("origin parent");
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", "base\n")])
        .build();
    let origin = origin_repo(origin_parent.path());
    add_submodule(&tmp, &origin, "vendor/lib");

    let index_path = tmp.path().join(".git/index");
    let before_head = tmp.git(&["rev-parse", "HEAD"]);
    let before_index = std::fs::read(&index_path).expect("index bytes");
    let before_status = tmp.git(&["status", "--porcelain=v2", "-z", "--branch"]);

    let repo = GitRepo::open(tmp.path()).expect("open repository");
    repo.submodule_list().expect("list submodules");
    repo.submodule_status("vendor/lib")
        .expect("read one submodule")
        .expect("configured module");
    repo.status_listing().expect("status listing");
    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();

    assert_eq!(tmp.git(&["rev-parse", "HEAD"]), before_head);
    assert_eq!(
        std::fs::read(&index_path).expect("index bytes after"),
        before_index,
        "index bytes are untouched"
    );
    assert_eq!(
        tmp.git(&["status", "--porcelain=v2", "-z", "--branch"]),
        before_status,
        "worktree state is untouched"
    );
}
