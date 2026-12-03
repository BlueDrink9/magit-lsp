//! Submodule workflows: the status Modules section, the list reader, and the
//! update/synchronize/fetch/populate actions (R-8.2).

use magit_lsp_test_support as common;

use common::*;
use magit_lsp::config::Profile;
use magit_lsp::git::{GitRepo, NetworkOutcome};
use magit_lsp::protocol::{Cursor, Effect, MessageLevel, PromptValue, ViewInvokeParams};
use magit_lsp::runner;
use magit_lsp::session::{Execution, InvokeResult};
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

/// The cursor target for one module row, resolved through the server tree.
fn module_row(test: &TestSession, path: &str) -> Cursor {
    let node = test
        .tree()
        .nodes
        .iter()
        .find(|node| {
            node.section.as_deref() == Some("modules") && node.path.as_deref() == Some(path)
        })
        .unwrap_or_else(|| panic!("no module row for {path}"));
    Cursor {
        line: node.start_line,
        column: 0,
    }
}

/// The superproject HEAD and porcelain status, which actions must leave alone.
fn superproject_state(fixture: &RepoFixture) -> (String, String) {
    (
        fixture.git(&["rev-parse", "HEAD"]),
        fixture.git(&["status", "--porcelain=v2"]),
    )
}

/// Start `command` at `cursor` and answer each prompt in order, returning the
/// final result. The first step must be a prompt, so the test proves that a
/// destructive action asked before mutating.
fn invoke_answering(
    test: &mut TestSession,
    command: &str,
    cursor: Option<Cursor>,
    answers: Vec<Option<PromptValue>>,
) -> InvokeResult {
    let started = test
        .session
        .start_invoke(&ViewInvokeParams {
            view_id: test.view_id().to_string(),
            command: command.to_string(),
            version: Some(test.version()),
            cursor,
            selection: None,
            args: None,
        })
        .expect("start invoke");
    let Execution::Prompt(mut prompt) = started else {
        panic!("{command} did not prompt: {started:?}");
    };
    let mut execution = Execution::Prompt(prompt.clone());
    for answer in answers {
        execution = test
            .session
            .resume_prompt(&prompt.prompt_id, answer)
            .expect("resume prompt");
        if let Execution::Prompt(ref next) = execution {
            prompt = next.clone();
        }
    }
    match execution {
        Execution::Done(result) => result,
        other => panic!("{command} did not finish after the prompts: {other:?}"),
    }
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

#[test]
fn submodule_update_reports_clean_success_and_refreshes_status() {
    let origin_parent = tempfile::TempDir::new().expect("origin parent");
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", "base\n")])
        .build();
    let origin = origin_repo(origin_parent.path());
    add_submodule(&tmp, &origin, "vendor/lib");

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let result = test.invoke_at("submodule.update", module_row(&test, "vendor/lib"));

    assert!(
        message_texts(&result.effects).contains(&"Updated submodule vendor/lib"),
        "{:?}",
        result.effects
    );
    assert!(
        result.render.is_some(),
        "a clean update refreshes the status view"
    );
    assert_eq!(
        module_rows(&test),
        vec![("vendor/lib".to_string(), "clean".to_string())],
        "the refreshed status still lists the module"
    );
}

#[test]
fn submodule_update_and_synchronize_refuse_without_a_module_at_point() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", "base\n")])
        .build();
    let before = superproject_state(&tmp);

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    for command in ["submodule.update", "submodule.synchronize"] {
        let result = test.invoke(command);
        let (text, hint) = result
            .effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Message {
                    level: MessageLevel::Warn,
                    text,
                    hint,
                    ..
                } => Some((text, hint)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("{command} must warn: {:?}", result.effects));
        assert_eq!(text, "No submodule at point.", "{command}");
        assert!(
            hint.as_deref()
                .is_some_and(|hint| hint.contains("Modules section")),
            "{command} hint: {hint:?}"
        );
    }
    assert_eq!(
        superproject_state(&tmp),
        before,
        "a refusal must leave the worktree state unchanged"
    );
}

