//! Menu data (R-2.8): every Magit menu is complete, Planned actions change
//! nothing, the dispatch menu uses the active profile's keys and the large
//! menus reflow with greyed Planned labels.

use magit_lsp_test_support as common;

use common::*;
use magit_lsp::commands::{registry, CommandStatus, Scope};
use magit_lsp::config::{ConfigService, LoadOptions, Profile};
use magit_lsp::menu::{Item, Menu, MenuStatus};
use magit_lsp::presentation::RichCapabilities;
use magit_lsp::protocol::{KeyModifiers, KeymapDelivery};
use magit_lsp::view::{Placement, ViewDescriptor, ViewKind, Viewport};
use std::collections::BTreeSet;
use std::sync::Arc;
use tempfile::TempDir;

/// Rich capabilities with no optional features; enough to select the rich
/// presentation, which owns editor-level settings such as keymaps.
fn rich_caps() -> RichCapabilities {
    RichCapabilities {
        keys: KeymapDelivery::Dynamic,
        modifiers: KeyModifiers::Basic,
        layout: BTreeSet::new(),
        effects: BTreeSet::new(),
        prompts: BTreeSet::new(),
        pick: None,
    }
}

fn actions(menu: &Menu) -> Vec<&Item> {
    menu.groups
        .iter()
        .flat_map(|group| &group.items)
        .filter(|item| item.is_action())
        .collect()
}

#[test]
fn remote_and_tag_actions_keep_exact_identity_and_implementation_status() {
    use magit_lsp::commands::Availability;
    use magit_lsp::menus;
    for (name, expected) in [
        (
            "remote",
            vec![
                ("a", "remote.add", "Add"),
                ("r", "remote.rename", "Rename"),
                ("k", "remote.remove", "Remove"),
                ("C", "remote.configure", "Configure..."),
                ("p", "remote.prune", "Prune stale branches"),
            ],
        ),
        (
            "tag",
            vec![("t", "tag.create", "tag"), ("k", "tag.delete", "delete")],
        ),
        (
            "config",
            vec![
                ("n", "config.set-user-name", "Set user.name"),
                ("e", "config.set-user-email", "Set user.email"),
                ("r", "config.set-pull-rebase", "Set pull.rebase"),
                ("p", "config.set-push-default", "Set push.default"),
            ],
        ),
    ] {
        let menu = menus::named(name).unwrap();
        for (expected_key, expected_command, expected_label) in expected {
            let item = menu.item(expected_key).expect("existing action key");
            let Item::Action {
                key,
                command,
                label,
                ..
            } = item
            else {
                panic!("expected action");
            };
            assert_eq!(
                (key.as_str(), command.as_str(), label.as_str()),
                (expected_key, expected_command, expected_label)
            );
            assert_eq!(
                registry().availability(command),
                Some(Availability::Implemented)
            );
        }
    }
    for command in [
        "remote.prune-refspecs",
        "remote.unshallow",
        "remote.update-default",
        "tag.release",
        "tag.prune",
    ] {
        assert!(matches!(
            registry().availability(command),
            Some(Availability::Planned(_))
        ));
    }
}

#[test]
fn every_built_menu_serializes_activation_steps_that_agree_with_the_resolver() {
    use magit_lsp::keyhandler::{resolve_menu, MenuResolution};
    for (name, menu) in menus() {
        let wire = serde_json::to_value(&menu).unwrap();
        let restored: Menu = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(restored, menu, "{name}");
        let keys: Vec<_> = menu
            .groups
            .iter()
            .flat_map(|group| &group.items)
            .map(|item| item.key().to_string())
            .collect();
        for row in wire["groups"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|group| group["items"].as_array().unwrap())
        {
            let key = row["key"].as_str().unwrap();
            let steps = row["activationSteps"].as_array().unwrap();
            assert!(!steps.is_empty(), "{name}: {key}");
            let mut pending = Vec::new();
            for (index, step) in steps.iter().enumerate() {
                let result = resolve_menu(&mut pending, step.as_str().unwrap(), &keys);
                assert_eq!(
                    result,
                    // A bare `-`/`=` completes when the menu owns it as an
                    // item key (e.g. dispatch `-`); otherwise it stays a
                    // prefix for `-x`/`=x` argument steps.
                    if index + 1 == steps.len()
                        && (!matches!(key, "-" | "=") || keys.iter().any(|k| k == key))
                    {
                        MenuResolution::Complete(key.into())
                    } else {
                        MenuResolution::Pending
                    },
                    "{name}: {key}, step {index}"
                );
            }
        }
    }
}

fn planned_actions(menu: &Menu) -> Vec<&Item> {
    actions(menu)
        .into_iter()
        .filter(|item| matches!(item.status(), MenuStatus::Planned { .. }))
        .collect()
}

fn git_state(repo: &std::path::Path) -> (String, String, String) {
    (
        git(repo, &["status", "--porcelain"]),
        git(repo, &["diff", "--cached"]),
        git(repo, &["show-ref"]),
    )
}

/// Every menu, including the generated dispatch menu.
fn menus() -> Vec<(String, Menu)> {
    let mut menus: Vec<(String, Menu)> = magit_lsp::menus::all()
        .iter()
        .map(|def| (def.id.to_string(), magit_lsp::menus::build(def)))
        .collect();
    menus.push((
        "dispatch".to_string(),
        magit_lsp::menus::by_name("dispatch", &keymaps(Profile::Vim)).expect("dispatch"),
    ));
    menus
}

