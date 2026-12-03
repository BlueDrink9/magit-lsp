//! Static keymap manifest tests: per-format structure, snapshots and the
//! VSCode workbench deny-list.
//!
//! The JSON manifest and the generated VSCode keybindings are snapshotted in
//! `tests/snapshots/` (R-2.5) with `expect_file!`; regenerate stale snapshots
//! with `make update-snapshots`.

use expect_test::expect_file;
use magit_lsp::config::{BindingSpec, Config, Profile};
use magit_lsp::keys::KeyChord;
use magit_lsp::manifest::{self, Format, WORKBENCH_ALLOW, WORKBENCH_DENY_LIST};
use serde_json::Value;
use std::path::Path;
use std::process::Command;

const PROFILES: [Profile; 2] = [Profile::Standard, Profile::Vim];

fn manifest_for(profile: Profile) -> manifest::Manifest {
    manifest::build(&[profile], &Config::default()).expect("manifest builds")
}

fn binary() -> Command {
    Command::new(env!("CARGO_BIN_EXE_magit-lsp"))
}

/// Keep the host's config out of CLI tests.
fn isolated() -> tempfile::TempDir {
    tempfile::TempDir::new().expect("temp dir")
}

fn isolated_command(dir: &Path) -> Command {
    let mut command = binary();
    command
        .env("XDG_CONFIG_HOME", dir)
        .env_remove("MAGIT_LSP_CONFIG");
    command
}

#[test]
fn json_matches_snapshots_and_has_the_documented_shape() {
    for profile in PROFILES {
        let text = manifest::json(&manifest_for(profile));
        expect_file![format!("snapshots/manifest-{}.json", profile.as_str())].assert_eq(&text);

        let value: Value = serde_json::from_str(&text).expect("manifest is JSON");
        let profiles = value["profiles"].as_array().expect("profiles array");
        assert_eq!(profiles.len(), 1);
        assert_eq!(profiles[0]["profile"], profile.as_str());
        let scopes = profiles[0]["scopes"].as_array().expect("scopes array");
        assert_eq!(scopes.len(), magit_lsp::config::VIEW_SCOPES.len());
        let binding = &scopes[0]["bindings"][0];
        for field in ["command", "keys", "modes", "label", "status"] {
            assert!(binding.get(field).is_some(), "missing `{field}`: {binding}");
        }
        assert!(
            text.ends_with('\n'),
            "JSON manifest needs a trailing newline"
        );
    }
}

#[test]
fn vscode_matches_snapshots() {
    for profile in PROFILES {
        let text = manifest::vscode(&manifest_for(profile));
        expect_file![format!("snapshots/keybindings-{}.json", profile.as_str())].assert_eq(&text);
        let entries: Vec<Value> = serde_json::from_str(&text).expect("keybindings are JSON");
        assert!(entries
            .iter()
            .all(|entry| entry["command"] == "magit.invoke"
                && entry["args"]["command"]
                    .as_str()
                    .is_some_and(|id| magit_lsp::commands::registry().get(id).is_some())));
        // Shared bindings drop the scope term but keep the focus gate; every
        // other entry keeps its scope term (`vscode_compacts_shared_bindings`).
        const FOCUS_GATE: &str = "magit.active && editorTextFocus && !quickInputVisible && !suggestWidgetVisible && !findWidgetVisible && !renameInputVisible";
        for entry in &entries {
            assert!(entry["args"]["command"].is_string(), "entry: {entry}");
            let when = entry["when"].as_str().expect("when clause");
            // The merged toggle is the focus gate alone.
            assert!(
                when == FOCUS_GATE
                    || when
                        .strip_prefix(FOCUS_GATE)
                        .is_some_and(|rest| rest.starts_with(" && ")),
                "entry: {entry}"
            );
        }
    }

    // `S` (stage-all) keeps its args but becomes `shift+s`.
    let entries = manifest::vscode_entries(&manifest_for(Profile::Standard));
    let stage_all = entries
        .iter()
        .find(|entry| {
            entry.binding == "status.stage-all" && entry.key == "shift+s" && entry.scope == "status"
        })
        .expect("status.stage-all binding");
    assert_eq!(stage_all.key, "shift+s");
}

