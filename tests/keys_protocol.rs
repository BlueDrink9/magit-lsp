//! `view/key`, chords, capture and `view/keymap` (R-2.3), in process.

use magit_lsp_test_support as common;

use common::*;
use magit_lsp::config::{BindingSpec, Config, Profile};
use magit_lsp::errors;
use magit_lsp::keyhandler::{self, MenuResolution, PendingChord, Resolution};
use magit_lsp::keymap::EditorMode;
use magit_lsp::keys::KeyChord;
use magit_lsp::protocol::{Cursor, Effect, MessageLevel, Selection};

#[test]
fn serialized_activation_keeps_menu_prefix_error_and_close_semantics() {
    let menu = magit_lsp::menus::named("commit").unwrap();
    let wire = serde_json::to_value(&menu).unwrap();
    let row = wire["groups"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|group| group["items"].as_array().unwrap())
        .find(|item| item["key"] == "-a")
        .unwrap();
    let steps = row["activationSteps"].as_array().unwrap();
    let keys = vec!["-a".to_string()];
    let mut pending = Vec::new();
    assert_eq!(
        keyhandler::resolve_menu(&mut pending, steps[0].as_str().unwrap(), &keys),
        MenuResolution::Pending
    );
    assert_eq!(
        keyhandler::resolve_menu(&mut pending, "x", &keys),
        MenuResolution::Unbound { chord: "-x".into() }
    );
    assert_eq!(pending, vec!["-"]);
    assert_eq!(
        keyhandler::resolve_menu(&mut pending, steps[1].as_str().unwrap(), &keys),
        MenuResolution::Complete("-a".into())
    );
    assert!(pending.is_empty());
    keyhandler::resolve_menu(&mut pending, steps[0].as_str().unwrap(), &keys);
    assert_eq!(
        keyhandler::resolve_menu(&mut pending, "Escape", &keys),
        MenuResolution::Pop
    );
    assert!(pending.is_empty());
}

#[test]
fn key_s_stages_the_hunk_like_invoke() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    let (mut test, _initial) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    let line = test.goto_marker("f.txt", '+');

    let outcome = test.press("s");
    assert!(outcome.effects.is_empty(), "{:?}", outcome.effects);
    let render = outcome.render.expect("view/key renders like view/invoke");
    assert_eq!(render.version, 2);
    assert!(
        render.edits.as_ref().is_some_and(|edits| !edits.is_empty()),
        "staging changes the rendered text"
    );
    assert_eq!(hunk_count(&cached_diff(tmp.path())), 1);

    // `view/invoke` reaches the same code path.
    let invoked = test.invoke_at("status.unstage", Cursor { line, column: 0 });
    assert!(invoked.effects.is_empty(), "{:?}", invoked.effects);
    assert_eq!(cached_diff(tmp.path()), "");
}

#[test]
fn chords_keep_pending_until_a_complete_match() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    let (mut test, _initial) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    test.set_cursor(Cursor { line: 0, column: 0 });

    // `g` opens a chord: no effects, no render.
    let pending = test.press("g");
    assert!(pending.effects.is_empty(), "{:?}", pending.effects);
    assert!(pending.render.is_none());

    // `r` completes `g r`, which is `common.refresh` in the vim profile.
    let refreshed = test.press("r");
    assert!(refreshed.effects.is_empty(), "{:?}", refreshed.effects);
    assert!(refreshed.render.is_some(), "refresh re-renders");

    // `g` then an unbound key passes the whole chord through.
    test.press("g");
    let unbound = test.press("Q");
    assert_eq!(
        unbound.effects,
        vec![Effect::PassThrough {
            key: "g Q".to_string()
        }]
    );
}

#[test]
fn unbound_key_in_a_non_capture_view_passes_through() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let (mut test, _initial) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    test.set_cursor(Cursor { line: 0, column: 0 });

    let outcome = test.press("Q");
    assert_eq!(
        outcome.effects,
        vec![Effect::PassThrough {
            key: "Q".to_string()
        }]
    );
    assert!(outcome.render.is_none());
}