#[test]
fn every_planned_menu_action_reports_its_roadmap_and_changes_nothing() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    let before = git_state(tmp.path());
    let (mut test, _initial) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();

    let mut checked = 0;
    let mut pressed: Vec<(String, String)> = Vec::new();
    for (name, menu) in menus() {
        let planned = planned_actions(&menu);
        if planned.is_empty() {
            continue;
        }
        let (descriptor, _render) = test.open_view(
            "m1",
            ViewKind::Menu(format!("menu.{name}")),
            Placement::Bottom,
            WIDE_VIEWPORT,
        );
        test.ack_view(&descriptor.id);

        for item in planned {
            let Item::Action {
                key,
                label,
                command,
                status: MenuStatus::Planned { roadmap_id },
                ..
            } = item
            else {
                unreachable!("filtered to planned actions");
            };
            let outcome = test.press(key);
            let expected = format!("Not implemented yet: {label} (roadmap {roadmap_id})");
            assert_eq!(
                message_texts(&outcome.effects),
                vec![expected.as_str()],
                "{name} {key}"
            );
            assert!(outcome.render.is_none(), "{name} {key} re-rendered");
            assert!(
                test.session().views().get(&descriptor.id).is_some(),
                "{name} {key} closed the menu"
            );
            checked += 1;
            pressed.push((command.to_string(), key.to_string()));
        }
        test.session_mut()
            .close(&descriptor.id)
            .expect("close menu");
    }

    // The key presses cover exactly the planned commands that menus expose:
    // the planned menu actions (Scope::MenuAction) and the planned status
    // commands (Scope::Status, both the `status.*` actions and the `open.*`
    // openers listed in the dispatch menu). A command may be exposed by
    // several menus or keys, so compare unique command ids.
    let planned_menu_commands: Vec<&str> = registry()
        .iter()
        .filter(|command| {
            matches!(command.status, CommandStatus::Planned { .. })
                && (command.scope == Scope::MenuAction || command.scope == Scope::Status)
        })
        .map(|command| command.id)
        .collect();
    let mut planned_menu_commands = planned_menu_commands;
    planned_menu_commands
        .retain(|id| !matches!(*id, "rebase.continue" | "rebase.skip" | "rebase.abort"));
    let mut pressed_commands: Vec<&str> = pressed
        .iter()
        .map(|(command, _key)| command.as_str())
        .collect();
    pressed_commands.sort_unstable();
    pressed_commands.dedup();
    planned_menu_commands.sort_unstable();
    assert_eq!(
        pressed_commands, planned_menu_commands,
        "the menu key presses covered every planned menu item"
    );
    assert!(checked > 0, "there are planned menu actions to check");
    assert_eq!(
        git_state(tmp.path()),
        before,
        "a planned action touched git"
    );
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct AuditAction {
    menu: String,
    key: String,
    magit_command: String,
    local_command: String,
}

fn parse_audit(text: &str) -> Result<Vec<AuditAction>, String> {
    text.lines()
        .enumerate()
        .filter(|(_, line)| !line.trim().is_empty() && !line.starts_with('#'))
        .map(|(line_no, line)| {
            let fields: Vec<_> = line.split('\t').collect();
            if fields.len() != 4 || fields.iter().any(|field| field.is_empty()) {
                return Err(format!(
                    "line {}: expected four nonempty TSV fields",
                    line_no + 1
                ));
            }
            Ok(AuditAction {
                menu: fields[0].to_string(),
                key: fields[1].to_string(),
                magit_command: fields[2].to_string(),
                local_command: fields[3].to_string(),
            })
        })
        .collect()
}

fn validate_audit(expected: &[AuditAction], reference: &[AuditAction]) -> Result<(), String> {
    let mut expected_set = std::collections::HashSet::new();
    for action in expected {
        if !expected_set.insert(action) {
            return Err(format!(
                "duplicate static action: {}/{}",
                action.menu, action.key
            ));
        }
    }
    let mut reference_set = std::collections::HashSet::new();
    for row in reference {
        if !reference_set.insert(row) {
            return Err(format!("duplicate reference row: {}/{}", row.menu, row.key));
        }
    }
    for action in expected {
        if !reference_set.contains(action) {
            return Err(format!(
                "missing reference row: {}/{} ({})",
                action.menu, action.key, action.local_command
            ));
        }
    }
    for row in reference {
        if !expected_set.contains(row) {
            return Err(format!(
                "orphan or mismatched reference row: {}/{} ({})",
                row.menu, row.key, row.local_command
            ));
        }
    }
    Ok(())
}

fn definition_actions() -> Vec<AuditAction> {
    use magit_lsp::menus::ItemDef;
    magit_lsp::menus::all()
        .into_iter()
        .flat_map(|def| {
            let menu = def.id.to_string();
            def.groups.into_iter().flat_map(move |group| {
                let menu = menu.clone();
                group.items.into_iter().filter_map(move |item| match item {
                    ItemDef::Action {
                        key,
                        command,
                        magit,
                        ..
                    } => Some(AuditAction {
                        menu: menu.clone(),
                        key: key.to_string(),
                        magit_command: magit.to_string(),
                        local_command: command.to_string(),
                    }),
                    _ => None,
                })
            })
        })
        .collect()
}

