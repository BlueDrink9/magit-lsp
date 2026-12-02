//! The parity table generator (R-2.8): coverage and statuses. The CLI output
//! is compared against the generators directly.

use magit_lsp::commands::{registry, CommandStatus, Scope};
use magit_lsp::menu::MenuStatus;
use magit_lsp::menus::{self, ItemDef};
use magit_lsp::parity;
use magit_lsp::status_view::StatusView;
use magit_lsp::tree::NodeKind;
use magit_lsp::view::{Ctx, View, Viewport};
use magit_lsp_test_support as common;
use std::path::PathBuf;
use std::process::Command;

/// The Magit menu prefix §5 puts in front of each action key.
fn magit_prefix(menu: &str) -> &'static str {
    match menu {
        "commit" => "c",
        "branch" => "b",
        "fetch" => "f",
        "pull" => "F",
        "push" => "P",
        "merge" => "m",
        "rebase" => "r",
        "stash" => "z",
        "tag" => "t",
        "reset" => "X",
        "cherry-pick" => "A",
        "revert" => "V",
        "bisect" => "B",
        "remote" => "M",
        "submodule" => "o",
        "worktree" => "Z",
        "ignore" => "i",
        "log" => "l",
        "diff" => "d",
        "patch-apply" => "w",
        "patch-create" => "W",
        _ => "",
    }
}

#[test]
fn every_menu_item_has_a_parity_row() {
    let mut expected = std::collections::BTreeSet::new();
    for def in menus::all() {
        for group in &def.groups {
            for item in &group.items {
                let key = match item {
                    ItemDef::Switch { key, .. } | ItemDef::Option { key, .. } => (*key).to_string(),
                    ItemDef::Action { key, .. } => match magit_prefix(def.id) {
                        "" => (*key).to_string(),
                        prefix => format!("{prefix} {key}"),
                    },
                };
                expected.insert((def.id.to_string(), key));
            }
        }
        if def.id != "dispatch" {
            expected.insert((def.id.to_string(), "?".to_string()));
        }
    }
    let actual: std::collections::BTreeSet<_> = parity::rows()
        .into_iter()
        .map(|row| (row.menu, row.magit_key))
        .collect();
    assert_eq!(actual, expected);
}

#[test]
fn every_action_matches_the_registry_and_the_menu_status() {
    let mut actions = std::collections::BTreeSet::new();
    for def in menus::all() {
        let menu = menus::build(&def);
        for group in &def.groups {
            for item in &group.items {
                let ItemDef::Action {
                    key,
                    command,
                    magit,
                    roadmap,
                    ..
                } = item
                else {
                    continue;
                };
                actions.insert(*command);
                assert!(!magit.is_empty(), "{}/{} has no Magit command", def.id, key);
                let registered = registry()
                    .get(command)
                    .unwrap_or_else(|| panic!("{command} is registered"));
                let menu_status = menu.item(key).expect("menu item").status();
                if roadmap.is_empty() {
                    assert_eq!(
                        registered.status,
                        CommandStatus::Implemented,
                        "{command} is implemented"
                    );
                    assert_eq!(menu_status, &MenuStatus::Implemented, "{command}");
                } else {
                    assert_eq!(
                        registered.status,
                        CommandStatus::Planned {
                            roadmap_id: roadmap
                        },
                        "{command}"
                    );
                    assert_eq!(
                        menu_status,
                        &MenuStatus::Planned {
                            roadmap_id: roadmap.to_string()
                        },
                        "{command}"
                    );
                }
            }
        }
    }
    // The definition walk is the only source of actions; the registry's
    // menu-action scope must be fully covered by the walk. Some menu items
    // (the `open.*` openers) are registered with their opener scope instead,
    // so compare a subset relation rather than exact equality.
    for command in registry()
        .iter()
        .filter(|command| command.scope == Scope::MenuAction)
    {
        assert!(
            actions.contains(command.id),
            "the walk covered every registered menu action: {}",
            command.id
        );
    }
}

