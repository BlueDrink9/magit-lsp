//! Menu framework (R-2.7): layout, switches/options/actions, the argument
//! preview, the structured model and the menu stack.

use magit_lsp_test_support as common;

use common::stdio::TestServer;
use common::*;
use expect_test::expect_file;
use magit_lsp::config::Profile;
use magit_lsp::menu::{Menu, MenuStatus};
use magit_lsp::menus;
use magit_lsp::protocol::{Effect, ViewRender};
use magit_lsp::semantic_tokens;
use magit_lsp::view::{Placement, ViewDescriptor, ViewKind, Viewport};
use serde_json::json;

fn menu_switch(test: &TestSession, view: &str, key: &str) -> bool {
    let menu = test.menu(view).expect("a menu view");
    match menu.item(key) {
        Some(magit_lsp::menu::Item::Switch { on, .. }) => *on,
        other => panic!("expected a switch at {key}, got {other:?}"),
    }
}

#[test]
fn commit_options_survive_menu_pop_and_staging_prompt() {
    use magit_lsp::git::{CommitOperation, RepositoryOperation};
    for staged in [false, true] {
        let (tmp, _) = RepoFixture::new()
            .commit("init", [("f.txt", TEN_LINES)])
            .build();
        std::fs::write(tmp.path().join("f.txt"), "changed\n").unwrap();
        if staged {
            tmp.git(&["add", "f.txt"]);
        }
        let (mut test, _) = TestSession::open_status(&tmp, Profile::Vim);
        let (menu, _) = test.open_via_command("open.commit");
        test.press("- s");
        test.press("- n");
        test.ui()
            .reply_text(Some("Captured <captured@example.com>".into()));
        test.press_ui("=");
        test.press_ui("A");
        if !staged {
            test.ui().reply_confirm(true);
        }
        let result = test.press_ui("c");
        assert!(result
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::PopView {view_id} if view_id == &menu.id)));
        let RepositoryOperation::Commit(CommitOperation::Create(options)) = result
            .commit
            .expect("operation survives ancestor routing and prompt")
        else {
            panic!("expected create operation")
        };
        assert!(options.signoff && options.no_verify);
        assert_eq!(
            options.author.as_deref(),
            Some("Captured <captured@example.com>")
        );
        assert!(tmp.git(&["diff", "--cached"]).contains("changed"));
        assert_eq!(tmp.git(&["log", "-1", "--format=%s"]).trim(), "init");
    }
}

#[test]
fn head_actions_route_from_both_profile_menus_with_captured_options() {
    use magit_lsp::git::RepositoryOperation;
    for profile in [Profile::Vim, Profile::Standard] {
        for (key, flags) in [
            ("a", vec!["--amend", "--no-verify"]),
            ("e", vec!["--amend", "--no-edit", "--no-verify"]),
            (
                "w",
                vec!["--amend", "--only", "--allow-empty", "--no-verify"],
            ),
        ] {
            let (tmp, _) = RepoFixture::new()
                .commit("init", [("f.txt", TEN_LINES)])
                .staged_file("f.txt", "staged\n")
                .build();
            let (mut test, _) = TestSession::open_status(&tmp, profile);
            let (menu, _) = test.open_via_command("open.commit");
            test.press("- n");
            let result = test.press_ui(key);
            assert!(result.effects.iter().any(
                |effect| matches!(effect, Effect::PopView { view_id } if view_id == &menu.id)
            ));
            let RepositoryOperation::Commit(operation) = result.commit.expect("typed HEAD action")
            else {
                panic!("expected commit operation")
            };
            assert_eq!(operation.argv(), flags);
            assert_eq!(tmp.git(&["show", "HEAD:f.txt"]), TEN_LINES);
            assert_eq!(tmp.git(&["show", ":f.txt"]), "staged\n");
        }
    }
}

#[test]
fn structured_menu_roundtrips_with_server_activation_steps() {
    use magit_lsp::menu::{Args, Group, Item, Reader};
    let cases = [
        ("-a", vec!["-", "a"]),
        ("=A", vec!["=", "A"]),
        ("g l", vec!["g", "l"]),
        ("ctrl+t", vec!["ctrl+t"]),
        ("Enter", vec!["Enter"]),
        ("G", vec!["G"]),
        ("Plus", vec!["Plus"]),
    ];
    let mut items = vec![
        Item::Switch {
            key: "-a".into(),
            flag: "--all".into(),
            label: "All".into(),
            on: false,
            status: MenuStatus::Implemented,
        },
        Item::Option {
            key: "=A".into(),
            flag: "--author=".into(),
            label: "Author".into(),
            value: None,
            reader: Reader::Text,
            status: MenuStatus::Implemented,
        },
    ];
    items.extend(cases[2..].iter().map(|(key, _)| Item::Action {
        key: (*key).into(),
        command: "commit.extend".into(),
        label: "Planned action".into(),
        status: MenuStatus::Planned {
            roadmap_id: "R-4.1".into(),
        },
    }));
    let menu = Menu {
        id: "activation".into(),
        title: "Activation".into(),
        groups: vec![Group {
            title: "Items".into(),
            items,
        }],
        saved_args: Args::default(),
    };
    let wire = serde_json::to_value(&menu).unwrap();
    let restored: Menu = serde_json::from_value(wire.clone()).unwrap();
    assert_eq!(
        restored, menu,
        "activation metadata must not become stored item state"
    );
    assert_eq!(serde_json::to_value(&restored).unwrap(), wire);
    let keys: Vec<_> = restored.groups[0]
        .items
        .iter()
        .map(|item| item.key().to_string())
        .collect();
    for (row, (key, steps)) in wire["groups"][0]["items"]
        .as_array()
        .unwrap()
        .iter()
        .zip(cases)
    {
        assert_eq!(row["key"], key);
        assert_eq!(row["activationSteps"], serde_json::json!(steps));
        let mut pending = Vec::new();
        for (index, step) in row["activationSteps"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            let result =
                magit_lsp::keyhandler::resolve_menu(&mut pending, step.as_str().unwrap(), &keys);
            assert_eq!(
                result,
                if index + 1 == steps.len() {
                    magit_lsp::keyhandler::MenuResolution::Complete(key.into())
                } else {
                    magit_lsp::keyhandler::MenuResolution::Pending
                },
                "{key}: step {index}"
            );
        }
        assert!(pending.is_empty());
    }
}

fn preview_line(render: &ViewRender) -> Option<String> {
    let menu = render.menu.as_ref()?;
    Some(menu.preview())
}

#[test]
fn the_commit_menu_reflows_its_action_columns() {
    for cols in [60u32, 140] {
        let tree = menus::named("commit")
            .expect("commit menu")
            .render(Viewport { cols, rows: 30 });
        expect_file![format!("snapshots/menu-{cols}.txt")].assert_eq(&tree.lines.join("\n"));
    }

    // The 60-column render wraps the widest switch line; the continuation
    // keeps its flag and switch marker tokens over exactly their text and
    // the label token stays on the first line.
    let tree = menus::named("commit")
        .expect("commit menu")
        .render(Viewport { cols: 60, rows: 30 });
    let label_line = tree
        .lines
        .iter()
        .position(|line| line.contains("Claim authorship and reset author date"))
        .expect("the wrapped label line");
    let label = "Claim authorship and reset author date";
    let start = tree.lines[label_line].find(label).expect("label text");
    assert!(tree.tokens.iter().any(|token| token.line == label_line
        && token.start == start
        && token.length == label.len()
        && token.token_type == "heading"));
    let flag_line = label_line + 1;
    assert_eq!(
        tree.lines[flag_line].trim(),
        "(--reset-author)  [ ]",
        "the flag and marker continue on the next line"
    );
    for (text, length, token_type) in [
        ("--reset-author", "--reset-author".len(), "removed"),
        ("[ ]", 3, "removed"),
    ] {
        let start = tree.lines[flag_line].find(text).expect("continuation text");
        assert!(
            tree.tokens.iter().any(|token| token.line == flag_line
                && token.start == start
                && token.length == length
                && token.token_type == token_type),
            "no {token_type} token on the continuation line"
        );
    }
}