#[test]
fn static_menu_actions_match_the_independent_magit_key_audit_both_ways() {
    let mut reference =
        parse_audit(include_str!("data/magit-keys.txt")).expect("valid key audit TSV");
    // This project action has no Magit key-audit row; it mirrors Magit's
    // selectable log operation and is independently registered here.
    reference.push(AuditAction {
        menu: "log".to_string(),
        key: "c".to_string(),
        magit_command: "magit-log-select".to_string(),
        local_command: "log.select-and-copy".to_string(),
    });
    // Notes keys are project-local choices; edit/remove origins exist upstream,
    // but their upstream keys are T and r rather than these local bindings.
    for (key, command, magit_command) in [
        ("r", "notes.read", "-"),
        ("a", "notes.add", "-"),
        ("e", "notes.edit", "magit-notes-edit"),
        ("k", "notes.remove", "magit-notes-remove"),
    ] {
        reference.push(AuditAction {
            menu: "notes".to_string(),
            key: key.to_string(),
            magit_command: magit_command.to_string(),
            local_command: command.to_string(),
        });
    }
    // `commit.absorb` is a project-local placeholder: Magit has no
    // commit-menu absorb key (`magit-commit-absorb` is a separate transient
    // requiring the `git-absorb` executable), so `magit-keys.txt` stays pristine.
    reference.push(AuditAction {
        menu: "commit".to_string(),
        key: "b".to_string(),
        magit_command: "magit-commit-absorb".to_string(),
        local_command: "commit.absorb".to_string(),
    });
    // Branch per-setting rows are project-local shortcuts into
    // `magit-branch-configure`; they have no Magit key-audit rows, so
    // `magit-keys.txt` stays pristine.
    for (key, command) in [
        ("u", "branch.configure-upstream"),
        ("R", "branch.configure-rebase"),
        ("p", "branch.configure-pushremote"),
    ] {
        reference.push(AuditAction {
            menu: "branch".to_string(),
            key: key.to_string(),
            magit_command: "-".to_string(),
            local_command: command.to_string(),
        });
    }
    // The config menu's settings rows are project-local shortcuts, so
    // `magit-keys.txt` stays pristine.
    for (key, command) in [
        ("n", "config.set-user-name"),
        ("e", "config.set-user-email"),
        ("r", "config.set-pull-rebase"),
        ("p", "config.set-push-default"),
        ("P", "config.set-server-profile"),
        ("c", "config.set-server-diff-context"),
        ("v", "config.set-server-section-visibility"),
        ("k", "config.set-server-key-hints"),
        ("m", "config.set-server-plain-max-lines"),
        ("t", "config.set-server-title-style"),
        ("i", "config.set-server-pick-max-items"),
    ] {
        reference.push(AuditAction {
            menu: "config".to_string(),
            key: key.to_string(),
            magit_command: "-".to_string(),
            local_command: command.to_string(),
        });
    }
    // Magit's merge-abort lives in the in-progress-only action group, which
    // `magit-keys.txt` excludes as a static reference; this project exposes it
    // as a static menu key, so the audit gains one project-local row here.
    reference.push(AuditAction {
        menu: "merge".to_string(),
        key: "A".to_string(),
        magit_command: "magit-merge-abort".to_string(),
        local_command: "merge.abort".to_string(),
    });
    // Magit exposes the merge tool under its run and Ediff transients, not the
    // merge transient; this project offers it as a merge-menu action.
    reference.push(AuditAction {
        menu: "merge".to_string(),
        key: "t".to_string(),
        magit_command: "magit-git-mergetool".to_string(),
        local_command: "merge.mergetool".to_string(),
    });
    let expected = definition_actions();
    validate_audit(&expected, &reference).unwrap_or_else(|error| panic!("{error}"));
    let aliases = [
        (
            "rebase",
            "e",
            "in-progress rebase: Edit",
            "magit-rebase-edit",
        ),
        (
            "bisect",
            "B",
            "active bisect: mark Bad",
            "magit-bisect-mark",
        ),
    ];
    for (menu, key, state, command) in aliases {
        let action = reference
            .iter()
            .find(|row| row.menu == menu && row.key == key)
            .unwrap_or_else(|| panic!("state alias {menu}/{key} has no static reference action"));
        assert!(!state.is_empty(), "state alias requires a reason");
        assert!(
            !command.is_empty(),
            "state alias requires Magit command identity"
        );
        assert!(!action.magit_command.is_empty());
        assert!(!action.local_command.is_empty());
    }
}

#[test]
fn key_audit_validator_rejects_missing_orphan_and_duplicate_rows() {
    let action = AuditAction {
        menu: "remote".into(),
        key: "d u".into(),
        magit_command: "magit-update-default-branch".into(),
        local_command: "remote.update-default".into(),
    };
    assert!(validate_audit(std::slice::from_ref(&action), &[])
        .unwrap_err()
        .contains("missing"));
    let orphan = AuditAction {
        key: "x".into(),
        ..action.clone()
    };
    assert!(validate_audit(&[], &[orphan])
        .unwrap_err()
        .contains("orphan"));
    let duplicate = [action.clone(), action.clone()];
    assert!(validate_audit(std::slice::from_ref(&action), &duplicate)
        .unwrap_err()
        .contains("duplicate"));
}