#[test]
fn submodule_boundaries_refuse_an_option_like_path_before_mutating() {
    let origin_parent = tempfile::TempDir::new().expect("origin parent");
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", "base\n")])
        .build();
    let origin = origin_repo(origin_parent.path());
    add_submodule(&tmp, &origin, "vendor/lib");
    let before = superproject_state(&tmp);
    let repo = GitRepo::open(tmp.path()).expect("open repository");

    for outcome in [
        repo.submodule_update("--init", &[])
            .expect("update outcome"),
        repo.submodule_sync("--recursive", &[])
            .expect("sync outcome"),
    ] {
        match outcome {
            NetworkOutcome::Refused(user) => {
                assert!(
                    user.summary.contains("cannot begin with '-'"),
                    "{}",
                    user.summary
                );
                assert!(
                    user.hint.is_some(),
                    "an option-like refusal carries a hint: {user:?}"
                );
            }
            other => panic!("expected a refusal, got {other:?}"),
        }
    }
    assert_eq!(
        superproject_state(&tmp),
        before,
        "a boundary refusal must not touch the worktree"
    );
}

#[test]
fn conflicted_update_reports_the_conflict_summary_and_refreshes_the_conflict() {
    let origin_parent = tempfile::TempDir::new().expect("origin parent");
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", "base\n")])
        .build();
    let origin = origin_repo(origin_parent.path());
    add_submodule(&tmp, &origin, "vendor/lib");

    tmp.git(&["checkout", "-b", "topic"]);
    common::write(&tmp.path().join("f.txt"), "topic\n");
    tmp.git(&["commit", "-qam", "topic"]);
    tmp.git(&["checkout", "main"]);
    common::write(&tmp.path().join("f.txt"), "main\n");
    tmp.git(&["commit", "-qam", "main"]);
    tmp.git(&["checkout", "topic"]);
    let merge = std::process::Command::new("git")
        .args(["merge", "main"])
        .current_dir(tmp.path())
        .output()
        .expect("run git merge");
    assert!(
        !merge.status.success(),
        "the fixture must stop with a merge conflict"
    );

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    assert!(
        test.text().iter().any(|line| line == "Merge (conflicted)"),
        "the fixture starts conflicted: {:?}",
        test.text()
    );

    let result = test.invoke_at("submodule.update", module_row(&test, "vendor/lib"));
    assert_eq!(
        message_texts(&result.effects),
        vec!["The operation stopped because of conflicts.".to_string()]
    );
    let hint = result.effects.iter().find_map(|effect| match effect {
        Effect::Message { hint, .. } => hint.clone(),
        _ => None,
    });
    assert_eq!(
        hint.as_deref(),
        Some("Resolve the conflicts, then continue the operation."),
        "{:?}",
        result.effects
    );
    assert!(
        result.render.is_some(),
        "a conflicted result refreshes the status view"
    );
    assert!(
        test.text().iter().any(|line| line == "Merge (conflicted)"),
        "the refreshed status still shows the conflict: {:?}",
        test.text()
    );
}

#[test]
fn fetch_and_populate_forward_menu_switches_as_git_arguments() {
    let origin_parent = tempfile::TempDir::new().expect("origin parent");
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", "base\n")])
        .build();
    let origin = origin_repo(origin_parent.path());
    add_submodule(&tmp, &origin, "vendor/lib");
    let before = superproject_state(&tmp);
    let cwd = tmp.path().display().to_string();

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    test.invoke_args(
        "submodule.fetch",
        serde_json::json!({"switches": ["-r"], "options": {}}),
    );
    test.invoke_at_args(
        "submodule.populate",
        Some(module_row(&test, "vendor/lib")),
        serde_json::json!({"switches": ["-r"], "options": {}}),
    );

    for expected in [
        vec![
            "submodule".to_string(),
            "foreach".to_string(),
            "--recursive".to_string(),
            "git".to_string(),
            "fetch".to_string(),
        ],
        vec![
            "submodule".to_string(),
            "update".to_string(),
            "--init".to_string(),
            "--recursive".to_string(),
            "--".to_string(),
            "vendor/lib".to_string(),
        ],
    ] {
        let recorded = runner::global_log()
            .iter()
            .into_iter()
            .rev()
            .find(|record| record.cwd == cwd && record.args == expected);
        assert!(
            recorded.is_some(),
            "the menu switch must reach Git's argv: {expected:?}"
        );
    }
    assert_eq!(
        superproject_state(&tmp),
        before,
        "fetch and populate must leave unrelated superproject state alone"
    );
}