#[test]
fn the_branch_menu_groups_checkout_variants_under_their_own_title() {
    let menu = menus::named("branch").expect("branch menu");
    // Sixty columns force the action columns to wrap, so a title that lived
    // on a neighbouring column would strand its items. Ownership must come
    // from the items' own group block instead.
    let tree = menu.render(Viewport { cols: 60, rows: 30 });
    assert!(
        tree.lines.iter().any(|line| line.contains("Checkout new")),
        "the checkout block renders its own title: {:?}",
        tree.lines
    );

    // Each group node carries its items as children in document order, so
    // the owner of an item is structural, not a distant column heading.
    let owner_of = |key: &str| {
        tree.nodes
            .iter()
            .find(|node| {
                node.kind == magit_lsp::tree::NodeKind::Section
                    && node
                        .children
                        .iter()
                        .any(|child| child == &format!("menu:branch/item:{key}"))
            })
            .unwrap_or_else(|| panic!("no group owns {key}"))
            .label
            .clone()
    };
    for key in ["c", "s", "w"] {
        assert_eq!(owner_of(key), "Checkout new", "{key} checks out");
    }
    for key in ["n", "S", "W"] {
        assert_eq!(owner_of(key), "Create", "{key} only creates");
    }
    // The checkout items sit together in one wrap-proof block at any width.
    for cols in [60u32, 140] {
        let tree = menus::named("branch")
            .expect("branch menu")
            .render(Viewport { cols, rows: 30 });
        let block: Vec<&str> = tree
            .lines
            .iter()
            .map(String::as_str)
            .filter(|line| line.contains("Checkout new"))
            .collect();
        assert_eq!(
            block.len(),
            1,
            "one checkout block at {cols} cols: {block:?}"
        );
    }
}

#[test]
fn branch_checkout_variants_keep_their_identities_and_statuses() {
    use magit_lsp::commands::{registry, Availability};
    use magit_lsp::menu::MenuStatus;
    use magit_lsp::menus::ItemDef;

    // Keys, commands and magit names come from the static definition; the
    // runtime model drops the magit mirror, so the statuses are checked on
    // the built menu below.
    let def = magit_lsp::menus::branch::definition();
    let mut seen = std::collections::HashMap::new();
    for group in &def.groups {
        for item in &group.items {
            if let ItemDef::Action {
                key,
                command,
                magit,
                ..
            } = item
            {
                seen.insert((*key, group.title), (*command, *magit));
            }
        }
    }
    assert_eq!(
        seen.get(&("c", "Checkout new")),
        Some(&("branch.create-and-checkout", "magit-branch-and-checkout")),
        "c keeps its command and magit name under the checkout group"
    );
    assert_eq!(
        seen.get(&("n", "Create")),
        Some(&("branch.create", "magit-branch-create")),
        "n keeps its command and magit name under the create group"
    );
    assert_eq!(
        seen.get(&("w", "Checkout new")),
        Some(&("branch.worktree-checkout", "magit-worktree-checkout")),
        "w keeps its command and magit name under the checkout group"
    );
    assert_eq!(
        seen.get(&("W", "Create")),
        Some(&("branch.worktree-create", "magit-worktree-branch")),
        "W keeps its command and magit name under the create group"
    );

    let menu = menus::named("branch").expect("branch menu");
    let label_of = |key: &str| menu.item(key).expect("branch item").label().to_string();
    assert_ne!(label_of("c"), label_of("n"), "c and n read distinctly");
    assert_ne!(label_of("w"), label_of("W"), "w and W read distinctly");
    assert!(
        matches!(
            menu.item("c"),
            Some(magit_lsp::menu::Item::Action {
                status: MenuStatus::Implemented,
                ..
            })
        ),
        "c stays implemented"
    );
    assert!(
        matches!(
            menu.item("n"),
            Some(magit_lsp::menu::Item::Action {
                status: MenuStatus::Implemented,
                ..
            })
        ),
        "n stays implemented"
    );
    for key in ["w", "W"] {
        assert!(
            matches!(
                menu.item(key),
                Some(magit_lsp::menu::Item::Action {
                    status: MenuStatus::Planned { roadmap_id },
                    ..
                }) if roadmap_id == "R-6.1"
            ),
            "{key} stays planned"
        );
    }
    assert_eq!(
        registry().availability("branch.create-and-checkout"),
        Some(Availability::Implemented)
    );
    for command in ["branch.worktree-checkout", "branch.worktree-create"] {
        assert!(
            matches!(
                registry().availability(command),
                Some(Availability::Planned(_))
            ),
            "{command} stays planned"
        );
    }

    // Rendering at both width profiles keeps each variant's key, label and
    // rendered status token, not only the static definition and built menu.
    for cols in [60u32, 140] {
        let tree = menus::named("branch")
            .expect("branch menu")
            .render(Viewport { cols, rows: 30 });
        for (key, label, token_type) in [
            ("c", "checkout new branch", "heading"),
            ("n", "new branch", "heading"),
            ("w", "checkout new worktree", "muted"),
            ("W", "new worktree", "muted"),
        ] {
            let needle = format!("  {key}  {label}");
            let line = tree
                .lines
                .iter()
                .position(|line| line.contains(&needle))
                .unwrap_or_else(|| panic!("{key} renders at {cols} cols: {:?}", tree.lines));
            let start =
                tree.lines[line].find(&needle).expect("item text") + needle.len() - label.len();
            assert!(
                tree.tokens.iter().any(|token| token.line == line
                    && token.start == start
                    && token.length == label.len()
                    && token.token_type == token_type),
                "{key} label token {token_type} at {cols} cols"
            );
        }
    }

    // Through the open menu `c` still dispatches while `w`/`W` stay guarded.
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let before = tmp.git(&["status", "--porcelain"]);
    let head = tmp.git(&["rev-parse", "HEAD"]);
    let (mut test, _initial) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    let (descriptor, _render) = test.open_via_command("open.branch");
    test.ack_view(&descriptor.id);
    for (key, label) in [("w", label_of("w")), ("W", label_of("W"))] {
        let outcome = test.press(key);
        assert_eq!(
            message_texts(&outcome.effects),
            vec![format!("Not implemented yet: {label} (roadmap R-6.1)")],
            "{key} stays planned-guarded"
        );
        assert!(outcome.render.is_none(), "{key} re-rendered");
        assert!(
            test.session().views().get(&descriptor.id).is_some(),
            "{key} closed the menu"
        );
    }
    assert_eq!(tmp.git(&["status", "--porcelain"]), before);
    assert_eq!(tmp.git(&["rev-parse", "HEAD"]).trim(), head.trim());

    test.ui().reply_text(Some("HEAD".to_string()));
    test.ui().reply_text(Some("created-via-c".to_string()));
    test.press_ui("c");
    assert_eq!(
        tmp.git(&["rev-parse", "--abbrev-ref", "HEAD"]).trim(),
        "created-via-c",
        "menu c still dispatches create-and-checkout"
    );
    assert_eq!(tmp.git(&["rev-parse", "created-via-c"]).trim(), head.trim());
}

#[test]
fn rebase_arguments_collapse_below_their_full_height() {
    let menu = menus::named("rebase").expect("rebase menu");
    let full = menu.render(Viewport {
        cols: 80,
        rows: 500,
    });
    let height = full.lines.len();
    assert!(height > 24, "the rebase menu overflows the default rows");

    // Ample rows render exactly the full menu: no hint, every argument.
    let ample = menu.render(Viewport {
        cols: 80,
        rows: height as u32,
    });
    assert_eq!(ample.lines, full.lines);
    assert!(
        ample.lines.iter().any(|line| line == " Arguments"),
        "the full menu keeps its Arguments section"
    );

    // One row short of the full height collapses only the Arguments
    // section into its one-line `-` hint.
    let small = menu.render(Viewport {
        cols: 80,
        rows: height as u32 - 1,
    });
    let arg_count: usize = menu
        .groups
        .iter()
        .filter(|group| group.title == "Arguments")
        .map(|group| group.items.len())
        .sum();
    assert!(
        small
            .lines
            .iter()
            .any(|line| line == &format!("  -  {arg_count} arguments hidden (press -)")),
        "the collapsed menu shows its `-` hint: {:?}",
        small.lines
    );
    assert!(
        small.lines.iter().all(|line| line != " Arguments"),
        "the Arguments section is gone: {:?}",
        small.lines
    );
    assert!(
        small
            .lines
            .iter()
            .all(|line| !line.contains("--rebase-merges")),
        "no argument item renders: {:?}",
        small.lines
    );
    for needle in [" Rebase", "git rebase", " Rebase onto", " Actions"] {
        assert!(
            small.lines.iter().any(|line| line.contains(needle)),
            "title, preview and actions still render ({needle}): {:?}",
            small.lines
        );
    }
    assert!(
        small.lines.len() <= height - 1,
        "the collapsed menu fits the rows it collapsed for"
    );
}