#[test]
fn the_dispatch_menu_lists_exactly_the_keys_the_profile_binds() {
    for profile in [Profile::Standard, Profile::Vim] {
        let (tmp, _repo) = RepoFixture::new()
            .commit("init", [("f.txt", TEN_LINES)])
            .build();
        let (mut test, _initial) = TestSession::open_status(&tmp, profile);
        test.ack();

        let (descriptor, _render) = test.open_via_command("open.dispatch");
        let menu = test.menu(&descriptor.id).expect("the dispatch model");
        let keymaps = test.keymaps();

        let status = keymaps.get("status").expect("status keymap");
        let mut expected = 0;
        for binding in status.bindings() {
            if !binding.command.starts_with("open.") || binding.keys.is_empty() {
                continue;
            }
            if binding.command == "open.dispatch" {
                continue;
            }
            let key = &binding.keys[0];
            let item = menu
                .item(key)
                .unwrap_or_else(|| panic!("{}: no dispatch item for {key}", profile.as_str()));
            match item {
                Item::Action { command, .. } => assert_eq!(
                    command,
                    &binding.command,
                    "{}: {key} points at the wrong command",
                    profile.as_str()
                ),
                other => panic!("{key} is not an action: {other:?}"),
            }
            expected += 1;
        }
        assert!(expected > 20, "{}: {expected} openers", profile.as_str());

        // The active profile's keys are used, not Magit's defaults.
        match profile {
            Profile::Standard => assert!(menu.item("z").is_some_and(
                |item| matches!(item, Item::Action { command, .. } if command == "open.stash")
            )),
            Profile::Vim => assert!(menu.item("Z").is_some_and(
                |item| matches!(item, Item::Action { command, .. } if command == "open.stash")
            )),
        }
        assert!(menu.item("g ?").is_none(), "dispatch does not list itself");

        // Every listed key is really bound by the profile in that scope.
        for item in actions(&menu) {
            let Item::Action { key, command, .. } = item else {
                continue;
            };
            let scope = if command.starts_with("common.") {
                "common"
            } else {
                "status"
            };
            let bound = keymaps
                .get(scope)
                .expect("scope keymap")
                .bindings()
                .iter()
                .any(|binding| binding.command == *command && binding.keys.contains(key));
            assert!(
                bound,
                "{}: {command} key {key} is not bound",
                profile.as_str()
            );
        }
    }
}

#[test]
fn every_menu_opener_is_implemented_and_pushes_its_menu() {
    let openers = [
        ("open.commit", "commit"),
        ("open.branch", "branch"),
        ("open.config", "config"),
        ("open.fetch", "fetch"),
        ("open.pull", "pull"),
        ("open.push", "push"),
        ("open.merge", "merge"),
        ("open.rebase", "rebase"),
        ("open.stash", "stash"),
        ("open.tag", "tag"),
        ("open.reset", "reset"),
        ("open.revert", "revert"),
        ("open.cherry-pick", "cherry-pick"),
        ("open.bisect", "bisect"),
        ("open.remote", "remote"),
        ("open.submodule", "submodule"),
        ("open.worktree", "worktree"),
        ("open.ignore", "ignore"),
        ("open.log", "log"),
        ("open.diff", "diff"),
        ("open.patch-apply", "patch-apply"),
        ("open.patch-create", "patch-create"),
    ];

    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();

    for (command, menu) in openers {
        let registered = registry()
            .get(command)
            .unwrap_or_else(|| panic!("{command}"));
        assert_eq!(registered.status, CommandStatus::Implemented, "{command}");
        test.focus("v1");
        let (descriptor, _render) = test.open_via_command(command);
        assert_eq!(
            descriptor.kind,
            ViewKind::Menu(format!("menu.{menu}")),
            "{command}"
        );
        test.ack_view(&descriptor.id);
        test.session_mut().close(&descriptor.id).expect("close");
    }
}

#[test]
fn menu_item_keys_are_unique_and_every_menu_reaches_dispatch() {
    for def in magit_lsp::menus::all() {
        let menu = magit_lsp::menus::build(&def);
        let mut seen = std::collections::HashSet::new();
        for group in &menu.groups {
            for item in &group.items {
                assert!(
                    seen.insert(item.key().to_string()),
                    "{} has duplicate key {}",
                    def.id,
                    item.key()
                );
            }
        }
        assert!(
            menu.item("?").is_some(),
            "{} has no dispatch toggle",
            def.id
        );
    }
}

#[test]
fn log_argument_statuses_and_select_copy_action_are_exact() {
    let menu = magit_lsp::menus::named("log").expect("log menu");
    for item in menu.groups.iter().flat_map(|group| &group.items) {
        let key = item.key();
        let implemented = matches!(
            key,
            "=n" | "=a"
                | "=s"
                | "=u"
                | "=g"
                | "=S"
                | "=G"
                | "=f"
                | "=M"
                | "=m"
                | "=p"
                | "-g"
                | "-d"
        );
        if key.starts_with('=') || key.starts_with('-') {
            assert_eq!(
                matches!(item.status(), MenuStatus::Implemented),
                implemented,
                "{key}"
            );
            if matches!(key, "-g" | "-d") {
                assert!(
                    matches!(item, Item::Switch { on: true, .. }),
                    "{key} defaults on"
                );
            }
        }
    }
    assert!(
        matches!(menu.item("c"), Some(Item::Action { command, label, status: MenuStatus::Implemented, .. }) if command == "log.select-and-copy" && label == "Select and copy commit ID")
    );
}