#[test]
fn submodule_add_refuses_an_invalid_url_or_path_before_mutating() {
    let origin_parent = tempfile::TempDir::new().expect("origin parent");
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", "base\n")])
        .build();
    let origin = origin_repo(origin_parent.path());
    let origin = origin.to_str().expect("origin path").to_string();
    let before = superproject_state(&tmp);

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    for (path, url) in [
        ("--escape".to_string(), origin.clone()),
        ("vendor/bad".to_string(), "--upload-pack".to_string()),
    ] {
        test.ui()
            .reply_text(Some(path.clone()))
            .reply_text(Some(url.clone()));
        let result = test.invoke_ui("submodule.add");
        let (text, hint) = result
            .effects
            .iter()
            .find_map(|effect| match effect {
                Effect::Message {
                    level: MessageLevel::Warn,
                    text,
                    hint,
                    ..
                } => Some((text, hint)),
                _ => None,
            })
            .unwrap_or_else(|| panic!("submodule.add must refuse {path:?}: {:?}", result.effects));
        assert!(
            text.contains("cannot begin with '-'"),
            "{path:?} refusal summary: {text}"
        );
        assert!(hint.is_some(), "refusal carries a hint: {hint:?}");
        assert!(
            module_rows(&test).is_empty(),
            "no module is registered after a refusal: {path:?}"
        );
        assert!(
            !tmp.path().join(".gitmodules").exists(),
            "a refusal must not write .gitmodules: {path:?}"
        );
        assert_eq!(
            superproject_state(&tmp),
            before,
            "a refusal must leave the worktree state unchanged: {path:?}"
        );
    }
}

#[test]
fn submodule_add_registers_the_module_and_refreshes_the_modules_section() {
    let origin_parent = tempfile::TempDir::new().expect("origin parent");
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", "base\n")])
        .build();
    let origin = origin_repo(origin_parent.path());
    let origin = origin.to_str().expect("origin path").to_string();
    // An existing clone lets `git submodule add` register the module without a
    // protected file-protocol fetch, which local-path URLs cannot use.
    tmp.git(&["clone", "-q", &origin, "vendor/lib"]);

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    test.ui()
        .reply_text(Some("vendor/lib".to_string()))
        .reply_text(Some(origin.clone()));
    let result = test.invoke_ui("submodule.add");

    assert!(
        message_texts(&result.effects).contains(&"Added submodule vendor/lib"),
        "{:?}",
        result.effects
    );
    assert!(
        result.render.is_some(),
        "a clean add refreshes the status view"
    );
    assert_eq!(
        module_rows(&test),
        vec![("vendor/lib".to_string(), "clean".to_string())],
        "the refreshed Modules section lists the new module"
    );
    assert!(
        tmp.path().join(".gitmodules").is_file(),
        "the registration is written to .gitmodules"
    );
    assert_eq!(
        tmp.git(&["config", "--get", "submodule.vendor/lib.url"]),
        format!("{origin}\n"),
        "the URL is recorded for the new module"
    );
}