#[test]
fn dash_expands_a_collapsed_menu_and_argument_steps_follow() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    let (descriptor, initial) = test.open_view(
        "m1",
        ViewKind::Menu("menu.rebase".to_string()),
        Placement::Bottom,
        Viewport { cols: 80, rows: 10 },
    );
    let initial_text = initial.text.expect("the collapsed menu renders text");
    assert!(
        initial_text
            .iter()
            .any(|line| line.contains("arguments hidden (press -)")),
        "a menu taller than the rows opens collapsed: {initial_text:?}"
    );

    // Action keys stay activatable while collapsed: a planned action reports
    // its roadmap instead of re-rendering.
    let planned = test.press("p");
    assert_eq!(
        message_texts(&planned.effects),
        vec!["Not implemented yet: push-remote (roadmap R-7.3)"]
    );
    assert!(planned.render.is_none());
    assert!(
        test.session().views().get(&descriptor.id).is_some(),
        "the menu stays open"
    );

    // A bare `-` expands the arguments without toggling anything.
    assert!(!menu_switch(&test, &descriptor.id, "-s"));
    let expanded = test.press("-");
    assert!(expanded.effects.is_empty(), "{:?}", expanded.effects);
    let render = expanded.render.expect("expanding re-renders");
    assert_eq!(render.pending, "", "expanding consumes the key");
    assert!(
        test.text().iter().any(|line| line == " Arguments"),
        "the Arguments section is back: {:?}",
        test.text()
    );
    assert!(
        test.text()
            .iter()
            .all(|line| !line.contains("arguments hidden")),
        "the hint is gone: {:?}",
        test.text()
    );
    assert!(
        !menu_switch(&test, &descriptor.id, "-s"),
        "expanding toggles no switch"
    );

    // A following `-x` step toggles the argument; the menu stays expanded.
    test.press("-");
    assert_eq!(test.keymap_notice().expect("the menu keymap").pending, "-");
    test.press("s");
    assert!(menu_switch(&test, &descriptor.id, "-s"));
    assert!(
        test.text().iter().any(|line| line == " Arguments"),
        "toggling keeps the expanded arguments: {:?}",
        test.text()
    );
    let menu = test.menu(&descriptor.id).expect("the rebase model");
    assert_eq!(menu.preview(), "git rebase --signoff");

    // A following `=x` step selects the argument through its reader.
    test.ui().reply_text(Some("echo hi".to_string()));
    test.press("=");
    let set = test.press_ui("x");
    let menu = set
        .render
        .expect("setting an option re-renders")
        .menu
        .expect("the structured menu");
    match menu.item("=x") {
        Some(magit_lsp::menu::Item::Option {
            value: Some(value), ..
        }) => assert_eq!(value, "echo hi"),
        other => panic!("expected the set exec option, got {other:?}"),
    }
}

#[test]
fn resizing_an_acked_commit_menu_reflows_incrementally_and_keeps_arguments() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _) = TestSession::open_status_at(
        &tmp,
        Profile::Vim,
        Viewport {
            cols: 140,
            rows: 30,
        },
    );
    test.ack();
    let (_descriptor, _) = test.open_via_command("open.commit");
    test.ack();

    test.press("-");
    test.ack();
    test.press("a");
    test.ack();
    test.ui().reply_text(Some("Alice".to_string()));
    test.press_ui("=");
    test.ack();
    test.press_ui("A");
    test.ack();

    let base_version = test.acked_version().expect("acked menu version");
    let base_text = test.text();
    let render = test
        .resize(Viewport { cols: 60, rows: 30 })
        .expect("menu resize emits a render");
    assert_eq!(render.base_version, Some(base_version));
    assert_eq!(render.version, base_version + 1);
    let edits = render.edits.as_ref().expect("incremental resize edits");
    assert!(render.text.is_none(), "acked clients receive edits only");

    let resized_text = magit_lsp::diff_text::apply_edits(&base_text, edits);
    let mut canonical = menus::named("commit").expect("commit menu");
    canonical.toggle_switch("-a");
    canonical.set_option("=A", Some("Alice".to_string()));
    let expected = canonical.render(Viewport { cols: 60, rows: 30 });
    assert_eq!(resized_text, expected.lines);
    assert_eq!(
        render.menu.as_ref().expect("menu model").preview(),
        "git commit --all --author=Alice"
    );

    let default_narrow = menus::named("commit")
        .expect("commit menu")
        .render(Viewport { cols: 60, rows: 30 });
    expect_file!["snapshots/menu-60.txt"].assert_eq(&default_narrow.lines.join("\n"));
    assert_ne!(
        resized_text, default_narrow.lines,
        "resize retains switch and option state"
    );
    assert_eq!(
        test.acked_version(),
        Some(base_version),
        "resize is not an implicit ack"
    );
}

#[test]
fn the_argument_preview_follows_the_switches_and_options() {
    let mut menu = menus::named("commit").expect("commit menu");
    assert_eq!(menu.preview(), "git commit");

    assert!(menu.toggle_switch("-a"));
    assert_eq!(menu.preview(), "git commit --all");
    assert!(menu.toggle_switch("-n"));
    assert_eq!(menu.preview(), "git commit --all --no-verify");
    assert!(menu.toggle_switch("-a"));
    assert_eq!(menu.preview(), "git commit --no-verify");

    assert!(menu.set_option("=A", Some("Alice".to_string())));
    assert_eq!(menu.preview(), "git commit --no-verify --author=Alice");

    let tree = menu.render(Viewport {
        cols: 100,
        rows: 30,
    });
    assert!(
        tree.lines.iter().any(|line| line.contains("(--no-verify)")),
        "{:?}",
        tree.lines
    );
    assert!(
        tree.lines.iter().any(|line| line.contains("[x]")),
        "the switch marker is on: {:?}",
        tree.lines
    );
    assert!(
        tree.lines.iter().any(|line| line.ends_with("Alice")),
        "the option value is shown: {:?}",
        tree.lines
    );
}

#[test]
fn toggling_a_switch_updates_the_model_and_emits_a_preview_edit() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();
    let (descriptor, initial) = test.open_via_command("open.commit");
    test.ack();
    assert_eq!(descriptor.kind, ViewKind::Menu("menu.commit".to_string()));
    assert!(descriptor.capture, "menus capture every key");
    assert_eq!(descriptor.placement, Placement::Bottom);
    assert_eq!(descriptor.scope.as_str(), "menu.commit");
    assert!(
        initial.menu.is_some(),
        "view/render carries the structured menu model"
    );
    let prefix = test.press("-");
    assert!(prefix.effects.is_empty());
    let prefix_render = prefix.render.expect("the pending prefix re-renders");
    assert_eq!(prefix_render.pending, "-");
    test.ack();

    let toggled = test.press("a");
    assert!(toggled.effects.is_empty(), "{:?}", toggled.effects);
    let render = toggled.render.expect("a re-render");
    assert_eq!(render.pending, "", "completing the switch clears pending");
    assert!(
        render.edits.as_ref().is_some_and(|edits| !edits.is_empty()),
        "the preview line is sent as a line edit"
    );
    let menu = render.menu.as_ref().expect("the structured menu");
    match menu.item("-a") {
        Some(magit_lsp::menu::Item::Switch { on, .. }) => assert!(*on),
        other => panic!("expected the --all switch, got {other:?}"),
    }
    assert_eq!(menu.preview(), "git commit --all");
    assert!(menu_switch(&test, &descriptor.id, "-a"));
    assert_eq!(preview_line(&render).as_deref(), Some("git commit --all"));
    assert!(
        render
            .edits
            .expect("edits")
            .iter()
            .any(|edit| edit.lines.iter().any(|line| line.contains("[x]"))),
        "the rendered switch marker turns on"
    );
}