#[test]
fn commit_fixup_action_is_implemented() {
    let menu = magit_lsp::menus::named("commit").expect("commit menu");
    assert!(matches!(
        menu.item("f"),
        Some(Item::Action { command, label, status: MenuStatus::Implemented, .. })
            if command == "commit.fixup" && label == "Fixup"
    ));
}

#[test]
fn commit_squash_action_is_implemented() {
    let menu = magit_lsp::menus::named("commit").expect("commit menu");
    assert!(matches!(
        menu.item("s"),
        Some(Item::Action { command, label, status: MenuStatus::Implemented, .. })
            if command == "commit.squash" && label == "Squash"
    ));
}

#[test]
fn commit_reword_past_action_is_implemented() {
    let menu = magit_lsp::menus::named("commit").expect("commit menu");
    assert!(matches!(
        menu.item("R"),
        Some(Item::Action { command, label, status: MenuStatus::Implemented, .. })
            if command == "commit.reword-past" && label == "Reword past"
    ));
}

#[test]
fn commit_absorb_action_is_implemented() {
    let menu = magit_lsp::menus::named("commit").expect("commit menu");
    assert!(matches!(
        menu.item("b"),
        Some(Item::Action { command, label, status: MenuStatus::Implemented, .. })
            if command == "commit.absorb" && label == "Absorb"
    ));
    let rendered = menu.render(Viewport {
        cols: 120,
        rows: 30,
    });
    assert!(
        rendered
            .lines
            .iter()
            .any(|line| line.contains("  b  Absorb")),
        "commit menu renders `b Absorb`"
    );
}

#[test]
fn every_menu_renders_all_of_its_action_keys() {
    let mut all: Vec<(String, Menu)> = magit_lsp::menus::all()
        .iter()
        .map(|def| (def.id.to_string(), magit_lsp::menus::build(def)))
        .collect();
    for (name, profile) in [
        ("dispatch (vim)", Profile::Vim),
        ("dispatch (standard)", Profile::Standard),
    ] {
        all.push((
            name.to_string(),
            magit_lsp::menus::by_name("dispatch", &keymaps(profile)).expect("dispatch"),
        ));
    }

    let mut missing = Vec::new();
    for (name, menu) in all {
        for cols in [80u32, 120] {
            let tree = menu.render(Viewport { cols, rows: 30 });
            for group in &menu.groups {
                for item in &group.items {
                    if !item.is_action() {
                        continue;
                    }
                    let needle = format!("  {}  {}", item.key(), item.label());
                    if !tree.lines.iter().any(|line| line.contains(&needle)) {
                        missing.push(format!(
                            "{name} at {cols}: `{}` ({})",
                            item.key(),
                            item.label()
                        ));
                    }
                }
            }
        }
    }
    assert!(
        missing.is_empty(),
        "action keys missing from the rendered menus:\n{}",
        missing.join("\n")
    );
}

#[test]
fn the_largest_menus_reflow_and_grey_every_planned_action() {
    for name in ["rebase", "push", "diff"] {
        let menu = magit_lsp::menus::named(name).expect("menu exists");
        let mut trees = Vec::new();
        for cols in [60u32, 140] {
            let tree = menu.render(Viewport { cols, rows: 40 });
            // Width: no rendered line exceeds the viewport.
            for (line_no, line) in tree.lines.iter().enumerate() {
                assert!(
                    line.chars().count() <= cols as usize,
                    "{name} at {cols}: line {line_no} is {} columns wide: {line:?}",
                    line.chars().count()
                );
            }
            // Every planned action is greyed by a planned token whose range
            // covers exactly its label, and nothing else is greyed.
            let mut planned: Vec<String> = planned_actions(&menu)
                .iter()
                .map(|item| item.label().to_string())
                .collect();
            planned.sort();
            assert!(!planned.is_empty(), "{name} has planned actions");
            let mut greyed: Vec<String> = tree
                .tokens
                .iter()
                .filter(|token| {
                    token.token_type == "muted" && token.modifiers.contains(&"planned".to_string())
                })
                .map(|token| {
                    tree.lines[token.line][token.start..token.start + token.length].to_string()
                })
                .collect();
            greyed.sort();
            assert_eq!(greyed, planned, "{name} at {cols}");
            trees.push((cols, tree));
        }

        // Reflow: fewer action columns share a line at the narrower width.
        let narrow = columns(&trees.iter().find(|(cols, _)| *cols == 60).unwrap().1);
        let wide = columns(&trees.iter().find(|(cols, _)| *cols == 140).unwrap().1);
        assert!(
            narrow < wide,
            "{name}: {narrow} action columns at 60 vs {wide} at 140"
        );
    }
}