#[test]
fn menu_pending_steps_survive_non_matches_and_pop_on_backspace() {
    let keys = vec![
        "c".to_string(),
        "-a".to_string(),
        "=A".to_string(),
        "g l".to_string(),
    ];
    let mut pending = Vec::new();

    assert_eq!(
        keyhandler::resolve_menu(&mut pending, "-", &keys),
        MenuResolution::Pending
    );
    assert_eq!(pending, vec!["-".to_string()]);

    // A key that cannot follow `-` is swallowed and leaves the prefix alone.
    assert_eq!(
        keyhandler::resolve_menu(&mut pending, "c", &keys),
        MenuResolution::Unbound {
            chord: "-c".to_string()
        }
    );
    assert_eq!(pending, vec!["-".to_string()]);

    assert_eq!(
        keyhandler::resolve_menu(&mut pending, "a", &keys),
        MenuResolution::Complete("-a".to_string())
    );
    assert!(pending.is_empty());

    // Backspace with nothing pending is a no-op, not a close.
    assert_eq!(
        keyhandler::resolve_menu(&mut pending, "Backspace", &keys),
        MenuResolution::Ignored
    );

    // A chord prefix collects, then completes.
    assert_eq!(
        keyhandler::resolve_menu(&mut pending, "g", &keys),
        MenuResolution::Pending
    );
    assert_eq!(pending, vec!["g".to_string()]);
    assert_eq!(
        keyhandler::resolve_menu(&mut pending, "l", &keys),
        MenuResolution::Complete("g l".to_string())
    );
    assert!(pending.is_empty());
}

#[test]
fn capture_mode_swallows_an_unbound_key_with_a_hint() {
    let config = Config {
        profile: Profile::Vim,
        ..Default::default()
    };
    let maps = TestSession::validate_keymaps(&config);
    let map = maps.get("status").expect("status keymap");

    let mut pending = PendingChord::default();
    assert_eq!(
        keyhandler::resolve(Some(map), &mut pending, "g", EditorMode::Normal, true).unwrap(),
        Resolution::Pending
    );
    assert_eq!(
        keyhandler::resolve(Some(map), &mut pending, "Q", EditorMode::Normal, true).unwrap(),
        Resolution::Swallow {
            chord: "g Q".to_string()
        }
    );
}

#[test]
fn cancel_passes_through_a_selection_and_is_a_noop_without_one() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    let (mut test, _initial) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    let line = test.goto_marker("f.txt", '+');
    let cursor = Cursor { line, column: 0 };

    let with_selection = test.press_full(
        "Escape",
        EditorMode::Normal,
        cursor,
        Some(Selection {
            start_line: cursor.line,
            end_line: cursor.line,
        }),
    );
    assert_eq!(
        with_selection.effects,
        vec![Effect::PassThrough {
            key: "Escape".to_string()
        }]
    );

    let without = test.press("Escape");
    assert!(without.effects.is_empty(), "{:?}", without.effects);
}

#[test]
fn visual_only_bindings_are_ignored_in_normal_mode_and_get_the_selection() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    let mut config = Config {
        profile: Profile::Vim,
        ..Default::default()
    };
    config
        .keys
        .scopes
        .entry("status".to_string())
        .or_default()
        .commands
        .insert(
            "stage".to_string(),
            BindingSpec {
                keys: vec![KeyChord::parse("v").unwrap()],
                modes: vec![EditorMode::Visual],
            },
        );

    let mut test = TestSession::with_config(tmp.path().to_string_lossy(), config);
    test.open_status_view(STATUS_VIEWPORT);
    test.ack();

    let line = test.goto_text("f.txt", "NEW line");
    assert_eq!(test.tree().line_nodes[line].marker, Some('+'));
    let normal = test.press("v");
    assert_eq!(
        normal.effects,
        vec![Effect::PassThrough {
            key: "v".to_string()
        }],
        "a visual-only binding must be ignored in normal mode"
    );
    assert_eq!(cached_diff(tmp.path()), "", "nothing may be staged");

    let visual = test.press_visual(line, line, "v");
    assert!(visual.effects.is_empty(), "{:?}", visual.effects);
    let cached = cached_diff(tmp.path());
    assert!(cached.contains("+NEW line"), "got: {cached}");
    assert!(!cached.contains("line3 CHANGED"), "got: {cached}");
}

#[test]
fn a_stale_version_resolves_by_identity_not_by_line_index() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    let (mut test, _initial) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    test.goto_marker("f.txt", '+');

    // The hunk behind the cursor changes after the view was acked.
    write(
        &tmp.path().join("f.txt"),
        &standard_changes().replace("line3 CHANGED", "line3 DIFFERENT"),
    );

    let outcome = test.press("s");
    assert_eq!(
        outcome.effects,
        vec![Effect::message(MessageLevel::Warn, errors::HUNK_CHANGED)]
    );
    assert_eq!(cached_diff(tmp.path()), "", "nothing may be staged");
}