#[test]
fn setting_an_option_prompts_and_applies_the_value() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();
    let (_descriptor, _render) = test.open_via_command("open.commit");
    test.ack();

    test.ui().reply_text(Some("Alice".to_string()));
    let prefix = test.press_ui("=");
    let prefix_render = prefix.render.expect("the pending prefix re-renders");
    assert_eq!(prefix_render.pending, "=");
    test.ack();
    let outcome = test.press_ui("A");
    assert!(outcome.effects.is_empty(), "{:?}", outcome.effects);
    let render = outcome.render.expect("the option change re-renders");
    let menu = render.menu.as_ref().expect("the structured menu");
    match menu.item("=A") {
        Some(magit_lsp::menu::Item::Option { value, .. }) => {
            assert_eq!(value.as_deref(), Some("Alice"))
        }
        other => panic!("expected the author option, got {other:?}"),
    }
    assert_eq!(menu.preview(), "git commit --author=Alice");
    assert!(
        render.edits.expect("edits").iter().any(|edit| edit
            .lines
            .iter()
            .any(|line| line.contains("--author=Alice"))),
        "the preview and value appear in the edit"
    );

    let requests = test.ui().requests();
    assert_eq!(requests.len(), 1, "one prompt was asked");
    assert_eq!(requests[0].kind, magit_lsp::protocol::PromptKind::Text);
    assert_eq!(requests[0].title, "Override the author (--author=)");
    assert_eq!(requests[0].placeholder.as_deref(), Some("--author"));
}

#[test]
fn escape_q_and_ctrl_c_pop_the_menu_and_restore_the_status_keymap() {
    for key in ["Escape", "q", "ctrl+c"] {
        let (tmp, _repo) = RepoFixture::new()
            .commit("init", [("f.txt", TEN_LINES)])
            .build();
        let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
        test.ack();
        let (descriptor, _render) = test.open_via_command("open.commit");
        test.ack();

        let outcome = test.press(key);
        assert!(
            outcome.effects.iter().any(
                |effect| matches!(effect, Effect::PopView { view_id } if view_id == &descriptor.id)
            ),
            "{key} pops the menu: {:?}",
            outcome.effects
        );
        assert!(
            outcome
                .effects
                .iter()
                .any(|effect| matches!(effect, Effect::FocusView { view_id } if view_id == "v1")),
            "{key} returns focus to the status view"
        );
        let keymap = outcome.keymap.expect("the status keymap is re-sent");
        assert_eq!(keymap.view_id, "v1");
        assert_eq!(keymap.scope, "status");
        assert!(!keymap.capture);
        assert!(test.session().views().get(&descriptor.id).is_none());
        assert_eq!(test.view_ids(), vec!["v1".to_string()]);
    }
}

#[test]
fn an_unbound_menu_key_is_swallowed_with_a_hint() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();
    let (_descriptor, _render) = test.open_via_command("open.commit");
    test.ack();
    let before = tmp.git(&["status", "--porcelain"]);

    let outcome = test.press("z");
    assert_eq!(message_texts(&outcome.effects), vec!["Unbound key: z"]);
    assert!(outcome.render.is_none());
    assert_eq!(tmp.git(&["status", "--porcelain"]), before);
}

#[test]
fn menu_help_replaces_the_current_menu() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();
    let (commit, _render) = test.open_via_command("open.commit");
    test.ack();

    let replaced = test.press("?");
    let dispatch = replaced
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::PushView { descriptor } => Some(descriptor.clone()),
            _ => None,
        })
        .expect("the dispatch menu is pushed");
    assert_eq!(dispatch.kind, ViewKind::Menu("menu.dispatch".to_string()));
    assert!(
        replaced
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::PopView { view_id } if view_id == &commit.id)),
        "the old menu is popped: {:?}",
        replaced.effects
    );
    assert!(
        replaced
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::FocusView { view_id } if view_id == "v1")),
        "focus returns to status before the dispatch opens"
    );
    assert_eq!(test.view_ids(), vec!["v1".to_string(), dispatch.id.clone()]);
    assert!(test.session().views().get(&commit.id).is_none());

    let popped = test.press("q");
    assert!(popped
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::PopView { view_id } if view_id == &dispatch.id)));
    assert_eq!(test.view_ids(), vec!["v1".to_string()]);
    assert_eq!(popped.keymap.expect("keymap").view_id, "v1");
}

#[test]
fn opening_a_top_level_menu_from_a_menu_replaces_it() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();

    let (dispatch, _render) = test.open_via_command("open.dispatch");
    test.ack();

    // `c` on the dispatch is `open.commit`, which belongs to the status view:
    // the dispatch is popped and the commit menu takes its place.
    let replaced = test.press("c");
    let commit = replaced
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::PushView { descriptor } => Some(descriptor.clone()),
            _ => None,
        })
        .expect("the commit menu is pushed");
    assert_eq!(commit.kind, ViewKind::Menu("menu.commit".to_string()));
    assert!(replaced
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::PopView { view_id } if view_id == &dispatch.id)));
    assert_eq!(test.view_ids(), vec!["v1".to_string(), commit.id.clone()]);
}

#[test]
fn dispatch_dash_opens_the_revert_menu_under_the_vim_profile() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();

    // `?` opens the dispatch menu, where the vim profile binds revert to `-`.
    let help = test.press("?");
    let dispatch = help
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::PushView { descriptor } => Some(descriptor.clone()),
            _ => None,
        })
        .expect("the dispatch menu is pushed");
    assert_eq!(dispatch.kind, ViewKind::Menu("menu.dispatch".to_string()));

    // The bare `-` dispatches the revert action instead of starting an
    // argument prefix.
    let outcome = test.press("-");
    let revert = outcome
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::PushView { descriptor } => Some(descriptor.clone()),
            _ => None,
        })
        .expect("the revert menu is pushed");
    assert_eq!(revert.kind, ViewKind::Menu("menu.revert".to_string()));
    assert!(
        test.view_ids().contains(&revert.id),
        "the revert menu is open: {:?}",
        test.view_ids()
    );
    assert_eq!(
        test.keymap_notice().expect("the menu keymap").pending,
        "",
        "no argument-prefix state"
    );
}

#[test]
fn save_and_reset_args_restore_the_saved_switches() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();
    let (descriptor, _render) = test.open_via_command("open.commit");
    test.ack();

    test.press("-");
    test.press("a");
    let saved = test.invoke("menu.save-args");
    assert_eq!(message_texts(&saved.effects), vec!["Saved menu arguments"]);
    assert!(saved.render.is_some(), "saving re-renders");

    test.press("-");
    test.press("a");
    assert!(!menu_switch(&test, &descriptor.id, "-a"));

    let reset = test.invoke("menu.reset-args");
    assert_eq!(message_texts(&reset.effects), vec!["Reset menu arguments"]);
    assert!(menu_switch(&test, &descriptor.id, "-a"));
    let render = reset.render.expect("resetting re-renders");
    assert_eq!(render.menu.expect("menu").preview(), "git commit --all");
}

#[test]
fn pressing_a_set_option_again_clears_it_without_prompting() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();
    let (_descriptor, _render) = test.open_via_command("open.commit");
    test.ack();

    // Set `=A` with one queued text reply.
    test.ui().reply_text(Some("Alice".to_string()));
    test.press("=");
    let set = test.press_ui("A");
    let menu = set
        .render
        .expect("setting an option re-renders")
        .menu
        .expect("the structured menu");
    match menu.item("=A") {
        Some(magit_lsp::menu::Item::Option {
            value: Some(value), ..
        }) => assert_eq!(value, "Alice"),
        other => panic!("expected the set author option, got {other:?}"),
    }

    // Press `=A` again with no reply queued: if the code path prompted, the
    // scripted UI would error out and this line would panic.
    test.press("=");
    let clear = test.press_ui("A");
    let menu = clear
        .render
        .expect("clearing an option re-renders")
        .menu
        .expect("the structured menu");
    match menu.item("=A") {
        Some(magit_lsp::menu::Item::Option { value: None, .. }) => {}
        other => panic!("expected the cleared author option, got {other:?}"),
    }
    assert_eq!(menu.preview(), "git commit");
    assert_eq!(
        test.text(),
        menus::named("commit")
            .expect("commit menu")
            .render(WIDE_VIEWPORT)
            .lines,
        "the cleared menu renders like a fresh one"
    );

    // The clearing press asked no prompt at all.
    let requests = test.ui().requests();
    assert_eq!(
        requests.len(),
        1,
        "only the original set prompted: {requests:?}"
    );
}