/// How many action-group columns share the busiest rendered line.
fn columns(tree: &magit_lsp::tree::Tree) -> usize {
    let mut per_line: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    for token in &tree.tokens {
        if token.token_type == "heading" {
            *per_line.entry(token.line).or_insert(0) += 1;
        }
    }
    per_line.into_values().max().unwrap_or(0)
}

#[test]
fn branch_menu_shows_a_separate_configuration_section_with_current_values() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    tmp.git(&["branch", "feature"]);
    tmp.git(&["remote", "add", "origin", "https://example.invalid/repo"]);
    tmp.git(&["branch", "--set-upstream-to=main", "--", "feature"]);
    tmp.git(&["config", "branch.feature.rebase", "true"]);
    tmp.git(&["config", "branch.feature.pushRemote", "origin"]);
    tmp.git(&["config", "branch.feature.description", "feature work"]);
    tmp.git(&["checkout", "feature"]);
    let (mut test, _initial) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();

    test.focus("v1");
    let (descriptor, _render) = test.open_via_command("open.branch");
    test.ack_view(&descriptor.id);
    let menu = test.menu(&descriptor.id).expect("branch menu");
    let titles: Vec<&str> = menu
        .groups
        .iter()
        .map(|group| group.title.as_str())
        .collect();
    assert!(titles.contains(&"Configuration"), "{titles:?}");
    for other in ["Arguments", "Checkout", "Create", "Do"] {
        assert!(titles.contains(&other), "{titles:?}");
    }
    let config = menu
        .groups
        .iter()
        .find(|group| group.title == "Configuration")
        .expect("Configuration section");
    let rows: Vec<(String, String)> = config
        .items
        .iter()
        .map(|item| (item.key().to_string(), item.label().to_string()))
        .collect();
    assert_eq!(
        rows.iter().map(|(key, _)| key.as_str()).collect::<Vec<_>>(),
        vec!["d", "u", "R", "p", "B"],
        "{rows:?}"
    );
    for (key, label) in &rows {
        if key == "B" {
            continue;
        }
        assert!(
            label.contains("feature:"),
            "{key} names the current branch: {label}"
        );
    }
    let by_key = |key: &str| {
        rows.iter()
            .find(|(k, _)| k == key)
            .map(|(_, label)| label.as_str())
            .expect("configuration row")
    };
    assert!(by_key("d").contains("feature work"), "{}", by_key("d"));
    assert!(by_key("u").contains("main"), "{}", by_key("u"));
    assert!(by_key("R").contains("true"), "{}", by_key("R"));
    assert!(by_key("p").contains("origin"), "{}", by_key("p"));
    // The values render in the menu text itself, not only in picker labels.
    let tree = menu.render(WIDE_VIEWPORT);
    for needle in [
        "d  Set the branch description (feature: feature work)",
        "u  Set the upstream (feature: main)",
        "R  Set the rebase policy (feature: true)",
        "p  Set the push remote (feature: origin)",
    ] {
        assert!(
            tree.lines.iter().any(|line| line.contains(needle)),
            "{needle} missing from:\n{}",
            tree.lines.join("\n")
        );
    }
    test.session_mut()
        .close(&descriptor.id)
        .expect("close menu");

    // A branch without configuration previews `unset` for every row.
    tmp.git(&["checkout", "main"]);
    test.focus("v1");
    let (descriptor, _render) = test.open_via_command("open.branch");
    test.ack_view(&descriptor.id);
    let menu = test.menu(&descriptor.id).expect("branch menu");
    let config = menu
        .groups
        .iter()
        .find(|group| group.title == "Configuration")
        .expect("Configuration section");
    for item in config.items.iter().filter(|item| item.key() != "B") {
        assert!(
            item.label().contains("(main: unset)"),
            "{} shows unset: {}",
            item.key(),
            item.label()
        );
    }
    test.session_mut()
        .close(&descriptor.id)
        .expect("close menu");
}

#[test]
fn branch_menu_rebase_row_shows_inline_choices_and_inheritance() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    tmp.git(&["branch", "feature"]);
    tmp.git(&["checkout", "feature"]);
    tmp.git(&["config", "pull.rebase", "merges"]);
    let (mut test, _initial) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();

    let row_label = |test: &mut TestSession, descriptor: &ViewDescriptor| -> String {
        let menu = test.menu(&descriptor.id).expect("branch menu");
        menu.item("R").expect("rebase row").label().to_string()
    };

    test.focus("v1");
    let (descriptor, _render) = test.open_via_command("open.branch");
    test.ack_view(&descriptor.id);
    // Unset names the inherited repository value distinctly from an
    // explicit value, with the inherit choice selected.
    let label = row_label(&mut test, &descriptor);
    assert!(label.contains("(feature: unset)"), "{label}");
    assert!(label.contains("inherits pull.rebase=merges"), "{label}");
    assert!(
        label.contains("[true|false|merges|interactive|inherit]"),
        "{label}"
    );
    assert!(!label.contains('*'), "{label}");
    assert_choice_roles(&mut test, &descriptor, "inherit");
    test.session_mut()
        .close(&descriptor.id)
        .expect("close menu");

    // An explicit value is shown with its own choice selected, and the row
    // text renders in the menu with per-choice server-owned spans.
    tmp.git(&["config", "branch.feature.rebase", "true"]);
    test.focus("v1");
    let (descriptor, _render) = test.open_via_command("open.branch");
    test.ack_view(&descriptor.id);
    let menu = test.menu(&descriptor.id).expect("branch menu");
    let label = menu.item("R").expect("rebase row").label().to_string();
    assert!(label.contains("(feature: true)"), "{label}");
    assert!(
        label.contains("[true|false|merges|interactive|inherit]"),
        "{label}"
    );
    assert!(!label.contains("inherits"), "{label}");
    assert!(!label.contains('*'), "{label}");
    assert_choice_roles(&mut test, &descriptor, "true");
    test.session_mut()
        .close(&descriptor.id)
        .expect("close menu");
}