#[test]
fn dispatch_text_mode_targets_nearest_document_through_stacked_menus() {
    use magit_lsp::view::{Placement, ViewKind, ViewMode};

    for stacked in [false, true] {
        let (tmp, _repo) = RepoFixture::new()
            .commit("init", [("base.txt", "base\n")])
            .build();
        let (mut test, _) = TestSession::open_status(&tmp, Profile::Vim);
        test.ack();
        let (document, initial) = test.open_view(
            "nearest",
            ViewKind::Status,
            Placement::Main,
            STATUS_VIEWPORT,
        );
        test.ack();
        let text = test.text();
        if stacked {
            test.open_view(
                "commit-menu",
                ViewKind::Menu("menu.commit".into()),
                Placement::Float,
                STATUS_VIEWPORT,
            );
            test.ack();
        }
        test.open_view(
            "dispatch",
            ViewKind::Menu("menu.dispatch".into()),
            Placement::Float,
            STATUS_VIEWPORT,
        );
        test.ack();

        let result = test.press("ctrl+t");
        let render = result.render.expect("document mode render");
        assert_eq!(render.view_id, document.id);
        assert_eq!(render.mode, ViewMode::Text);
        assert_eq!(render.version, initial.version + 1);
        let body = render.text.clone().expect("document mode full text");
        assert!(render.edits.is_none());
        assert!(
            body.first()
                .is_some_and(|line| line.contains("ctrl+t exit text mode")),
            "entering text mode publishes the exit hint, got {body:?}"
        );
        assert_eq!(test.view_ids(), vec!["v1", "nearest"]);
        let after = test.text();
        assert_eq!(after.len(), text.len());
        assert_eq!(after[0], body[0]);
        assert_eq!(&after[1..], &text[1..]);
        let discovery = result.keymap.expect("document mode discovery");
        assert_eq!(discovery.view_id, document.id);
        assert_eq!(discovery.mode, ViewMode::Text);
        assert!(!discovery.capture);
        assert_eq!(discovery.bindings.len(), 1);
        assert_eq!(discovery.bindings[0].command, "common.toggle-text-mode");
        test.focus("v1");
        assert_eq!(test.keymap_notice().unwrap().mode, ViewMode::Interactive);
    }
}

#[test]
fn dispatch_without_document_refuses_without_mutating_menu() {
    use magit_lsp::view::{Placement, ViewKind};

    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("base.txt", "base\n")])
        .build();
    let mut test = TestSession::new(tmp.path().to_string_lossy(), Profile::Vim);
    test.open_view(
        "dispatch",
        ViewKind::Menu("menu.dispatch".into()),
        Placement::Float,
        STATUS_VIEWPORT,
    );
    test.ack();
    let views = test.view_ids();
    let text = test.text();
    let menu = test.menu("dispatch");
    let discovery = test.keymap_notice();
    let result = test.press("ctrl+t");
    assert_eq!(
        result.effects,
        vec![Effect::message(
            MessageLevel::Info,
            "Not available in this view"
        )]
    );
    assert!(result.render.is_none());
    assert_eq!(test.view_ids(), views);
    assert_eq!(test.text(), text);
    assert_eq!(test.menu("dispatch"), menu);
    assert_eq!(test.keymap_notice(), discovery);
}

#[test]
fn menu_help_and_cancel_remain_view_local() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("base.txt", "base\n")])
        .build();
    let (mut test, _) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    let (commit, _) = test.open_via_command("open.commit");
    test.ack();
    let help = test.press("?");
    assert!(help
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::PushView { .. })));
    assert_eq!(test.menu(test.view_id()).unwrap().id, "dispatch");
    assert!(!test.view_ids().contains(&commit.id));
    assert_eq!(test.view_ids().len(), 2);
    test.ack();
    test.invoke("common.cancel");
    assert_eq!(test.view_ids(), vec!["v1"]);
    test.open_via_command("open.commit");
    test.ack();
    test.invoke("common.quit");
    assert_eq!(test.view_ids(), vec!["v1"]);
}