#[test]
fn json_rows_carry_the_documented_fields() {
    let text = parity::json();
    let rows: Vec<serde_json::Value> = serde_json::from_str(&text).expect("parity JSON");
    assert_eq!(rows.len(), parity::rows().len());
    for row in &rows {
        for field in ["magit", "magitKey", "command", "status", "menu"] {
            assert!(row.get(field).is_some(), "missing {field}: {row}");
        }
    }
    assert!(text.ends_with('\n'));
}

#[test]
fn the_cli_prints_the_generated_table() {
    let output = Command::new(env!("CARGO_BIN_EXE_magit-lsp"))
        .args(["parity"])
        .output()
        .expect("run parity");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), parity::markdown());

    let output = Command::new(env!("CARGO_BIN_EXE_magit-lsp"))
        .args(["parity", "--format", "json"])
        .output()
        .expect("run parity --format json");
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout), parity::json());
}

#[test]
fn the_cargo_xtask_alias_runs_the_parity_command() {
    let config_path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(".cargo/config.toml");
    let text = std::fs::read_to_string(&config_path).expect("read .cargo/config.toml");
    let document: toml_edit::DocumentMut = text.parse().expect("parse .cargo/config.toml");
    let alias = document["alias"]["xtask"]
        .as_str()
        .expect("the xtask alias is a string");
    assert_eq!(
        alias, "run --quiet --bin magit-lsp --",
        "the alias must expand to the parity-capable binary"
    );

    // `cargo` cannot be invoked here: the parent `cargo test` holds the target
    // directory lock, so run the command the alias expands to.
    let output = Command::new(env!("CARGO_BIN_EXE_magit-lsp"))
        .arg("parity")
        .output()
        .expect("run the alias's parity command");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), parity::markdown());
}

/// UI-STATUS-STASHES: the status conformance contract (TASKS.md queue item) —
/// the stash section renders after untracked and before rebase, entries are
/// keyed by commit (never `stash@{n}` position), and a fresh view folds them.
#[test]
fn status_stash_section_conforms_to_the_queue_contract() {
    use common::{RepoFixture, TEN_LINES};
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    common::write(&tmp.path().join("stashed.txt"), "stashed\n");
    tmp.git(&["add", "stashed.txt"]);
    tmp.git(&["stash", "push", "-m", "first stash"]);
    let commit = tmp.git(&["rev-parse", "stash@{0}"]).trim().to_string();

    let mut view = StatusView::loading_with_branch(repo, "main");
    let fresh = view.acquire_fresh_state().unwrap();
    assert!(view.install_fresh_state(fresh));
    let tree = view.render(&Ctx {
        viewport: Viewport::default(),
        pending: &[],
    });
    let sections: Vec<&str> = tree
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Section)
        .map(|node| node.id.as_str())
        .collect();
    assert_eq!(
        sections,
        [
            "section:staged",
            "section:unstaged",
            "section:untracked",
            "section:stash",
            "section:unpushed",
            "section:recent",
        ]
    );
    assert!(
        tree.lines.iter().any(|line| line == "Stashes (1)"),
        "the stash header carries its count: {:?}",
        tree.lines
    );
    assert!(
        tree.nodes.iter().all(|node| !node.id.starts_with("stash/")),
        "the fresh view folds the stash entries: {:?}",
        tree.lines
    );
    assert!(
        tree.node(&format!("stash/{commit}")).is_none(),
        "a folded section exposes no entry node yet"
    );

    // Expanding the header reveals the entry under it, keyed by its commit.
    let section = tree.node("section:stash").unwrap().start_line;
    assert!(view.set_visibility(
        &tree,
        Some(section),
        magit_lsp::view::VisibilityCommand::Show { recursive: false }
    ));
    let opened = view.render(&Ctx {
        viewport: Viewport::default(),
        pending: &[],
    });
    let entry = opened
        .node(&format!("stash/{commit}"))
        .expect("stash entry keyed by its commit");
    assert_eq!(entry.section.as_deref(), Some("stash"));
    assert_eq!(
        opened.parent(&entry.id).map(|node| node.id.as_str()),
        Some("section:stash"),
        "the stash entry renders under the stash header"
    );
}