/// The rebase row's rendered line carries one span per inline choice: the
/// selected choice keeps the highlighted label role while every other
/// choice is grayed, with no marker text leaking into the visible line.
fn assert_choice_roles(test: &mut TestSession, descriptor: &ViewDescriptor, selected: &str) {
    let menu = test.menu(&descriptor.id).expect("branch menu");
    let label = menu.item("R").expect("rebase row").label().to_string();
    let tree = menu.render(WIDE_VIEWPORT);
    let line = tree
        .lines
        .iter()
        .position(|line| line.contains(&label))
        .expect("rebase row renders");
    let text = &tree.lines[line];
    assert!(!text.contains('*'), "markers leak into {text:?}");
    let open = text.find('[').expect("choices render");
    let segment = &text[open..];
    for choice in ["true", "false", "merges", "interactive", "inherit"] {
        let start = open
            + segment
                .find(choice)
                .unwrap_or_else(|| panic!("{choice} renders in {text:?}"));
        let token = tree
            .tokens
            .iter()
            .find(|token| {
                token.line == line && token.start == start && token.length == choice.len()
            })
            .unwrap_or_else(|| panic!("{choice} has no exact span in {text:?}"));
        assert_eq!(
            token.token_type,
            if choice == selected {
                "heading"
            } else {
                "muted"
            },
            "{choice} role in {text:?}"
        );
    }
}

/// UI-COMPACT-ARGUMENTS: the collapse → `-` expand → argument-select route
/// through the session harness. A rebase menu taller than its viewport
/// opens collapsed, `-` expands it, and `-s`/`=x` then select arguments.
#[test]
fn collapsed_rebase_menu_expands_and_selects_arguments() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();

    let (descriptor, _render) = test.open_view(
        "m1",
        ViewKind::Menu("menu.rebase".to_string()),
        Placement::Bottom,
        Viewport { cols: 80, rows: 10 },
    );
    assert!(
        test.text_of(&descriptor.id)
            .iter()
            .any(|line| line.contains("arguments hidden (press -)")),
        "the rebase menu opens collapsed: {:?}",
        test.text_of(&descriptor.id)
    );

    // Ample rows expand the menu without any key press; shrinking back
    // down collapses it again. The resize path is covered while the menu
    // is collapsed: an expanded tree never depends on rows.
    let render = test
        .resize(Viewport { cols: 80, rows: 40 })
        .expect("a resize that fits re-renders");
    assert!(
        render
            .text
            .unwrap_or_default()
            .iter()
            .any(|line| line == " Arguments"),
        "the resized menu shows its arguments"
    );
    let render = test
        .resize(Viewport { cols: 80, rows: 10 })
        .expect("a resize that overflows re-renders");
    assert!(
        render
            .text
            .unwrap_or_default()
            .iter()
            .any(|line| line.contains("arguments hidden (press -)")),
        "shrinking collapses the menu again"
    );

    test.press("-");
    assert!(
        test.text_of(&descriptor.id)
            .iter()
            .any(|line| line == " Arguments"),
        "bare `-` expands the arguments: {:?}",
        test.text_of(&descriptor.id)
    );

    test.press("-");
    test.press("s");
    test.ui().reply_text(Some("echo hi".to_string()));
    test.press("=");
    test.press_ui("x");
    let menu = test.menu(&descriptor.id).expect("the rebase model");
    match menu.item("-s") {
        Some(Item::Switch { on: true, .. }) => {}
        other => panic!("expected the signoff switch on, got {other:?}"),
    }
    match menu.item("=x") {
        Some(Item::Option {
            value: Some(value), ..
        }) => assert_eq!(value, "echo hi"),
        other => panic!("expected the set exec option, got {other:?}"),
    }
    assert_eq!(menu.preview(), "git rebase --exec=echo hi --signoff");
}