#[test]
fn non_positional_keys_and_menu_options_ignore_obsolete_render_versions() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("base.txt", "base\n")])
        .build();
    let (mut test, initial) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    write(&tmp.path().join("new.txt"), "new file\n");
    test.refresh().expect("advance render");
    std::fs::remove_file(tmp.path().join("new.txt")).unwrap();
    test.ack();
    let prefix = test.press_at_version("g", initial.version);
    assert!(prefix.effects.is_empty());
    let refresh = test.press_at_version("r", initial.version);
    assert!(refresh.effects.is_empty(), "{:?}", refresh.effects);
    assert!(refresh.render.is_some());
    let menu = test.press_at_version("c", 0);
    assert!(menu
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::PushView { .. })));
    test.ack();
    let pending = test.press_at_version("-", u64::MAX);
    assert!(pending.effects.is_empty(), "{:?}", pending.effects);
    assert!(pending.render.is_some());
    test.ack();
    let switched = test.press_at_version("a", 0);
    assert!(switched.effects.is_empty(), "{:?}", switched.effects);
    assert!(switched.render.is_some());
    let cancelled = test.press_at_version("Escape", 0);
    assert!(cancelled
        .effects
        .iter()
        .any(|effect| matches!(effect, Effect::PopView { .. })));
    let refreshed = test.invoke_at_version(
        "common.refresh",
        u64::MAX,
        Some(Cursor { line: 0, column: 0 }),
        None,
        None,
    );
    assert!(refreshed.effects.is_empty());
    assert!(refreshed.render.is_some());
    assert_eq!(tmp.git(&["status", "--short"]), "");
}

#[test]
fn view_keymap_notices_follow_the_profile_and_config_reloads() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();

    let (mut vim, _initial) = TestSession::open_status(&tmp, Profile::Vim);
    vim.ack();
    let notice = vim.keymap_notice().expect("keymap for the status view");
    assert_eq!(notice.scope, "status");
    assert_eq!(notice.version, 1);
    assert!(!notice.capture);
    let log = notice
        .bindings
        .iter()
        .find(|binding| binding.command == "open.log")
        .expect("open.log binding");
    assert_eq!(log.keys, vec!["l"]);

    let (mut standard, _initial) = TestSession::open_status(&tmp, Profile::Standard);
    standard.ack();
    let notice = standard
        .keymap_notice()
        .expect("keymap for the status view");
    let log = notice
        .bindings
        .iter()
        .find(|binding| binding.command == "open.log")
        .expect("open.log binding");
    assert_eq!(log.keys, vec!["l"]);

    // A hot reload changes the resolved keys and the notice with them.
    let mut reloaded = Config {
        profile: Profile::Vim,
        ..Default::default()
    };
    reloaded
        .keys
        .scopes
        .entry("status".to_string())
        .or_default()
        .commands
        .insert(
            "stage".to_string(),
            BindingSpec {
                keys: vec![KeyChord::parse("q").unwrap()],
                modes: vec![EditorMode::Normal, EditorMode::Visual],
            },
        );
    vim.set_keymaps(&reloaded);
    let notice = vim.keymap_notice().expect("keymap after reload");
    let stage = notice
        .bindings
        .iter()
        .find(|binding| binding.command == "status.stage")
        .expect("status.stage binding");
    assert_eq!(stage.keys, vec!["q"]);
}

#[test]
fn the_harness_sends_the_tracked_render_version_and_records_acks() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    let (mut test, initial) = TestSession::open_status(&tmp, Profile::Vim);
    assert_eq!(test.version(), initial.version);
    assert_eq!(test.acked_version(), None, "opening does not ack");

    test.ack();
    assert_eq!(test.acked_version(), Some(initial.version));
    test.goto_marker("f.txt", '+');

    let staged = test.press("s");
    let render = staged.render.expect("staging renders");
    assert_eq!(
        test.last_key_version(),
        initial.version,
        "the key request carried the tracked version, not a literal 1"
    );
    assert_eq!(test.version(), render.version);
    assert_eq!(
        test.acked_version(),
        Some(initial.version),
        "the new render is not acked until the client applies it"
    );

    test.ack();
    assert_eq!(test.acked_version(), Some(render.version));
    let refreshed = test.press("g r");
    assert_eq!(
        test.last_key_version(),
        render.version,
        "the next key request carries the newly acked version"
    );
    let refresh_render = refreshed.render.expect("refresh renders");
    assert_eq!(test.version(), refresh_render.version);
}