#[test]
fn submodule_unpopulate_prompts_and_cancellation_preserves_the_worktree() {
    let origin_parent = tempfile::TempDir::new().expect("origin parent");
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", "base\n")])
        .build();
    let origin = origin_repo(origin_parent.path());
    add_submodule(&tmp, &origin, "vendor/lib");
    let worktree = tmp.path().join("vendor/lib");
    let before = superproject_state(&tmp);

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let cursor = module_row(&test, "vendor/lib");

    let cancelled = invoke_answering(
        &mut test,
        "submodule.unpopulate",
        Some(cursor),
        vec![Some(PromptValue::Bool(false))],
    );
    assert!(
        message_texts(&cancelled.effects)
            .iter()
            .any(|message| message.contains("cancelled")),
        "cancellation is reported: {:?}",
        cancelled.effects
    );
    assert!(
        worktree.join(".git").exists() || worktree.is_dir(),
        "cancelled unpopulate keeps the module worktree"
    );
    assert_eq!(
        module_rows(&test),
        vec![("vendor/lib".to_string(), "clean".to_string())],
        "cancelled unpopulate keeps the module row"
    );
    assert_eq!(
        superproject_state(&tmp),
        before,
        "cancelled unpopulate leaves the superproject unchanged"
    );

    let confirmed = invoke_answering(
        &mut test,
        "submodule.unpopulate",
        Some(cursor),
        vec![Some(PromptValue::Bool(true))],
    );
    assert!(
        message_texts(&confirmed.effects).contains(&"Unpopulated submodule vendor/lib"),
        "{:?}",
        confirmed.effects
    );
    assert!(
        confirmed.render.is_some(),
        "a confirmed unpopulate refreshes the status view"
    );
    assert_eq!(
        module_rows(&test),
        vec![("vendor/lib".to_string(), "uninitialized".to_string())],
        "the refreshed Modules section reports the module as uninitialized"
    );
    assert!(
        !worktree.join("lib.txt").exists(),
        "the confirmed unpopulate removes the module's files"
    );
}

#[test]
fn submodule_remove_prompts_and_cancellation_preserves_the_worktree() {
    let origin_parent = tempfile::TempDir::new().expect("origin parent");
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", "base\n")])
        .build();
    let origin = origin_repo(origin_parent.path());
    add_submodule(&tmp, &origin, "vendor/lib");
    let worktree = tmp.path().join("vendor/lib");
    let before = superproject_state(&tmp);

    let (mut test, _) = TestSession::open_status_at(&tmp, Profile::Standard, WIDE_VIEWPORT);
    test.ack();
    let cursor = module_row(&test, "vendor/lib");

    let cancelled = invoke_answering(
        &mut test,
        "submodule.remove",
        Some(cursor),
        vec![Some(PromptValue::Bool(false))],
    );
    assert!(
        message_texts(&cancelled.effects)
            .iter()
            .any(|message| message.contains("cancelled")),
        "cancellation is reported: {:?}",
        cancelled.effects
    );
    assert!(
        worktree.is_dir(),
        "cancelled removal keeps the module worktree"
    );
    assert_eq!(
        module_rows(&test),
        vec![("vendor/lib".to_string(), "clean".to_string())],
        "cancelled removal keeps the module row"
    );
    assert_eq!(
        superproject_state(&tmp),
        before,
        "cancelled removal leaves the superproject unchanged"
    );

    let confirmed = invoke_answering(
        &mut test,
        "submodule.remove",
        Some(cursor),
        vec![Some(PromptValue::Bool(true))],
    );
    assert!(
        message_texts(&confirmed.effects).contains(&"Removed submodule vendor/lib"),
        "{:?}",
        confirmed.effects
    );
    assert!(
        confirmed.render.is_some(),
        "a confirmed removal refreshes the status view"
    );
    assert!(
        module_rows(&test).is_empty(),
        "the refreshed Modules section drops the removed module: {:?}",
        module_rows(&test)
    );
    assert!(
        !worktree.exists(),
        "the confirmed removal deletes the module worktree"
    );
    assert!(
        !tmp.path().join(".gitmodules").is_file()
            || std::fs::read_to_string(tmp.path().join(".gitmodules"))
                .expect(".gitmodules")
                .trim()
                .is_empty(),
        "the removed module is gone from .gitmodules"
    );
}