#[test]
fn config_menu_opens_from_status_with_scopes_and_current_explicit_values() {
    let config_dir = TempDir::new().unwrap();
    for profile in [Profile::Standard, Profile::Vim] {
        let (tmp, _repo) = RepoFixture::new()
            .commit("init", [("f.txt", TEN_LINES)])
            .build();
        tmp.git(&["config", "--local", "user.name", "Ada Lovelace"]);
        tmp.git(&["config", "--local", "user.email", "ada@example.com"]);
        tmp.git(&["config", "--local", "pull.rebase", "merges"]);
        tmp.git(&["config", "--local", "push.default", "current"]);
        let config_path = config_dir
            .path()
            .join(format!("config-{}.toml", profile.as_str()));
        std::fs::write(
            &config_path,
            format!(
                "profile = \"{}\"\n[diff]\ncontext = 7\n[sections]\ndefault_visibility = \"collapsed\"\n[status]\nkey_hints = false\n[plain]\nmax_section_lines = 120\n[actions]\ntitle_style = \"path\"\n[pick]\nmax_items = 9\n",
                profile.as_str()
            ),
        )
        .unwrap();
        let service = Arc::new(
            ConfigService::load(LoadOptions {
                config_path: Some(config_path),
                ..Default::default()
            })
            .expect("load the user config under test"),
        );
        let (mut test, _initial) = TestSession::open_status(&tmp, profile);
        test.session_mut().set_config_service(service);
        test.ack();

        let outcome = test.press("e");
        let (render, _keymap) = outcome.opened.first().expect("the config menu opens");
        assert_eq!(
            render.menu.as_ref().map(|menu| menu.id.as_str()),
            Some("config"),
            "{}: e opens the config menu",
            profile.as_str()
        );
        let menu = test.menu(&render.view_id).expect("config menu model");
        assert!(
            matches!(menu.item("-l"), Some(Item::Switch { on: true, .. })),
            "{}: -l defaults on",
            profile.as_str()
        );
        assert!(matches!(
            menu.item("-g"),
            Some(Item::Switch { on: false, .. })
        ));
        assert!(matches!(
            menu.item("-f"),
            Some(Item::Switch { on: false, .. })
        ));
        assert!(matches!(menu.item("=f"), Some(Item::Option { .. })));
        let titles: Vec<&str> = menu
            .groups
            .iter()
            .map(|group| group.title.as_str())
            .collect();
        assert!(
            titles.contains(&"Git settings"),
            "{}: the Git group is named Git settings: {titles:?}",
            profile.as_str()
        );
        assert!(
            titles.contains(&"Server"),
            "{}: the Server group is separate: {titles:?}",
            profile.as_str()
        );
        for (key, label) in [
            ("n", "Set user.name (Ada Lovelace)"),
            ("e", "Set user.email (ada@example.com)"),
            ("r", "Set pull.rebase (merges)"),
            ("p", "Set push.default (current)"),
        ] {
            let item = menu.item(key).expect("settings row");
            assert_eq!(item.label(), label, "{}: {key}", profile.as_str());
        }
        for (key, label) in [
            ("P", format!("Set profile ({})", profile.as_str())),
            ("c", "Set diff.context (7)".to_string()),
            (
                "v",
                "Set sections.default_visibility (collapsed)".to_string(),
            ),
            ("k", "Set status.key_hints (false)".to_string()),
            ("m", "Set plain.max_section_lines (120)".to_string()),
            ("t", "Set actions.title_style (path)".to_string()),
            ("i", "Set pick.max_items (9)".to_string()),
        ] {
            let item = menu.item(key).expect("server row");
            assert_eq!(item.label(), label, "{}: {key}", profile.as_str());
        }
        for key in ["P", "k"] {
            assert!(
                matches!(
                    menu.item(key),
                    Some(Item::Action {
                        status: MenuStatus::Implemented,
                        ..
                    })
                ),
                "{}: a Plain client can still set {key}",
                profile.as_str()
            );
        }
    }
}

#[test]
fn config_menu_disables_editor_managed_rows_for_rich_clients() {
    let config_dir = TempDir::new().unwrap();
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let config_path = config_dir.path().join("config.toml");
    std::fs::write(
        &config_path,
        "profile = \"vim\"\n[diff]\ncontext = 7\n[status]\nkey_hints = false\n",
    )
    .unwrap();
    let service = Arc::new(
        ConfigService::load(LoadOptions {
            config_path: Some(config_path),
            ..Default::default()
        })
        .expect("load the user config under test"),
    );
    let (mut test, _initial) = TestSession::open_status(&tmp, Profile::Vim);
    test.session_mut().set_rich_capabilities(Some(rich_caps()));
    test.session_mut().set_config_service(service);
    test.ack();

    let outcome = test.press("e");
    let (render, _keymap) = outcome.opened.first().expect("the config menu opens");
    let menu = test.menu(&render.view_id).expect("config menu model");
    for (key, label) in [
        ("P", "Set profile (vim)"),
        ("k", "Set status.key_hints (false)"),
    ] {
        let item = menu.item(key).expect("gated server row");
        assert_eq!(item.label(), label, "{key} still shows the effective value");
        assert!(
            matches!(
                item,
                Item::Action {
                    status: MenuStatus::Disabled,
                    ..
                }
            ),
            "{key} is disabled for a rich client: {item:?}"
        );
    }
    for key in ["c", "v", "m", "t", "i"] {
        assert!(
            matches!(
                menu.item(key),
                Some(Item::Action {
                    status: MenuStatus::Implemented,
                    ..
                })
            ),
            "{key} stays settable for a rich client"
        );
    }

    // Gated labels render muted, not as ordinary implemented headings.
    let tree = menu.render(Viewport {
        cols: 100,
        rows: 30,
    });
    for key in ["P", "k"] {
        let line = tree
            .lines
            .iter()
            .position(|line| line.contains(&format!("  {key}  Set ")))
            .unwrap_or_else(|| panic!("{key} renders: {:?}", tree.lines));
        assert!(
            tree.tokens
                .iter()
                .any(|token| token.line == line && token.token_type == "muted"),
            "{key} label renders muted at that line"
        );
    }
}