#[test]
fn opening_a_menu_with_saved_args_initializes_and_restores_the_arguments() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();

    let saved = serde_json::json!({
        "saved_args": {
            "switches": ["-a"],
            "options": { "=A": "Alice" },
        }
    });
    let (descriptor, render) = test.open_view_with_args(
        "saved-menu",
        ViewKind::Menu("menu.commit".to_string()),
        Placement::Bottom,
        WIDE_VIEWPORT,
        &saved,
    );
    let menu = render.menu.as_ref().expect("the structured menu");
    match menu.item("-a") {
        Some(magit_lsp::menu::Item::Switch { on: true, .. }) => {}
        other => panic!("expected the saved --all switch on, got {other:?}"),
    }
    match menu.item("=A") {
        Some(magit_lsp::menu::Item::Option {
            value: Some(value), ..
        }) => assert_eq!(value, "Alice"),
        other => panic!("expected the saved author option, got {other:?}"),
    }
    assert_eq!(menu.preview(), "git commit --all --author=Alice");
    assert_eq!(
        test.menu(&descriptor.id).expect("the menu view").saved_args,
        magit_lsp::menu::Args {
            switches: vec!["-a".to_string()],
            options: [("=A".to_string(), "Alice".to_string())]
                .into_iter()
                .collect(),
        },
        "the open args also become the reset defaults"
    );

    // Change the arguments, then restore the ones the view was opened with.
    test.press("- a");
    assert!(
        !menu_switch(&test, &descriptor.id, "-a"),
        "toggling changes the saved argument"
    );
    let reset = test.invoke("menu.reset-args");
    assert_eq!(message_texts(&reset.effects), vec!["Reset menu arguments"]);
    assert!(menu_switch(&test, &descriptor.id, "-a"));
    let menu = test.menu(&descriptor.id).expect("the menu view");
    match menu.item("=A") {
        Some(magit_lsp::menu::Item::Option {
            value: Some(value), ..
        }) => assert_eq!(value, "Alice"),
        other => panic!("expected the restored author option, got {other:?}"),
    }
    assert_eq!(menu.preview(), "git commit --all --author=Alice");

    // Saving now stores the current arguments as the new reset defaults:
    // add `--no-verify`, save, then disturb everything and reset.
    test.press("- n");
    let save = test.invoke("menu.save-args");
    assert_eq!(message_texts(&save.effects), vec!["Saved menu arguments"]);
    test.press("- n");
    test.press("= A");
    let menu = test.menu(&descriptor.id).expect("the menu view");
    assert_eq!(menu.preview(), "git commit --all");
    let reset = test.invoke("menu.reset-args");
    let menu = reset
        .render
        .expect("resetting re-renders")
        .menu
        .expect("the structured menu");
    assert_eq!(
        menu.preview(),
        "git commit --all --no-verify --author=Alice",
        "reset restores the arguments saved after the open"
    );
}

#[test]
fn menu_tokens_decode_to_the_documented_types() {
    let tree = menus::named("commit")
        .expect("commit menu")
        .render(Viewport {
            cols: 100,
            rows: 30,
        });
    let data = semantic_tokens::encode_lines(&tree.lines, &tree.tokens);
    let roles = semantic_tokens::roles();
    let mut seen = Vec::new();
    for token in &data {
        seen.push(roles[token.token_type as usize].name);
    }
    for expected in [
        "heading", "heading", "key", "heading", "muted", "removed", "removed", "muted", "heading",
        "muted",
    ] {
        assert!(seen.contains(&expected), "missing {expected}: {seen:?}");
    }

    // The switch marker and the flag text change type when the switch is on.
    let mut menu = menus::named("commit").expect("commit menu");
    let flag_token = |menu: &Menu| {
        let tree = menu.render(Viewport {
            cols: 100,
            rows: 30,
        });
        let line = tree
            .lines
            .iter()
            .position(|line| line.contains("(--all)"))
            .expect("the --all flag line");
        let start = tree.lines[line].find("--all").expect("the --all text");
        tree.tokens
            .iter()
            .find(|token| token.line == line && token.start == start && token.length == 5)
            .expect("a token on the flag text")
            .token_type
            .clone()
    };
    assert_eq!(flag_token(&menu), "removed");

    menu.toggle_switch("-a");
    let tree = menu.render(Viewport {
        cols: 100,
        rows: 30,
    });
    let data = semantic_tokens::encode_lines(&tree.lines, &tree.tokens);
    let seen: Vec<&str> = data
        .iter()
        .map(|token| roles[token.token_type as usize].name)
        .collect();
    assert!(seen.contains(&"added"), "{seen:?}");
    assert!(seen.contains(&"added"), "{seen:?}");
    assert_eq!(flag_token(&menu), "added");
}

/// The token type covering `offset` bytes into the first line containing `text`.
fn token_at(tree: &magit_lsp::tree::Tree, text: &str, offset: usize) -> Option<String> {
    let line = tree.lines.iter().position(|line| line.contains(text))?;
    let start = tree.lines[line].find(text)? + offset;
    tree.tokens
        .iter()
        .find(|token| token.line == line && token.start == start)
        .map(|token| token.token_type.clone())
}

#[test]
fn a_pending_prefix_dims_items_that_cannot_complete_it() {
    let menu = menus::named("commit").expect("commit menu");
    let tree = menu.render_with_pending(
        Viewport {
            cols: 100,
            rows: 30,
        },
        &["-".to_string()],
    );

    // An option cannot follow `-`, so its whole key is disabled.
    assert_eq!(token_at(&tree, "=A", 0).as_deref(), Some("muted"));
    // A switch can: its `-` is the pending prefix and `a` is the ordinary key.
    assert_eq!(token_at(&tree, "-a", 0).as_deref(), Some("muted"));
    assert_eq!(token_at(&tree, "-a", 1).as_deref(), Some("key"));
    // An action cannot follow `-` either.
    assert_eq!(token_at(&tree, "  c  Commit", 2).as_deref(), Some("muted"));

    // With no pending steps every item is normal again.
    let normal = menu.render(Viewport {
        cols: 100,
        rows: 30,
    });
    assert_eq!(token_at(&normal, "=A", 0).as_deref(), Some("muted"));
}

#[test]
fn a_non_matching_key_keeps_pending_and_hints() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();
    let (descriptor, _render) = test.open_via_command("open.commit");
    test.ack();

    test.press("-");
    let before = tmp.git(&["status", "--porcelain"]);

    // `c` is an action, but with `-` pending only switches are live.
    let outcome = test.press("c");
    assert_eq!(message_texts(&outcome.effects), vec!["Unbound key: -c"]);
    assert!(outcome.render.is_none(), "the pending state is unchanged");
    assert_eq!(tmp.git(&["status", "--porcelain"]), before);
    let notice = test.keymap_notice().expect("the menu keymap");
    assert_eq!(notice.pending, "-", "a non-matching key keeps the prefix");
    assert!(test.session().views().get(&descriptor.id).is_some());
}

#[test]
fn backspace_pops_one_pending_step() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();
    let (descriptor, _render) = test.open_via_command("open.commit");
    test.ack();

    test.press("-");
    let popped = test.press("Backspace");
    assert!(popped.effects.is_empty(), "{:?}", popped.effects);
    let render = popped.render.expect("popping a step re-renders");
    assert_eq!(render.pending, "");
    assert!(
        test.session().views().get(&descriptor.id).is_some(),
        "the menu stays open"
    );
    let tree = test
        .session()
        .views()
        .get(&descriptor.id)
        .expect("view")
        .tree();
    assert_eq!(
        token_at(tree, "=A", 0).as_deref(),
        Some("muted"),
        "items are normal again"
    );
}