#[test]
fn vscode_compacts_shared_bindings_once() {
    let entries = manifest::vscode_entries(&manifest_for(Profile::Standard));
    let common: Vec<_> = entries
        .iter()
        .filter(|entry| entry.scope == "common" && !entry.when.contains("magit.scope =="))
        .collect();
    assert!(
        !common.is_empty(),
        "no binding is shared by every concrete scope"
    );
    for entry in &common {
        assert_eq!(
            entries
                .iter()
                .filter(|candidate| candidate.key == entry.key
                    && candidate.binding == entry.binding)
                .count(),
            1,
            "{} -> {} is emitted once",
            entry.key,
            entry.binding
        );
    }

    // The toggle is the one key active in both modes, so it is emitted once
    // without a scope or text-mode term instead of a per-scope pair.
    let toggle: Vec<_> = entries
        .iter()
        .filter(|entry| entry.binding == "common.toggle-text-mode")
        .collect();
    assert_eq!(toggle.len(), 1, "toggle entries: {toggle:?}");
    assert!(!toggle[0].when.contains("magit.scope =="), "{toggle:?}");
    assert!(!toggle[0].when.contains("magit.textMode"), "{toggle:?}");

    // Everything not shared keeps its exact scope term and text-mode gate.
    let scoped = entries
        .iter()
        .find(|entry| entry.scope == "status" && entry.binding == "status.stage")
        .expect("status.stage binding");
    assert!(
        scoped.when.contains("magit.scope == 'status'"),
        "{scoped:?}"
    );
    assert!(scoped.when.ends_with("&& !magit.textMode"), "{scoped:?}");
}

#[test]
fn vscode_binds_escape_only_where_cancel_pops() {
    const ESCAPE_SCOPES: [&str; 4] = ["menu", "select", "log.select", "rebase-todo"];
    for profile in PROFILES {
        let entries = manifest::vscode_entries(&manifest_for(profile));
        let escape: Vec<_> = entries
            .iter()
            .filter(|entry| entry.key == "escape")
            .collect();
        for entry in &escape {
            assert!(
                ESCAPE_SCOPES.contains(&entry.scope.as_str()) && entry.binding == "common.cancel",
                "{}: unexpected escape entry {entry:?}",
                profile.as_str()
            );
        }
        for scope in ESCAPE_SCOPES {
            assert!(
                escape
                    .iter()
                    .any(|entry| entry.scope == scope && entry.binding == "common.cancel"),
                "{}: missing escape -> common.cancel in {scope}",
                profile.as_str()
            );
        }
        assert_eq!(
            escape.len(),
            ESCAPE_SCOPES.len(),
            "{}: escape entries: {escape:?}",
            profile.as_str()
        );
    }
}

#[test]
fn contributed_vscode_payloads_are_canonical_server_commands() {
    let package: Value = serde_json::from_str(include_str!("../clients/vscode/package.json"))
        .expect("extension package is JSON");
    let bindings = package["contributes"]["keybindings"]
        .as_array()
        .expect("bindings");
    for binding in bindings {
        if binding["command"] == "magit.open" {
            // Open Status is a VSCode-layer convenience, not a server view
            // binding, so it legitimately bypasses `magit.invoke`.
            assert_eq!(binding["key"], "alt+x g");
            continue;
        }
        assert_eq!(binding["command"], "magit.invoke");
        let id = binding["args"]["command"].as_str().expect("canonical ID");
        assert!(
            magit_lsp::commands::registry().get(id).is_some(),
            "unknown server command: {id}"
        );
    }
    for (key, id) in [("f5", "common.refresh"), ("tab", "common.toggle-section")] {
        assert!(bindings
            .iter()
            .any(|binding| binding["key"] == key && binding["args"]["command"] == id));
    }
}

#[test]
fn neovim_serialises_lhs_entries() {
    for profile in PROFILES {
        let text = manifest::neovim(&manifest_for(profile));
        let entries: Vec<Value> = serde_json::from_str(&text).expect("bindings are JSON");
        assert!(!entries.is_empty(), "{} has bindings", profile.as_str());
        assert!(entries.iter().all(|entry| entry["lhs"].is_string()));
        assert!(text.ends_with('\n'), "trailing newline");
    }

    let entries = manifest::neovim_entries(&manifest_for(Profile::Vim));
    let refresh = entries
        .iter()
        .find(|entry| entry.command == "common.refresh" && entry.scope == "common")
        .expect("vim common.refresh binding");
    assert_eq!(refresh.lhs, "gr");
}

#[test]
fn markdown_renders_one_table_per_profile_and_scope() {
    for profile in PROFILES {
        let text = manifest::markdown(&manifest_for(profile));
        assert!(text.contains(&format!("# magit-lsp keymap: {}", profile.as_str())));
        assert!(text.contains("## status"));
        assert!(text.contains("| Command | Keys | Status | Description |"));
    }
}

#[test]
fn shipped_profiles_never_shadow_workbench_shortcuts_without_allow() {
    for profile in PROFILES {
        let denied = manifest::denied_entries(&manifest_for(profile));
        assert!(
            denied.is_empty(),
            "{} shadows workbench keys without an allow entry: {denied:?}",
            profile.as_str()
        );
    }
}