/// UI-STATUS-KEY-HINTS: the key-hint conformance contract — the status tree
/// opens with a hint line above the header covering `?`, the text-mode
/// toggle, section movement and file-scope stage/unstage; a cursor on hunk
/// content shows the hunk keys; text mode shows only the exit key; a
/// constrained width drops stage/unstage first without exceeding the
/// viewport; the disabled option renders no line at all.
#[test]
fn status_key_hints_conform_to_the_queue_contract() {
    use common::{RepoFixture, TEN_LINES};
    use magit_lsp::protocol::Cursor;
    use magit_lsp::view::StatusHint;

    let (_tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    // `open_repo` renders fully expanded, so hunk lines exist for the
    // hunk-scope probe; the deferred `loading_with_branch` opening shows
    // only closed headers and has no hunk to point at.
    let mut view = StatusView::open_repo(repo).expect("status view");

    // File scope (the no-cursor fallback): the full hint above the header.
    let tree = view.render(&Ctx {
        viewport: Viewport::default(),
        pending: &[],
    });
    assert!(
        tree.lines.len() > 1 && tree.lines[1].starts_with("Head: "),
        "the hint sits above the header: {:?}",
        tree.lines
    );
    for key in ["?", "ctrl+t", "n/p", "s stage", "u unstage"] {
        assert!(
            tree.lines[0].contains(key),
            "file-scope hint shows {key}: {:?}",
            tree.lines[0]
        );
    }
    assert_eq!(
        tree.line_nodes[0].kind,
        NodeKind::Header,
        "the hint line is server-owned structure, not text"
    );
    let full_len = tree.lines.len();

    // Hunk scope: a cursor on hunk content shows the hunk keys. Published
    // lines already carry the hint, so the probe cursor sits one past the
    // pre-hint hunk line.
    let hunk = tree
        .line_nodes
        .iter()
        .position(|line| line.kind == NodeKind::Hunk)
        .expect("a hunk line");
    view.set_hint(StatusHint {
        cursor: Some(Cursor {
            line: hunk,
            column: 0,
        }),
        text_mode: false,
        enabled: true,
    });
    let tree = view.render(&Ctx {
        viewport: Viewport::default(),
        pending: &[],
    });
    assert!(
        tree.lines[0].contains("stage hunk") && tree.lines[0].contains("unstage hunk"),
        "hunk-scope hint shows hunk keys: {:?}",
        tree.lines[0]
    );

    // Text mode shows only the exit key.
    view.set_hint(StatusHint {
        cursor: None,
        text_mode: true,
        enabled: true,
    });
    let tree = view.render(&Ctx {
        viewport: Viewport::default(),
        pending: &[],
    });
    assert_eq!(tree.lines[0], "ctrl+t exit text mode");

    // A constrained width drops stage/unstage first, never exceeding cols.
    view.set_hint(StatusHint::default());
    let tree = view.render(&Ctx {
        viewport: Viewport { cols: 40, rows: 24 },
        pending: &[],
    });
    assert!(
        tree.lines[0].chars().count() <= 40,
        "hint fits the viewport: {:?}",
        tree.lines[0]
    );
    assert!(
        !tree.lines[0].contains("stage"),
        "constrained hint drops stage/unstage: {:?}",
        tree.lines[0]
    );
    assert!(
        tree.lines[0].contains('?'),
        "constrained hint keeps dispatch: {:?}",
        tree.lines[0]
    );

    // The disabled option renders no line (no blank placeholder).
    view.set_hint(StatusHint {
        cursor: None,
        text_mode: false,
        enabled: false,
    });
    let tree = view.render(&Ctx {
        viewport: Viewport::default(),
        pending: &[],
    });
    assert!(
        tree.lines[0].starts_with("Head: "),
        "disabled hints render no line: {:?}",
        tree.lines[0]
    );
    assert_eq!(
        tree.lines.len(),
        full_len - 1,
        "disabled hints insert no placeholder"
    );
}