#[test]
fn backspace_with_empty_pending_does_nothing() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();
    let (descriptor, _render) = test.open_via_command("open.commit");
    test.ack();

    let outcome = test.press("Backspace");
    assert!(outcome.effects.is_empty(), "{:?}", outcome.effects);
    assert!(outcome.render.is_none(), "nothing changed");
    assert!(
        test.session().views().get(&descriptor.id).is_some(),
        "the menu stays open"
    );
    assert_eq!(test.keymap_notice().expect("the menu keymap").pending, "");
}

/// The descriptor pushed by the last key step, if it opened a view.
fn pushed_view(outcome: &magit_lsp::session::InvokeResult) -> Option<ViewDescriptor> {
    outcome.effects.iter().find_map(|effect| match effect {
        Effect::PushView { descriptor } => Some(descriptor.clone()),
        _ => None,
    })
}

#[test]
fn backspace_reopens_the_menu_a_submenu_replaced() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();
    let (dispatch, _render) = test.open_via_command("open.dispatch");
    test.ack();
    let before = test.menu(&dispatch.id).expect("the dispatch menu");

    // `F` opens the pull menu, replacing the dispatch menu.
    let replaced = test.press("F");
    let pull = pushed_view(&replaced).expect("the pull menu is pushed");
    assert_eq!(pull.kind, ViewKind::Menu("menu.pull".to_string()));
    assert!(
        replaced
            .effects
            .iter()
            .any(|effect| matches!(effect, Effect::PopView { view_id } if view_id == &dispatch.id)),
        "the dispatch menu is popped: {:?}",
        replaced.effects
    );
    assert_eq!(test.view_ids(), vec!["v1".to_string(), pull.id.clone()]);
    assert!(
        test.keymap_notice()
            .expect("the pull keymap")
            .live_keys
            .contains(&"Backspace".to_string()),
        "a submenu with a retained parent advertises Backspace"
    );

    // `Backspace` with nothing pending pops the submenu and reopens the menu
    // it replaced, with its prior state intact.
    let back = test.press("Backspace");
    let reopened = pushed_view(&back).expect("the dispatch menu is reopened");
    assert_eq!(reopened.kind, ViewKind::Menu("menu.dispatch".to_string()));
    assert!(back
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::PopView { view_id } if view_id == &pull.id)));
    assert_eq!(test.view_ids(), vec!["v1".to_string(), reopened.id.clone()]);
    assert_eq!(test.view_id(), reopened.id);
    assert_eq!(
        test.menu(&reopened.id).expect("the dispatch menu"),
        before,
        "pending, switches and arguments are intact"
    );
    assert_eq!(
        test.session()
            .views()
            .get(&reopened.id)
            .expect("view")
            .pending(),
        ""
    );
}

#[test]
fn backspace_restores_the_replaced_menu_with_its_switches() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();
    let (log, _render) = test.open_via_command("open.log");
    test.ack();

    // Turn ref decorations off, then replace the log menu with the dispatch.
    assert!(menu_switch(&test, &log.id, "-d"), "decorations start on");
    test.press("-d");
    assert!(!menu_switch(&test, &log.id, "-d"));
    let expected = test.menu(&log.id).expect("the log menu");

    let replaced = test.press("?");
    let dispatch = pushed_view(&replaced).expect("the dispatch menu is pushed");
    assert_eq!(dispatch.kind, ViewKind::Menu("menu.dispatch".to_string()));
    assert!(replaced
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::PopView { view_id } if view_id == &log.id)));

    let back = test.press("Backspace");
    let reopened = pushed_view(&back).expect("the log menu is reopened");
    assert_eq!(reopened.kind, ViewKind::Menu("menu.log".to_string()));
    assert_eq!(test.view_ids(), vec!["v1".to_string(), reopened.id.clone()]);
    assert_eq!(
        test.menu(&reopened.id).expect("the log menu"),
        expected,
        "the switches and arguments survive the return"
    );

    // A menu that replaced nothing ignores Backspace.
    let again = test.press("Backspace");
    assert!(again.effects.is_empty(), "{:?}", again.effects);
    assert!(again.render.is_none());
}

#[test]
fn backspace_keeps_a_restored_menu_expanded() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    let (rebase, initial) = test.open_view(
        "m1",
        ViewKind::Menu("menu.rebase".to_string()),
        Placement::Bottom,
        Viewport { cols: 80, rows: 10 },
    );
    let initial_text = initial.text.expect("the collapsed menu renders text");
    assert!(
        initial_text
            .iter()
            .any(|line| line.contains("arguments hidden (press -)")),
        "the tall menu opens collapsed: {initial_text:?}"
    );
    test.ack();

    // A bare `-` expands the Arguments section.
    let expanded = test.press("-");
    assert!(expanded.render.is_some(), "expanding re-renders");
    assert!(
        test.text().iter().any(|line| line == " Arguments"),
        "the Arguments section is shown: {:?}",
        test.text()
    );

    // `?` replaces the expanded menu with the dispatch menu.
    let replaced = test.press("?");
    let dispatch = pushed_view(&replaced).expect("the dispatch menu is pushed");
    assert!(replaced
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::PopView { view_id } if view_id == &rebase.id)));

    // `Backspace` reopens the rebase menu with its arguments still expanded.
    let back = test.press("Backspace");
    let reopened = pushed_view(&back).expect("the rebase menu is reopened");
    assert_eq!(reopened.kind, ViewKind::Menu("menu.rebase".to_string()));
    assert!(back
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::PopView { view_id } if view_id == &dispatch.id)));
    assert!(
        test.text().iter().any(|line| line == " Arguments"),
        "the restored menu stays expanded: {:?}",
        test.text()
    );
    assert!(
        test.text()
            .iter()
            .all(|line| !line.contains("arguments hidden")),
        "the hint stays gone: {:?}",
        test.text()
    );
}

#[test]
fn backspace_with_a_pending_step_in_a_submenu_pops_only_the_step() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();
    let (dispatch, _render) = test.open_via_command("open.dispatch");
    test.ack();
    let replaced = test.press("F");
    let pull = pushed_view(&replaced).expect("the pull menu is pushed");
    assert!(replaced
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::PopView { view_id } if view_id == &dispatch.id)));

    test.press("-");
    assert_eq!(test.keymap_notice().expect("the pull keymap").pending, "-");
    let popped = test.press("Backspace");
    assert!(popped.effects.is_empty(), "{:?}", popped.effects);
    assert!(popped.opened.is_empty(), "no menu is reopened");
    let render = popped.render.expect("popping a step re-renders");
    assert_eq!(render.pending, "");
    assert_eq!(test.view_ids(), vec!["v1".to_string(), pull.id.clone()]);
    assert_eq!(test.keymap_notice().expect("the pull keymap").pending, "");
}

#[test]
fn q_in_a_submenu_still_closes_to_the_document_view() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();
    let (dispatch, _render) = test.open_via_command("open.dispatch");
    test.ack();
    let replaced = test.press("F");
    let pull = pushed_view(&replaced).expect("the pull menu is pushed");
    assert!(replaced
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::PopView { view_id } if view_id == &dispatch.id)));

    let closed = test.press("q");
    assert!(closed
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::PopView { view_id } if view_id == &pull.id)));
    assert!(
        closed
            .effects
            .iter()
            .all(|effect| !matches!(effect, Effect::PushView { .. })),
        "closing never reopens the replaced menu: {:?}",
        closed.effects
    );
    assert_eq!(test.view_ids(), vec!["v1".to_string()]);
    assert_eq!(closed.keymap.expect("keymap").view_id, "v1");
}

#[test]
fn the_keymap_reports_pending_and_live_keys() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();
    let (_descriptor, _render) = test.open_via_command("open.commit");
    test.ack();

    let notice = test.keymap_notice().expect("the menu keymap");
    assert_eq!(notice.pending, "");
    assert!(notice.live_keys.contains(&"c".to_string()));
    assert!(notice.live_keys.contains(&"-a".to_string()));
    assert!(!notice.live_keys.contains(&"Backspace".to_string()));

    test.press("-");
    let notice = test.keymap_notice().expect("the menu keymap");
    assert_eq!(notice.pending, "-");
    assert!(notice.live_keys.contains(&"-a".to_string()));
    assert!(!notice.live_keys.contains(&"c".to_string()));
    assert!(notice.live_keys.contains(&"Backspace".to_string()));
}