#[test]
fn every_allow_entry_overrides_a_denied_key_with_a_reason() {
    for allow in WORKBENCH_ALLOW {
        assert!(
            WORKBENCH_DENY_LIST.contains(&allow.key),
            "{} overrides a key outside the deny list",
            allow.key
        );
        assert!(
            !allow.reason.trim().is_empty(),
            "{} has no reason for overriding the deny list",
            allow.key
        );
    }
}

#[test]
fn deny_list_detects_an_injected_key_without_an_allow_entry() {
    let mut config = Config {
        profile: Profile::Standard,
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
            BindingSpec::new(vec![KeyChord::parse("ctrl+p").expect("key parses")]),
        );

    let manifest = manifest::build(&[Profile::Standard], &config).expect("manifest builds");
    let denied = manifest::denied_entries(&manifest);
    assert!(
        denied
            .iter()
            .any(|entry| entry.key == "ctrl+p" && entry.scope == "status"),
        "expected ctrl+p in status to be denied: {denied:?}"
    );
}

#[test]
fn version_help_and_unknown_subcommands() {
    let output = binary().arg("--version").output().expect("run --version");
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).starts_with("magit-lsp "));

    let output = binary().arg("--help").output().expect("run --help");
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("keymap"));

    let output = binary()
        .arg("nope")
        .output()
        .expect("run unknown subcommand");
    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains("Usage:"));
}

#[test]
fn keymap_check_passes_for_shipped_profiles() {
    let tmp = isolated();
    let output = isolated_command(tmp.path())
        .args(["keymap", "--check"])
        .output()
        .expect("run keymap --check");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "OK");
}

/// A `file:line` prefix on the first line of `stderr`.
fn has_file_line(stderr: &str, file: &str) -> bool {
    stderr.lines().any(|line| {
        line.contains(file)
            && line
                .split_once(file)
                .and_then(|(_, rest)| rest.strip_prefix(':'))
                .and_then(|rest| rest.chars().next())
                .is_some_and(|c| c.is_ascii_digit())
    })
}

#[test]
fn keymap_check_reports_conflicts_with_file_and_line() {
    let tmp = isolated();
    let config = tmp.path().join("conflict.toml");
    std::fs::write(
        &config,
        "[keys.status]\nstage = [\"q\"]\nunstage = [\"q\"]\n",
    )
    .expect("write config");

    let output = binary()
        .args(["keymap", "--check", "--config"])
        .arg(&config)
        .output()
        .expect("run keymap --check");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("bound to both"), "stderr: {stderr}");
    assert!(has_file_line(&stderr, "conflict.toml"), "stderr: {stderr}");
}

#[test]
fn keymap_check_reports_unknown_commands_with_file_and_line() {
    let tmp = isolated();
    let config = tmp.path().join("unknown.toml");
    std::fs::write(&config, "[keys.status]\nnope = [\"q\"]\n").expect("write config");

    let output = binary()
        .args(["keymap", "--check", "--config"])
        .arg(&config)
        .output()
        .expect("run keymap --check");
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("unknown command `nope`"),
        "stderr: {stderr}"
    );
    assert!(has_file_line(&stderr, "unknown.toml"), "stderr: {stderr}");
}

#[test]
fn keymap_format_json_without_profile_emits_every_profile() {
    let tmp = isolated();
    let output = isolated_command(tmp.path())
        .args(["keymap", "--format", "json"])
        .output()
        .expect("run keymap --format json");
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let value: Value = serde_json::from_slice(&output.stdout).expect("stdout is JSON");
    assert_eq!(value["profiles"].as_array().expect("profiles").len(), 2);
}

#[test]
fn check_with_format_emits_only_when_valid() {
    let tmp = isolated();
    let output = isolated_command(tmp.path())
        .args([
            "keymap",
            "--check",
            "--format",
            "markdown",
            "--profile",
            "vim",
        ])
        .output()
        .expect("run keymap --check --format markdown");
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("# magit-lsp keymap: vim"),
        "stdout: {stdout}"
    );

    let bad = tmp.path().join("bad.toml");
    std::fs::write(&bad, "[keys.status]\nnope = [\"q\"]\n").expect("write config");
    let output = binary()
        .args(["keymap", "--check", "--format", "markdown", "--config"])
        .arg(&bad)
        .output()
        .expect("run invalid keymap --check --format");
    assert!(!output.status.success());
    assert!(output.stdout.is_empty(), "must not emit on a failed check");
}

#[test]
fn formats_parse_from_the_command_line() {
    for (name, format) in [
        ("json", Format::Json),
        ("vscode", Format::Vscode),
        ("neovim", Format::Neovim),
        ("markdown", Format::Markdown),
    ] {
        assert_eq!(Format::parse(name).expect("format parses"), format);
        assert_eq!(format.as_str(), name);
    }
    assert!(Format::parse("yaml").is_err());
}