#[test]
fn the_registry_exposes_open_commit_and_the_menu_commands() {
    use magit_lsp::commands::{registry, CommandStatus};
    for id in [
        "open.commit",
        "open.dispatch",
        "menu.save-args",
        "menu.reset-args",
    ] {
        let command = registry()
            .get(id)
            .unwrap_or_else(|| panic!("{id} is registered"));
        assert_eq!(
            command.status,
            CommandStatus::Implemented,
            "{id} is implemented"
        );
    }

    // A menu action's status mirrors its registry status, so a menu item can
    // never report a state the registry does not know about.
    let menu = menus::named("commit").expect("commit menu");
    for key in ["e", "f", "a"] {
        let item = menu.item(key).expect("commit menu item");
        let magit_lsp::menu::Item::Action { command, .. } = item else {
            panic!("{key} is an action");
        };
        let registered = registry()
            .get(command)
            .unwrap_or_else(|| panic!("{command} is registered"));
        match &registered.status {
            CommandStatus::Implemented => {
                assert_eq!(item.status(), &MenuStatus::Implemented);
            }
            CommandStatus::Planned { roadmap_id } => assert_eq!(
                item.status(),
                &MenuStatus::Planned {
                    roadmap_id: roadmap_id.to_string()
                }
            ),
        }
    }
}

#[test]
fn opening_commit_then_dispatch_menus_answers_tokens_for_each_tree() {
    magit_lsp_test_support::cargo_server_binary!();
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let mut server = TestServer::spawn(&[]);
    let initialized = server.initialize(json!({}));
    assert!(initialized["error"].is_null(), "{initialized}");
    let legend = &initialized["result"]["capabilities"]["semanticTokensProvider"]["legend"];
    let token_types: Vec<String> = legend["tokenTypes"]
        .as_array()
        .expect("semantic token legend")
        .iter()
        .map(|value| value.as_str().expect("token type").to_string())
        .collect();

    server.send(json!({
        "jsonrpc": "2.0", "id": 2, "method": "view/open",
        "params": {
            "kind": "status",
            "args": {"repo_path": tmp.path().to_string_lossy()},
            "viewport": {"cols": 80, "rows": 24},
        },
    }));
    let opened = server.response_with_id(2);
    let status_id = opened["result"]["id"]
        .as_str()
        .expect("status view id")
        .to_string();

    // Opening is asynchronous: poll the server-owned render until the acquired
    // status text replaces the loading placeholder, as in tests/semantic_tokens.rs.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let mut resync_id = 3;
    loop {
        assert!(
            std::time::Instant::now() < deadline,
            "status view {status_id} did not publish acquired contents"
        );
        server.send(
            json!({"jsonrpc":"2.0","id":resync_id,"method":"view/resync",
            "params":{"viewId":status_id}}),
        );
        let resync = server.response_with_id(resync_id);
        let lines = resync["result"]["text"]
            .as_array()
            .unwrap_or_else(|| panic!("status resync: {resync}"));
        if !lines.is_empty()
            && !lines.iter().any(|line| {
                line.as_str()
                    .is_some_and(|line| line.contains("Loading repository status"))
            })
        {
            break;
        }
        resync_id += 1;
    }

    let mut request_id = 100;
    let mut assert_menu_tokens = |server: &mut TestServer, command: &str| {
        server.send(
            json!({"jsonrpc":"2.0","id":request_id,"method":"view/invoke",
            "params":{"viewId":status_id,"command":command}}),
        );
        let response = server.response_with_id(request_id);
        request_id += 1;
        let menu = response["result"]["effects"]
            .as_array()
            .unwrap_or_else(|| panic!("{command} effects: {response}"))
            .iter()
            .find(|effect| effect["type"] == json!("pushView"))
            .unwrap_or_else(|| panic!("{command} pushes a menu: {response}"));
        let menu_id = menu["descriptor"]["id"]
            .as_str()
            .expect("menu id")
            .to_string();
        let menu_uri = menu["descriptor"]["uri"].as_str().expect("menu uri");

        server.send(json!({"jsonrpc":"2.0","id":request_id,
            "method":"textDocument/semanticTokens/full",
            "params":{"textDocument":{"uri":menu_uri}}}));
        let tokens = server.response_with_id(request_id);
        request_id += 1;
        let data = tokens["result"]["data"].as_array().unwrap_or_else(|| {
            panic!("{command} ({menu_id}) returned no token data on first open: {tokens}")
        });
        assert!(
            !data.is_empty(),
            "{command} ({menu_id}) returned empty tokens on first open: {tokens}"
        );
        let emitted: Vec<&str> = data
            .chunks(5)
            .map(|token| token_types[token[3].as_u64().expect("token type") as usize].as_str())
            .collect();
        for role in ["heading", "key"] {
            assert!(
                emitted.contains(&role),
                "{command} ({menu_id}) did not emit {role} on first open: {emitted:?}"
            );
        }
    };

    assert_menu_tokens(&mut server, "open.commit");
    assert_menu_tokens(&mut server, "open.dispatch");
}

/// Resync `view_id` and return its version plus rendered text lines.
fn resync_view(server: &mut TestServer, view_id: &str, request_id: i64) -> (u64, Vec<String>) {
    server.send(
        json!({"jsonrpc":"2.0","id":request_id,"method":"view/resync",
        "params":{"viewId":view_id}}),
    );
    let resync = server.response_with_id(request_id);
    let version = resync["result"]["version"]
        .as_u64()
        .unwrap_or_else(|| panic!("{view_id} version: {resync}"));
    let lines = resync["result"]["text"]
        .as_array()
        .unwrap_or_else(|| panic!("{view_id} resync: {resync}"))
        .iter()
        .map(|line| line.as_str().expect("view line").to_string())
        .collect();
    (version, lines)
}

/// The semantic role covering the `--all` flag text in `lines`.
fn menu_flag_role(
    server: &mut TestServer,
    menu_uri: &str,
    token_types: &[String],
    lines: &[String],
    request_id: i64,
) -> String {
    let line = lines
        .iter()
        .position(|line| line.contains("(--all)"))
        .unwrap_or_else(|| panic!("the --all flag line: {lines:?}"));
    let start = lines[line].find("--all").expect("the --all text") as u64;

    server.send(json!({"jsonrpc":"2.0","id":request_id,
        "method":"textDocument/semanticTokens/full",
        "params":{"textDocument":{"uri":menu_uri}}}));
    let tokens = server.response_with_id(request_id);
    let data = tokens["result"]["data"]
        .as_array()
        .unwrap_or_else(|| panic!("semantic tokens for {menu_uri}: {tokens}"));
    // The wire data is delta-encoded: `deltaLine` then `deltaStart` relative to
    // the previous token on the same line.
    let mut abs_line = 0u64;
    let mut abs_start = 0u64;
    for token in data.chunks(5) {
        let delta_line = token[0].as_u64().expect("delta line");
        let delta_start = token[1].as_u64().expect("delta start");
        if delta_line == 0 {
            abs_start += delta_start;
        } else {
            abs_line += delta_line;
            abs_start = delta_start;
        }
        if abs_line == line as u64 && abs_start == start && token[2].as_u64() == Some(5) {
            return token_types[token[3].as_u64().expect("token type") as usize].clone();
        }
    }
    panic!("a token covering --all on line {line}: {data:?}");
}

#[test]
fn toggling_a_commit_menu_switch_flips_its_token_role_on_the_next_request() {
    magit_lsp_test_support::cargo_server_binary!();
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let mut server = TestServer::spawn(&[]);
    let initialized = server.initialize(json!({}));
    assert!(initialized["error"].is_null(), "{initialized}");
    let legend = &initialized["result"]["capabilities"]["semanticTokensProvider"]["legend"];
    let token_types: Vec<String> = legend["tokenTypes"]
        .as_array()
        .expect("semantic token legend")
        .iter()
        .map(|value| value.as_str().expect("token type").to_string())
        .collect();

    server.send(json!({
        "jsonrpc": "2.0", "id": 2, "method": "view/open",
        "params": {
            "kind": "status",
            "args": {"repo_path": tmp.path().to_string_lossy()},
            // Tall enough that the commit menu opens with its Arguments
            // section expanded, as the existing token test renders it.
            "viewport": {"cols": 100, "rows": 30},
        },
    }));
    let opened = server.response_with_id(2);
    let status_id = opened["result"]["id"]
        .as_str()
        .expect("status view id")
        .to_string();

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    let mut resync_id = 3;
    loop {
        assert!(
            std::time::Instant::now() < deadline,
            "status view {status_id} did not publish acquired contents"
        );
        server.send(
            json!({"jsonrpc":"2.0","id":resync_id,"method":"view/resync",
            "params":{"viewId":status_id}}),
        );
        let resync = server.response_with_id(resync_id);
        let lines = resync["result"]["text"]
            .as_array()
            .unwrap_or_else(|| panic!("status resync: {resync}"));
        if !lines.is_empty()
            && !lines.iter().any(|line| {
                line.as_str()
                    .is_some_and(|line| line.contains("Loading repository status"))
            })
        {
            break;
        }
        resync_id += 1;
    }

    server.send(json!({"jsonrpc":"2.0","id":100,"method":"view/invoke",
        "params":{"viewId":status_id,"command":"open.commit"}}));
    let response = server.response_with_id(100);
    let menu = response["result"]["effects"]
        .as_array()
        .unwrap_or_else(|| panic!("open.commit effects: {response}"))
        .iter()
        .find(|effect| effect["type"] == json!("pushView"))
        .expect("open.commit pushes a menu");
    let menu_id = menu["descriptor"]["id"]
        .as_str()
        .expect("menu id")
        .to_string();
    let menu_uri = menu["descriptor"]["uri"]
        .as_str()
        .expect("menu uri")
        .to_string();

    // A Plain presentation routes renders into its document instead of sending
    // `view/render`, so the menu's version comes from the server-owned resync.
    let (mut version, lines) = resync_view(&mut server, &menu_id, 200);
    server.send(json!({"jsonrpc":"2.0","method":"view/rendered",
        "params":{"viewId":menu_id,"version":version}}));
    assert_eq!(
        menu_flag_role(&mut server, &menu_uri, &token_types, &lines, 201),
        "removed",
        "the off flag carries the removed role"
    );

    // Toggle `-a`: `-` starts the prefix and `a` completes the switch. The
    // toggle re-renders the menu; acking the new render must make the next
    // request resolve the new tree instead of the acknowledged old one.
    for (id, key) in [(300, "-"), (301, "a")] {
        server.send(json!({"jsonrpc":"2.0","id":id,"method":"view/key",
            "params":{"viewId":menu_id,"version":version,"key":key,
                "editorMode":"normal","cursor":{"line":0,"column":0}}}));
        let response = server.response_with_id(id);
        assert!(response["error"].is_null(), "pressing {key}: {response}");
    }
    let (next_version, lines) = resync_view(&mut server, &menu_id, 202);
    assert!(
        next_version > version,
        "the toggle re-renders the menu: {version} -> {next_version}"
    );
    version = next_version;
    server.send(json!({"jsonrpc":"2.0","method":"view/rendered",
        "params":{"viewId":menu_id,"version":version}}));
    assert_eq!(
        menu_flag_role(&mut server, &menu_uri, &token_types, &lines, 203),
        "added",
        "the next request reflects the toggled switch"
    );
}

#[test]
fn log_menu_reflog_current_opens_the_reflog_view_while_other_variants_stay_planned() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .commit("tip", [("f.txt", "tip\n")])
        .build();
    let base = tmp.git(&["rev-parse", "HEAD^"]).trim().to_string();
    let tip = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();

    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();
    let (_log, _render) = test.open_via_command("open.log");
    test.ack();

    // The other reflog variants keep their Planned guard.
    for (key, label) in [("O", "other"), ("H", "HEAD")] {
        let outcome = test.press(key);
        assert_eq!(
            message_texts(&outcome.effects),
            vec![format!("Not implemented yet: {label} (roadmap R-5.1)")],
            "{key} stays planned-guarded"
        );
    }

    let opened = test.press("r");
    assert!(
        message_texts(&opened.effects).is_empty(),
        "r opens the view without a message: {:?}",
        opened.effects
    );
    let reflog = opened
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::PushView { descriptor } => Some(descriptor.clone()),
            _ => None,
        })
        .expect("r pushes the reflog view");
    assert_eq!(reflog.kind, ViewKind::Other("reflog".to_string()));
    let rows: Vec<&str> = test
        .tree_of(&reflog.id)
        .nodes
        .iter()
        .filter_map(|node| node.commit.as_deref())
        .collect();
    assert_eq!(
        rows,
        vec![tip.as_str(), base.as_str()],
        "one row per HEAD reflog entry"
    );
}

/// Reflog push effects with no view pushed, and exactly one Warn naming `state`.
fn assert_reflog_warning(effects: &[Effect], state: &str) {
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::PushView { .. })),
        "no reflog view is pushed: {effects:?}"
    );
    let warns: Vec<&str> = effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Message { level, text, .. }
                if *level == magit_lsp::protocol::MessageLevel::Warn =>
            {
                Some(text.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(warns.len(), 1, "one warning: {effects:?}");
    assert!(
        warns[0].contains(state),
        "the warning names {state}: {warns:?}"
    );
}

#[test]
fn log_menu_reflog_current_lists_only_the_current_branchs_reflog() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .build();
    let base = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();

    tmp.git(&["checkout", "-q", "-b", "other"]);
    std::fs::write(tmp.path().join("f.txt"), "other\n").unwrap();
    tmp.git(&["commit", "-q", "-am", "other commit"]);
    let other = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();
    tmp.git(&["checkout", "-q", "main"]);

    let (mut test, _initial) = TestSession::open_status_at(&tmp, Profile::Vim, WIDE_VIEWPORT);
    test.ack();
    let (_log, _render) = test.open_via_command("open.log");
    test.ack();

    let opened = test.press("r");
    assert!(
        message_texts(&opened.effects).is_empty(),
        "r opens the view without a message: {:?}",
        opened.effects
    );
    let reflog = opened
        .effects
        .iter()
        .find_map(|effect| match effect {
            Effect::PushView { descriptor } => Some(descriptor.clone()),
            _ => None,
        })
        .expect("r pushes the reflog view");
    let rows: Vec<&str> = test
        .tree_of(&reflog.id)
        .nodes
        .iter()
        .filter_map(|node| node.commit.as_deref())
        .collect();
    assert_eq!(
        rows,
        vec![base.as_str()],
        "only the checked-out branch's own movement, no checkout rows or other-branch commits"
    );
    assert!(
        !rows.contains(&other.as_str()),
        "the other branch's commit is absent: {rows:?}"
    );

    // A direct no-argument open still renders HEAD's own reflog, which here
    // carries the checkout entries and the other branch's commit.
    test.open_view(
        "reflog-head",
        ViewKind::Other("reflog".to_string()),
        Placement::Main,
        WIDE_VIEWPORT,
    );
    let head_rows: Vec<&str> = test
        .tree_of("reflog-head")
        .nodes
        .iter()
        .filter_map(|node| node.commit.as_deref())
        .collect();
    assert!(
        head_rows.contains(&other.as_str()),
        "a no-argument open still renders HEAD: {head_rows:?}"
    );
}

#[test]
fn log_reflog_current_warns_without_a_view_when_head_is_detached_or_unborn() {
    let (detached, _repo) = RepoFixture::new()
        .commit("base", [("f.txt", "base\n")])
        .detached()
        .build();
    let (mut test, _initial) = TestSession::open_status_at(&detached, Profile::Vim, WIDE_VIEWPORT);
    test.ack();
    assert_reflog_warning(&test.invoke("log.reflog-current").effects, "detached");

    let (unborn, _repo) = RepoFixture::new().unborn().build();
    let (mut test, _initial) = TestSession::open_status_at(&unborn, Profile::Vim, WIDE_VIEWPORT);
    test.ack();
    assert_reflog_warning(&test.invoke("log.reflog-current").effects, "unborn");
}
