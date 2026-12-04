//! Configuration loading: includes, layering, validation and hot reload.

use magit_lsp::config::{
    default_config_path, load_config, resolve_config_path_from, ConfigError, ConfigService,
    LoadOptions, Profile, StatusOpen, TitleStyle,
};
use magit_lsp::keymap::Keymap;
use std::ffi::OsStr;
use std::path::Path;
use tempfile::TempDir;

fn write(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, content).unwrap();
}

fn load(path: &Path) -> Result<magit_lsp::config::Config, ConfigError> {
    load_config(&LoadOptions {
        config_path: Some(path.to_path_buf()),
        ..Default::default()
    })
}

fn status_keymap(config: &magit_lsp::config::Config, command: &str) -> Vec<String> {
    let map = Keymap::resolve("status", config.profile, config).unwrap();
    map.command(command)
        .map(|b| b.keys.clone())
        .unwrap_or_default()
}

#[test]
fn quirks_layer_by_id_and_validate_toml_and_initialization_options() {
    let dir = TempDir::new().unwrap();
    let include = dir.path().join("include.toml");
    let user = dir.path().join("user.toml");
    let repo = dir.path().join("repo");
    write(&include, "[quirks]\nassume-show-document = true\n");
    write(&user, "include = [\"include.toml\"]\ntrust_repo_config = true\n[quirks]\nassume-show-document = false\n");
    write(
        &repo.join(".magit-lsp.toml"),
        "[quirks]\nassume-show-document = true\n",
    );
    let config = load_config(&LoadOptions {
        config_path: Some(user),
        repo_path: Some(repo),
        initialization: Some(serde_json::json!({"quirks":{"assume-show-document":false}})),
    })
    .unwrap();
    assert_eq!(config.quirks.get("assume-show-document"), Some(&true));

    let init = load_config(&LoadOptions {
        config_path: Some(include),
        initialization: Some(serde_json::json!({"quirks":{"assume-show-document":false}})),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(init.quirks.get("assume-show-document"), Some(&false));

    write(
        &dir.path().join("bad.toml"),
        "[quirks]\nnot-a-quirk = true\n",
    );
    assert!(load(&dir.path().join("bad.toml"))
        .unwrap_err()
        .message
        .contains("unknown quirk id"));
    write(
        &dir.path().join("bad.toml"),
        "[quirks]\nassume-show-document = 1\n",
    );
    assert!(load(&dir.path().join("bad.toml"))
        .unwrap_err()
        .message
        .contains("must be boolean"));
    write(&dir.path().join("bad.toml"), "quirks = true\n");
    assert!(load(&dir.path().join("bad.toml"))
        .unwrap_err()
        .message
        .contains("must be a table"));
    assert!(load_config(&LoadOptions {
        initialization: Some(serde_json::json!({"quirks":{"nope":true}})),
        ..Default::default()
    })
    .is_err());
}

#[test]
fn repository_services_cache_layers_and_reload_without_overwriting_base() {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("repo");
    let other = dir.path().join("other");
    let main = dir.path().join("user.toml");
    write(&main, "trust_repo_config = true\n");
    write(
        &root.join(".magit-lsp.toml"),
        "[diff]\ncontext = 11\n[keys.status]\nstage = [\"z\"]\n",
    );
    std::fs::create_dir_all(&other).unwrap();
    let base = ConfigService::load(LoadOptions {
        config_path: Some(main),
        ..Default::default()
    })
    .unwrap();
    let repo = base.for_repository(&root);
    assert!(std::sync::Arc::ptr_eq(&repo, &base.for_repository(&root)));
    let second = base.for_repository(&other);
    assert_eq!(repo.config().diff.context, 11);
    assert_eq!(second.config().diff.context, 3);
    assert_eq!(base.config().diff.context, 3);
    write(&other.join(".magit-lsp.toml"), "[diff]\ncontext = 8\n");
    assert!(base.reload(false).changed);
    assert_eq!(second.config().diff.context, 8);
    write(&root.join(".magit-lsp.toml"), "[diff]\ncontext = 12\n");
    assert!(base.reload(false).errors.is_empty());
    assert_eq!(repo.config().diff.context, 12);
    write(&root.join(".magit-lsp.toml"), "not valid toml");
    write(&other.join(".magit-lsp.toml"), "[diff]\ncontext = 9\n");
    let outcome = base.reload(false);
    assert_eq!(outcome.errors.len(), 1);
    assert!(outcome.errors[0].to_string().contains(".magit-lsp.toml"));
    assert_eq!(repo.config().diff.context, 12);
    assert_eq!(second.config().diff.context, 9);
    assert!(base
        .set_initialization(Some(serde_json::json!({
            "trust_repo_config": false, "keys": {"status": {"stage": ["Y"]}}
        })))
        .errors
        .is_empty());
    for service in [&*repo, &*second, &base] {
        assert_eq!(service.config().diff.context, 3);
        assert_eq!(status_keymap(&service.config(), "status.stage"), vec!["Y"]);
    }
}

#[test]
fn includes_load_first_and_the_including_file_overrides_them() {
    let dir = TempDir::new().unwrap();
    write(
        &dir.path().join("a.toml"),
        "[keys.status]\nstage = [\"a\"]\n",
    );
    write(
        &dir.path().join("b.toml"),
        "[keys.status]\nstage = [\"b\"]\n",
    );
    let main = dir.path().join("main.toml");
    write(
        &main,
        "include = [\"a.toml\", \"b.toml\"]\n[keys.status]\nunstage = [\"c\"]\n",
    );

    let config = load(&main).unwrap();
    assert_eq!(status_keymap(&config, "status.stage"), vec!["b"]);
    assert_eq!(status_keymap(&config, "status.unstage"), vec!["c"]);
}

#[test]
fn later_includes_override_earlier_ones() {
    let dir = TempDir::new().unwrap();
    write(
        &dir.path().join("a.toml"),
        "[keys.status]\nstage = [\"a\"]\n",
    );
    write(
        &dir.path().join("b.toml"),
        "[keys.status]\nstage = [\"b\"]\n",
    );
    let main = dir.path().join("main.toml");
    write(&main, "include = [\"a.toml\", \"b.toml\"]\n");

    let config = load(&main).unwrap();
    assert_eq!(status_keymap(&config, "status.stage"), vec!["b"]);
}

#[test]
fn tables_merge_and_arrays_replace() {
    let dir = TempDir::new().unwrap();
    write(
        &dir.path().join("a.toml"),
        "[keys.status]\nstage = [\"a\", \"b\"]\n",
    );
    let main = dir.path().join("main.toml");
    write(
        &main,
        "include = [\"a.toml\"]\n[keys.status]\nstage = [\"c\"]\nunstage = [\"u\"]\n",
    );

    let config = load(&main).unwrap();
    assert_eq!(status_keymap(&config, "status.stage"), vec!["c"]);
    assert_eq!(status_keymap(&config, "status.unstage"), vec!["u"]);
}

#[test]
fn relative_absolute_tilde_and_env_includes_resolve() {
    const CHILD: &str = "MAGIT_LSP_CONFIG_TEST_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let env_dir = TempDir::new().unwrap();
        let home = TempDir::new().unwrap();
        write(
            &env_dir.path().join("env.toml"),
            "[keys.status]\nunstage = [\"b\"]\n",
        );
        write(
            &home.path().join("inc.toml"),
            "[keys.status]\nstage-all = [\"t\"]\n",
        );
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "relative_absolute_tilde_and_env_includes_resolve",
            ])
            .env(CHILD, "1")
            .env("HOME", home.path())
            .env("MAGIT_LSP_TEST_INCLUDE", env_dir.path().join("env.toml"))
            .env_remove("XDG_CONFIG_HOME")
            .output()
            .unwrap();
        assert!(
            status.status.success(),
            "child output: {}{}",
            String::from_utf8_lossy(&status.stdout),
            String::from_utf8_lossy(&status.stderr)
        );
        return;
    }

    let dir = TempDir::new().unwrap();
    let abs = TempDir::new().unwrap();
    write(
        &abs.path().join("abs.toml"),
        "[keys.status]\nstage = [\"a\"]\n",
    );

    let main = dir.path().join("main.toml");
    write(
        &main,
        &format!(
            "include = [\"rel.toml\", {:?}, \"$MAGIT_LSP_TEST_INCLUDE\", \"${{MAGIT_LSP_TEST_INCLUDE}}\", \"~/inc.toml\"]\n[keys.status]\nstage = [\"c\"]\n",
            abs.path().join("abs.toml").to_string_lossy(),
        ),
    );
    write(
        &dir.path().join("rel.toml"),
        "[keys.status]\nunstage-all = [\"d\"]\n",
    );
    let env_path = std::env::var("MAGIT_LSP_TEST_INCLUDE").unwrap();
    write(Path::new(&env_path), "[keys.status]\nunstage = [\"b\"]\n");

    // Exercise each expansion independently so one cannot mask the other.
    for include in ["$MAGIT_LSP_TEST_INCLUDE", "${MAGIT_LSP_TEST_INCLUDE}"] {
        let only_env = dir.path().join("only-env.toml");
        write(&only_env, &format!("include = [{include:?}]\n"));
        assert_eq!(
            status_keymap(&load(&only_env).unwrap(), "status.unstage"),
            vec!["b"]
        );
    }

    let config = load(&main).unwrap();
    assert_eq!(status_keymap(&config, "status.stage"), vec!["c"]);
    assert_eq!(status_keymap(&config, "status.unstage"), vec!["b"]);
    assert_eq!(status_keymap(&config, "status.stage-all"), vec!["t"]);
    assert_eq!(status_keymap(&config, "status.unstage-all"), vec!["d"]);
}

#[test]
fn xdg_config_home_sets_the_default_config_path() {
    const CHILD: &str = "MAGIT_LSP_XDG_CONFIG_TEST_CHILD";
    const TEST: &str = "xdg_config_home_sets_the_default_config_path";
    if std::env::var_os(CHILD).is_none() {
        let config_home = TempDir::new().unwrap();
        let home = TempDir::new().unwrap();
        let mut command = std::process::Command::new(std::env::current_exe().unwrap());
        command
            .args(["--exact", TEST])
            .env(CHILD, "1")
            .env("HOME", home.path())
            .env_remove("MAGIT_LSP_CONFIG");
        // Only the platform's own config root points at the temp dir; the
        // other platform's variable must not be able to influence the result.
        #[cfg(windows)]
        command
            .env("APPDATA", config_home.path())
            .env_remove("XDG_CONFIG_HOME");
        #[cfg(not(windows))]
        command
            .env("XDG_CONFIG_HOME", config_home.path())
            .env_remove("APPDATA");
        let status = command.output().unwrap();
        let stdout = String::from_utf8_lossy(&status.stdout);
        assert!(
            status.status.success(),
            "child output: {stdout}{}",
            String::from_utf8_lossy(&status.stderr)
        );
        // Guard against a vacuous pass: libtest exits 0 when `--exact` matches
        // nothing, so require the named test to have actually run once.
        assert!(
            stdout.contains(TEST) && stdout.contains("1 passed"),
            "child did not run {TEST} exactly once: {stdout}"
        );
        return;
    }
    #[cfg(windows)]
    let expected = Path::new(&std::env::var_os("APPDATA").unwrap())
        .join("magit-lsp")
        .join("config.toml");
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let expected = Path::new(&std::env::var_os("XDG_CONFIG_HOME").unwrap())
        .join("magit-lsp")
        .join("config.toml");
    // macOS resolves through `dirs`, which ignores `XDG_CONFIG_HOME` and uses
    // `$HOME/Library/Application Support`.
    #[cfg(target_os = "macos")]
    let expected = Path::new(&std::env::var_os("HOME").unwrap())
        .join("Library/Application Support")
        .join("magit-lsp")
        .join("config.toml");
    assert_eq!(default_config_path(), Some(expected.clone()));
    write(&expected, "[diff]\ncontext = 9\n");
    assert_eq!(
        load_config(&LoadOptions::default()).unwrap().diff.context,
        9
    );
}

#[test]
fn nested_relative_includes_use_the_including_files_directory() {
    let dir = TempDir::new().unwrap();
    let main = dir.path().join("main.toml");
    write(&main, "include = [\"nested/first.toml\"]\n");
    write(
        &dir.path().join("nested/first.toml"),
        "include = [\"../shared/second.toml\"]\n",
    );
    write(
        &dir.path().join("shared/second.toml"),
        "[keys.status]\nstage = [\"n\"]\n",
    );
    let config = load(&main).unwrap();
    assert_eq!(status_keymap(&config, "status.stage"), vec!["n"]);
}

#[test]
fn optional_include_may_be_missing() {
    let dir = TempDir::new().unwrap();
    let main = dir.path().join("main.toml");
    write(&main, "include_optional = [\"nope.toml\"]\n");
    load(&main).unwrap();
}

#[test]
fn required_include_missing_names_file_and_line() {
    let dir = TempDir::new().unwrap();
    let main = dir.path().join("main.toml");
    write(&main, "include = [\"nope.toml\"]\n");
    let error = load(&main).unwrap_err().to_string();
    assert!(error.contains("main.toml:1"), "{error}");
    assert!(error.contains("not found"), "{error}");
}

#[test]
fn include_cycles_report_the_chain() {
    let dir = TempDir::new().unwrap();
    write(&dir.path().join("a.toml"), "include = [\"b.toml\"]\n");
    write(&dir.path().join("b.toml"), "include = [\"a.toml\"]\n");
    let main = dir.path().join("main.toml");
    write(&main, "include = [\"a.toml\"]\n");

    let error = load(&main).unwrap_err().to_string();
    assert!(error.contains("cycle"), "{error}");
    assert!(
        error.contains("a.toml") && error.contains("b.toml"),
        "{error}"
    );
}

#[test]
fn parse_errors_name_file_and_line() {
    let dir = TempDir::new().unwrap();
    let main = dir.path().join("main.toml");
    write(&main, "\n[keys.common]\nconfirm = [\"Enter\"\n");
    let error = load(&main).unwrap_err();
    assert_eq!(error.file.as_deref(), Some(main.as_path()));
    assert_eq!(error.line, Some(3), "{error}");
    assert!(error.to_string().contains("main.toml:3:"), "{error}");
}

#[test]
fn unknown_settings_name_file_and_line() {
    let dir = TempDir::new().unwrap();
    let main = dir.path().join("main.toml");
    write(&main, "bogus = 1\n");
    let error = load(&main).unwrap_err().to_string();
    assert!(error.contains("main.toml:1"), "{error}");
    assert!(error.contains("unknown setting"), "{error}");
}

#[test]
fn unknown_command_names_name_file_and_line() {
    let dir = TempDir::new().unwrap();
    let main = dir.path().join("main.toml");
    write(&main, "[keys.status]\nnot-a-command = [\"q\"]\n");
    let error = load(&main).unwrap_err().to_string();
    assert!(error.contains("main.toml:2"), "{error}");
    assert!(error.contains("unknown command"), "{error}");
}

#[test]
fn unbind_removes_a_profile_binding() {
    let dir = TempDir::new().unwrap();
    let main = dir.path().join("main.toml");
    write(&main, "[keys.status]\nunbind = [\"x\"]\n");
    let config = load(&main).unwrap();
    assert!(status_keymap(&config, "status.discard").is_empty());
    assert_eq!(status_keymap(&config, "status.stage"), vec!["s"]);
}

#[test]
fn config_flag_wins_over_environment() {
    let cli = Path::new("/cli/config.toml");
    let env = OsStr::new("/env/config.toml");
    let default = Some("/default/config.toml".into());
    assert_eq!(
        resolve_config_path_from(Some(cli), Some(env), default.clone()),
        Some("/cli/config.toml".into())
    );
    assert_eq!(
        resolve_config_path_from(None, Some(env), default.clone()),
        Some("/env/config.toml".into())
    );
    assert_eq!(
        resolve_config_path_from(None, None, default),
        Some("/default/config.toml".into())
    );
}

#[test]
fn initialization_options_override_user_config() {
    let dir = TempDir::new().unwrap();
    let main = dir.path().join("config.toml");
    write(
        &main,
        "profile = \"vim\"\ntrust_repo_config = true\n[keys.status]\nstage = [\"u\"]\n",
    );
    let config = load_config(&LoadOptions {
        config_path: Some(main),
        initialization: Some(serde_json::json!({
            "profile": "standard",
            "trust_repo_config": false,
            "keys": {"status": {"stage": ["i"]}}
        })),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(config.profile, Profile::Standard);
    assert!(!config.trust_repo_config);
    assert_eq!(status_keymap(&config, "status.stage"), vec!["i"]);
}

#[test]
fn pick_settings_parse_global_and_per_client_limits() {
    let dir = TempDir::new().unwrap();
    let main = dir.path().join("config.toml");
    write(&main, "[pick]\nmax_items = 25\n");
    let config = load(&main).unwrap();
    assert_eq!(config.pick.max_items, Some(25));
    assert!(config.pick.clients.is_empty());
    let default = load_config(&LoadOptions::default()).unwrap();
    assert_eq!(default.pick.max_items, None);
    assert!(default.pick.clients.is_empty());

    write(
        &main,
        "[pick]\nmax_items = 25\n[pick.clients]\nneovim = 50\nvscode = 100\n",
    );
    let config = load(&main).unwrap();
    assert_eq!(config.pick.max_items, Some(25));
    assert_eq!(config.pick.clients.get("neovim"), Some(&50));
    assert_eq!(config.pick.clients.get("vscode"), Some(&100));
}

#[test]
fn invalid_pick_settings_are_rejected() {
    let dir = TempDir::new().unwrap();
    let main = dir.path().join("config.toml");
    write(&main, "[pick]\nmax_items = -1\n");
    let error = load(&main).unwrap_err();
    assert!(error.message.contains("pick.max_items"), "{error}");
    write(&main, "[pick]\nmax_items = \"many\"\n");
    let error = load(&main).unwrap_err();
    assert!(error.message.contains("pick.max_items"), "{error}");
    write(&main, "[pick]\nclients = 3\n");
    let error = load(&main).unwrap_err();
    assert!(error.message.contains("pick.clients"), "{error}");
    write(&main, "[pick.clients]\nneovim = -1\n");
    let error = load(&main).unwrap_err();
    assert!(error.message.contains("pick.clients.neovim"), "{error}");
    write(&main, "[pick]\nmystery = 1\n");
    let error = load(&main).unwrap_err();
    assert!(error.message.contains("pick.mystery"), "{error}");
}

#[test]
fn plain_section_limit_defaults_and_obeys_configuration_layers() {
    let dir = TempDir::new().unwrap();
    let repo = TempDir::new().unwrap();
    let global = dir.path().join("config.toml");
    write(
        &global,
        "trust_repo_config = true\n[plain]\nmax_section_lines = 300\n",
    );
    write(
        &repo.path().join(".magit-lsp.toml"),
        "[plain]\nmax_section_lines = 100\n",
    );
    let default = load_config(&LoadOptions::default()).unwrap();
    assert_eq!(default.plain.max_section_lines, 400);
    let config = load_config(&LoadOptions {
        config_path: Some(global.clone()),
        repo_path: Some(repo.path().to_path_buf()),
        initialization: Some(serde_json::json!({"plain":{"max_section_lines":200}})),
    })
    .unwrap();
    assert_eq!(config.plain.max_section_lines, 100);
    let config = load_config(&LoadOptions {
        config_path: Some(global),
        initialization: Some(serde_json::json!({"plain":{"max_section_lines":200}})),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(config.plain.max_section_lines, 200);
}

#[test]
fn invalid_plain_section_limits_are_rejected() {
    let dir = TempDir::new().unwrap();
    let main = dir.path().join("config.toml");
    for value in ["0", "-1", "1.5", "\"4\"", "4294967296"] {
        write(&main, &format!("[plain]\nmax_section_lines = {value}\n"));
        let error = load(&main).unwrap_err();
        assert!(error.message.contains("plain.max_section_lines"), "{error}");
    }
    for value in [
        serde_json::json!(0),
        serde_json::json!(-1),
        serde_json::json!(1.5),
        serde_json::json!("4"),
        serde_json::json!(u64::MAX),
    ] {
        let error = load_config(&LoadOptions {
            initialization: Some(serde_json::json!({"plain":{"max_section_lines":value}})),
            ..Default::default()
        })
        .unwrap_err();
        assert!(error.message.contains("plain.max_section_lines"), "{error}");
    }
}

#[test]
fn plain_pair_timeout_defaults_layers_and_rejects_invalid_values() {
    let d = load_config(&LoadOptions::default()).unwrap();
    assert_eq!(d.plain.keys_pair_timeout_ms, 250);
    let initialized = load_config(&LoadOptions {
        initialization: Some(serde_json::json!({"plain":{"keys":{"pair_timeout_ms":300}}})),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(initialized.plain.keys_pair_timeout_ms, 300);
    let dir = TempDir::new().unwrap();
    let cfg = dir.path().join("config.toml");
    write(&cfg, "[plain.keys]\npair_timeout_ms = 500\n");
    let file_only = load_config(&LoadOptions {
        config_path: Some(cfg.clone()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(file_only.plain.keys_pair_timeout_ms, 500);
    let v = load_config(&LoadOptions {
        config_path: Some(cfg.clone()),
        initialization: Some(serde_json::json!({"plain":{"keys":{"pair_timeout_ms":300}}})),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(v.plain.keys_pair_timeout_ms, 300);
    for invalid in ["0", "-1", "1.5", "\"4\""] {
        write(
            &cfg,
            &format!("[plain.keys]\npair_timeout_ms = {invalid}\n"),
        );
        assert!(load(&cfg)
            .unwrap_err()
            .message
            .contains("plain.keys.pair_timeout_ms"));
    }
    let bad = load_config(&LoadOptions {
        initialization: Some(serde_json::json!({"plain":{"keys":{"pair_timeout_ms":0}}})),
        ..Default::default()
    })
    .unwrap_err();
    assert!(bad.message.contains("plain.keys.pair_timeout_ms"));
}

#[test]
fn plain_key_policy_settings_parse_and_resolve_by_precedence() {
    use magit_lsp::config::{resolve_plain_keys, PlainKeysSource};
    let defaults = load_config(&LoadOptions::default()).unwrap();
    assert_eq!(
        resolve_plain_keys(&defaults.plain, None, None, true),
        magit_lsp::config::EffectivePlainKeys {
            enabled: false,
            source: PlainKeysSource::BuiltIn
        }
    );
    let initialized = load_config(&LoadOptions { initialization: Some(serde_json::json!({"plain":{"keys":{"default":true,"clients":{"Editor":false},"pair_timeout_ms":310}}})), ..Default::default() }).unwrap();
    assert!(initialized.plain.keys_default);
    assert_eq!(initialized.plain.keys_clients.get("Editor"), Some(&false));
    assert_eq!(initialized.plain.keys_pair_timeout_ms, 310);
    assert_eq!(
        resolve_plain_keys(&initialized.plain, Some("Editor"), None, true),
        magit_lsp::config::EffectivePlainKeys {
            enabled: false,
            source: PlainKeysSource::ExactClient
        }
    );
    assert_eq!(
        resolve_plain_keys(&initialized.plain, Some("editor"), None, true).source,
        PlainKeysSource::UserDefault
    );
    assert_eq!(
        resolve_plain_keys(&initialized.plain, Some("Editor"), Some(true), true).source,
        PlainKeysSource::Document
    );
    assert_eq!(
        resolve_plain_keys(&initialized.plain, Some("Editor"), Some(true), false),
        magit_lsp::config::EffectivePlainKeys {
            enabled: false,
            source: PlainKeysSource::Quirk
        }
    );
    let dir = TempDir::new().unwrap();
    let cfg = dir.path().join("keys.toml");
    write(
        &cfg,
        "[plain.keys]\ndefault = true\n[plain.keys.clients]\nEditor = false\n",
    );
    let parsed = load(&cfg).unwrap();
    assert!(parsed.plain.keys_default);
    assert_eq!(parsed.plain.keys_clients.get("Editor"), Some(&false));
    for invalid in [
        "[plain.keys]\ndefault = 1\n",
        "[plain.keys]\nunknown = true\n",
    ] {
        write(&cfg, invalid);
        assert!(load(&cfg).is_err());
    }
    for init in [
        serde_json::json!({"plain":{"keys":{"default":1}}}),
        serde_json::json!({"plain":{"keys":{"unknown":true}}}),
    ] {
        assert!(load_config(&LoadOptions {
            initialization: Some(init),
            ..Default::default()
        })
        .is_err());
    }
    let repo = TempDir::new().unwrap();
    write(
        &repo.path().join(".magit-lsp.toml"),
        "[plain.keys]\ndefault = true\n[plain.keys.clients]\nEditor = true\n",
    );
    let global = dir.path().join("trusted.toml");
    write(
        &global,
        "trust_repo_config = true\n[plain.keys]\ndefault = false\n",
    );
    let trusted = load_config(&LoadOptions {
        config_path: Some(global),
        repo_path: Some(repo.path().to_path_buf()),
        ..Default::default()
    })
    .unwrap();
    assert!(!trusted.plain.keys_default);
    assert!(!trusted.plain.keys_clients.contains_key("Editor"));
}

#[test]
fn per_repo_config_is_ignored_without_trust() {
    let dir = TempDir::new().unwrap();
    let repo = TempDir::new().unwrap();
    write(
        &repo.path().join(".magit-lsp.toml"),
        "[keys.status]\nstage = [\"z\"]\n",
    );

    let untrusted = dir.path().join("untrusted.toml");
    write(&untrusted, "profile = \"vim\"\n");
    let config = load_config(&LoadOptions {
        config_path: Some(untrusted.clone()),
        repo_path: Some(repo.path().to_path_buf()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(status_keymap(&config, "status.stage"), vec!["s"]);

    let trusted = dir.path().join("trusted.toml");
    write(&trusted, "profile = \"vim\"\ntrust_repo_config = true\n");
    let config = load_config(&LoadOptions {
        config_path: Some(trusted),
        repo_path: Some(repo.path().to_path_buf()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(status_keymap(&config, "status.stage"), vec!["z"]);
}

#[test]
fn trusted_repo_config_applies_keys_and_display_but_not_profile_or_trust() {
    let dir = TempDir::new().unwrap();
    let repo = TempDir::new().unwrap();
    let global = dir.path().join("global.toml");
    write(
        &global,
        "profile = \"vim\"\ntrust_repo_config = false\n[keys.status]\nstage = [\"u\"]\n[diff]\ncontext = 7\n[sections]\ndefault_visibility = \"open\"\n",
    );
    write(
        &repo.path().join(".magit-lsp.toml"),
        "profile = \"vim\"\ntrust_repo_config = false\n[keys.status]\nstage = [\"z\"]\n[sections]\ndefault_visibility = \"collapsed\"\n[diff]\ncontext = 11\n",
    );
    let config = load_config(&LoadOptions {
        config_path: Some(global),
        repo_path: Some(repo.path().to_path_buf()),
        initialization: Some(serde_json::json!({
            "profile": "standard",
            "trust_repo_config": true,
            "keys": {"status": {"stage": ["i"]}}
        })),
    })
    .unwrap();
    assert_eq!(config.profile, Profile::Standard);
    assert!(config.trust_repo_config);
    assert_eq!(status_keymap(&config, "status.stage"), vec!["z"]);
    assert_eq!(
        config.sections.default_visibility,
        Some(StatusOpen::Collapsed)
    );
    assert_eq!(config.diff.context, 11);
}

#[test]
fn status_open_visibility_defaults_to_auto_and_rejects_unknown_values() {
    let dir = TempDir::new().unwrap();
    let defaults = dir.path().join("auto.toml");
    write(&defaults, "profile = \"vim\"\n");
    assert_eq!(load(&defaults).unwrap().status_open(), StatusOpen::Auto);

    let named = dir.path().join("named.toml");
    write(&named, "[sections]\ndefault_visibility = \"collapsed\"\n");
    assert_eq!(load(&named).unwrap().status_open(), StatusOpen::Collapsed);

    let bad = dir.path().join("bad.toml");
    write(&bad, "[sections]\ndefault_visibility = \"hunks\"\n");
    let error = load(&bad).unwrap_err();
    assert!(error.to_string().contains("default_visibility"), "{error}");
    assert!(error.to_string().contains("bad.toml:2"), "{error}");
}

#[test]
fn profile_defaults_to_vim_and_typed_settings_parse() {
    let dir = TempDir::new().unwrap();
    let main = dir.path().join("main.toml");
    write(
        &main,
        "[diff]\ncontext = 7\n[ui]\nconfirm_discard = false\n[log]\ndefault_args = [\"--graph\"]\nmargin = 5\n",
    );
    let config = load(&main).unwrap();
    assert_eq!(config.profile, Profile::Vim);
    assert_eq!(config.diff.context, 7);
    assert!(!config.ui.confirm_discard);
    assert_eq!(config.log.default_args, vec!["--graph"]);
    assert_eq!(config.log.margin, Some(5));
}

#[test]
fn actions_title_style_defaults_to_plain_and_round_trips_all_values() {
    let dir = TempDir::new().unwrap();
    let main = dir.path().join("main.toml");
    write(&main, "");
    assert_eq!(load(&main).unwrap().actions.title_style, TitleStyle::Plain);

    for (value, style) in [
        ("plain", TitleStyle::Plain),
        ("mnemonic", TitleStyle::Mnemonic),
        ("path", TitleStyle::Path),
        ("mnemonicPath", TitleStyle::MnemonicPath),
    ] {
        assert_eq!(TitleStyle::parse(value), Ok(style));
        assert_eq!(style.as_str(), value);
        write(&main, &format!("[actions]\ntitle_style = \"{value}\"\n"));
        assert_eq!(load(&main).unwrap().actions.title_style, style);
    }
}

#[test]
fn invalid_actions_title_style_names_file_and_line() {
    let dir = TempDir::new().unwrap();
    let main = dir.path().join("main.toml");
    write(
        &main,
        "[diff]\ncontext = 7\n[actions]\ntitle_style = \"fancy\"\n",
    );
    let error = load(&main).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("main.toml:4: unknown title_style `fancy`"),
        "{error}"
    );
}

#[test]
fn repository_actions_title_style_overrides_the_user_layer() {
    let dir = TempDir::new().unwrap();
    let repo = TempDir::new().unwrap();
    let global = dir.path().join("global.toml");
    write(
        &global,
        "trust_repo_config = true\n[actions]\ntitle_style = \"mnemonic\"\n",
    );
    write(
        &repo.path().join(".magit-lsp.toml"),
        "[actions]\ntitle_style = \"path\"\n",
    );
    let config = load_config(&LoadOptions {
        config_path: Some(global),
        repo_path: Some(repo.path().to_path_buf()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(config.actions.title_style, TitleStyle::Path);
}

#[test]
fn obsolete_menus_save_scope_is_rejected_with_its_exact_name() {
    let dir = TempDir::new().unwrap();
    let main = dir.path().join("main.toml");
    write(
        &main,
        "[diff]\ncontext = 7\n[menus]\nsave_scope = \"repo\"\n",
    );
    let error = load(&main).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("main.toml:4: unknown setting `menus.save_scope`"),
        "{error}"
    );
}

#[test]
fn hot_reload_picks_up_changes_and_keeps_the_previous_config_on_error() {
    let dir = TempDir::new().unwrap();
    let main = dir.path().join("config.toml");
    write(&main, "[keys.status]\nstage = [\"q\"]\n");

    let service = ConfigService::load(LoadOptions {
        config_path: Some(main.clone()),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(
        service
            .keymap("status")
            .unwrap()
            .command("status.stage")
            .unwrap()
            .keys,
        vec!["q"]
    );

    write(&main, "[keys.status]\nstage = [\"w\"]\n");
    let mut reloaded = false;
    for _ in 0..40 {
        if service.reload(false).changed {
            reloaded = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    assert!(reloaded, "reload never observed the change");
    assert_eq!(
        service
            .keymap("status")
            .unwrap()
            .command("status.stage")
            .unwrap()
            .keys,
        vec!["w"]
    );

    write(&main, "[keys.common\nconfirm = [\"Enter\"]\n");
    let outcome = service.reload(false);
    assert_eq!(outcome.errors.len(), 1, "exactly one error");
    assert!(
        outcome.errors[0].to_string().contains("config.toml:"),
        "{}",
        outcome.errors[0]
    );
    assert_eq!(
        service
            .keymap("status")
            .unwrap()
            .command("status.stage")
            .unwrap()
            .keys,
        vec!["w"]
    );
}

// The config menu writes git configuration through the same command path a
// client uses: menu arguments select the scope, then a prompt supplies the
// value. These tests drive `Session::invoke_ui` so prompts are answered.
mod config_menu_actions {
    use magit_lsp::config::{ConfigService, LoadOptions, Profile};
    use magit_lsp::git::{ConfigScope, GitRepo};
    use magit_lsp::presentation::RichCapabilities;
    use magit_lsp::protocol::ViewInvokeParams;
    use magit_lsp::protocol::{KeyModifiers, KeymapDelivery};
    use magit_lsp::session::InvokeResult;
    use magit_lsp_test_support::{message_texts, RepoFixture, TestSession, TEN_LINES};
    use serde_json::{json, Value};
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

    fn fixture() -> RepoFixture {
        RepoFixture::new()
            .commit("init", [("f.txt", TEN_LINES)])
            .build()
            .0
    }

    fn invoke_setting(test: &mut TestSession, command: &str, args: Value) -> InvokeResult {
        test.session
            .invoke_ui(
                &ViewInvokeParams {
                    view_id: "v1".to_string(),
                    command: command.to_string(),
                    version: None,
                    args: Some(args),
                    cursor: None,
                    selection: None,
                },
                &test.ui,
            )
            .expect("invoke a config setting")
    }

    fn local_config(fixture: &RepoFixture) -> String {
        std::fs::read_to_string(fixture.path().join(".git/config")).unwrap_or_default()
    }

    #[test]
    fn user_name_with_global_scope_writes_user_config_and_leaves_local_unset() {
        let fixture = fixture();
        let (mut test, _initial) = TestSession::open_status(&fixture, Profile::Standard);
        test.ack();

        test.ui.reply_text(Some("Global Ada".to_string()));
        let result = invoke_setting(
            &mut test,
            "config.set-user-name",
            json!({"switches": ["-g"], "options": {}}),
        );
        assert!(
            message_texts(&result.effects)
                .iter()
                .any(|text| text.contains("Set user.name (global)")),
            "the write reports success: {:?}",
            result.effects
        );
        assert_eq!(
            fixture
                .git(&["config", "--global", "--get", "user.name"])
                .trim(),
            "Global Ada"
        );
        assert!(
            !local_config(&fixture).contains("user.name"),
            "a global write leaves the repository-local user.name unset"
        );
        fixture.git(&["config", "--global", "--unset-all", "user.name"]);
    }

    #[test]
    fn invalid_scope_missing_file_or_bad_value_reports_a_message_and_writes_nothing() {
        let fixture = fixture();
        let (mut test, _initial) = TestSession::open_status(&fixture, Profile::Standard);
        test.ack();

        for args in [
            json!({"switches": ["-l", "-g"], "options": {}}),
            json!({"switches": ["-f"], "options": {}}),
        ] {
            let result = invoke_setting(&mut test, "config.set-user-name", args);
            assert!(
                !message_texts(&result.effects).is_empty(),
                "an invalid scope reports a message: {:?}",
                result.effects
            );
        }

        // A rejected value is reported after the prompt and still writes nothing.
        test.ui.reply_text(Some("   ".to_string()));
        let result = invoke_setting(
            &mut test,
            "config.set-user-name",
            json!({"switches": ["-l"], "options": {}}),
        );
        assert!(
            !message_texts(&result.effects).is_empty(),
            "a bad value reports a message: {:?}",
            result.effects
        );
        assert!(
            !local_config(&fixture).contains("user.name"),
            "no failed attempt wrote a configuration value"
        );
    }

    #[test]
    fn pull_rebase_persists_every_value_and_unset_clears_it() {
        let fixture = fixture();
        let (mut test, _initial) = TestSession::open_status(&fixture, Profile::Standard);
        test.ack();

        for value in ["merges", "interactive"] {
            test.ui.reply_text(Some(value.to_string()));
            let result = invoke_setting(
                &mut test,
                "config.set-pull-rebase",
                json!({"switches": ["-l"], "options": {}}),
            );
            assert!(
                message_texts(&result.effects)
                    .iter()
                    .any(|text| text.contains("Set pull.rebase (local)")),
                "{value} is reported as written: {:?}",
                result.effects
            );
            let repo = GitRepo::open(fixture.path()).expect("open repository");
            assert_eq!(
                repo.config_get_scoped(&ConfigScope::Local, "pull.rebase")
                    .expect("read pull.rebase")
                    .as_deref(),
                Some(value)
            );
        }

        test.ui.reply_text(Some("unset".to_string()));
        invoke_setting(
            &mut test,
            "config.set-pull-rebase",
            json!({"switches": ["-l"], "options": {}}),
        );
        let repo = GitRepo::open(fixture.path()).expect("open repository");
        assert_eq!(
            repo.config_get_scoped(&ConfigScope::Local, "pull.rebase")
                .expect("read cleared pull.rebase"),
            None,
            "unset clears pull.rebase"
        );
    }

    #[test]
    fn unreadable_pull_rebase_value_renders_unreadable_in_the_menu() {
        let fixture = fixture();
        fixture.git(&["config", "--local", "pull.rebase", "bogus"]);
        let (mut test, _initial) = TestSession::open_status(&fixture, Profile::Standard);
        test.ack();

        let outcome = test.press("e");
        let (render, _keymap) = outcome.opened.first().expect("the config menu opens");
        let menu = test.menu(&render.view_id).expect("config menu model");
        let label = menu.item("r").expect("pull.rebase row").label().to_string();
        assert!(
            label.contains("unreadable"),
            "an invalid stored value renders unreadable: {label}"
        );
    }

    #[test]
    fn server_profile_write_persists_to_user_config_reloads_and_reannotates() {
        let dir = TempDir::new().unwrap();
        let user = dir.path().join("config.toml");
        std::fs::write(&user, "profile = \"vim\"\n").unwrap();
        let service = Arc::new(
            ConfigService::load(LoadOptions {
                config_path: Some(user.clone()),
                ..Default::default()
            })
            .unwrap(),
        );
        let fixture = fixture();
        let (mut test, _initial) = TestSession::open_status(&fixture, Profile::Standard);
        test.session_mut().set_config_service(service.clone());
        test.ack();

        test.ui.reply_text(Some("standard".to_string()));
        let result = invoke_setting(&mut test, "config.set-server-profile", json!({}));
        assert!(
            message_texts(&result.effects)
                .iter()
                .any(|text| text.contains("Set profile (user config)")),
            "the write reports success: {:?}",
            result.effects
        );
        assert_eq!(
            service.config().profile,
            Profile::Standard,
            "the service reloaded the effective profile"
        );
        let written = std::fs::read_to_string(&user).unwrap();
        assert!(
            written.contains("profile = \"standard\""),
            "the user config holds the new profile: {written}"
        );
        assert!(
            !local_config(&fixture).contains("profile"),
            "a server write never touches repository Git config"
        );
        let (render, _keymap) = result.opened.first().expect("the config menu reopens");
        let menu = test.menu(&render.view_id).expect("config menu model");
        assert_eq!(
            menu.item("P").expect("profile row").label(),
            "Set profile (standard)"
        );
    }

    #[test]
    fn rich_client_cannot_set_editor_managed_server_settings() {
        const MESSAGE: &str = "Managed by your editor, not this menu: keymaps come from the `profile` in your editor's setup (e.g. initialization options). No change was written.";
        let dir = TempDir::new().unwrap();
        let user = dir.path().join("config.toml");
        std::fs::write(&user, "profile = \"vim\"\n[status]\nkey_hints = true\n").unwrap();
        let service = Arc::new(
            ConfigService::load(LoadOptions {
                config_path: Some(user.clone()),
                ..Default::default()
            })
            .unwrap(),
        );
        let fixture = fixture();
        let (mut test, _initial) = TestSession::open_status(&fixture, Profile::Vim);
        test.session_mut().set_config_service(service.clone());
        test.session_mut().set_rich_capabilities(Some(rich_caps()));
        test.ack();

        test.press("e");
        let before_file = std::fs::read_to_string(&user).unwrap();
        let before_config = service.config();
        // A queued answer would be consumed by a prompt if one were wrongly
        // started; the refusal must not ask for a value at all.
        test.ui.reply_text(Some("standard".to_string()));
        let result = test.press("P");
        assert_eq!(
            message_texts(&result.effects),
            vec![MESSAGE],
            "the gated row reports why it is not settable: {:?}",
            result.effects
        );
        assert_eq!(
            std::fs::read_to_string(&user).unwrap(),
            before_file,
            "the user config is untouched"
        );
        assert!(
            Arc::ptr_eq(&service.config(), &before_config),
            "no reload replaced the effective configuration"
        );
        assert!(result.opened.is_empty(), "the menu did not reopen");
        assert!(
            !local_config(&fixture).contains("profile"),
            "a gated write never touches repository Git config"
        );
    }

    #[test]
    fn server_scalar_write_validates_before_writing_and_reannotates() {
        let dir = TempDir::new().unwrap();
        let user = dir.path().join("config.toml");
        std::fs::write(&user, "[diff]\ncontext = 3\n").unwrap();
        let service = Arc::new(
            ConfigService::load(LoadOptions {
                config_path: Some(user.clone()),
                ..Default::default()
            })
            .unwrap(),
        );
        let fixture = fixture();
        let (mut test, _initial) = TestSession::open_status(&fixture, Profile::Standard);
        test.session_mut().set_config_service(service.clone());
        test.ack();

        let before = std::fs::read_to_string(&user).unwrap();
        test.ui.reply_text(Some("not-a-number".to_string()));
        let invalid = invoke_setting(&mut test, "config.set-server-diff-context", json!({}));
        assert!(
            !message_texts(&invalid.effects).is_empty(),
            "an invalid value reports a message: {:?}",
            invalid.effects
        );
        assert_eq!(
            std::fs::read_to_string(&user).unwrap(),
            before,
            "an invalid value writes nothing"
        );
        assert_eq!(service.config().diff.context, 3);

        test.ui.reply_text(Some("9".to_string()));
        let valid = invoke_setting(&mut test, "config.set-server-diff-context", json!({}));
        assert!(
            message_texts(&valid.effects)
                .iter()
                .any(|text| text.contains("Set diff.context (user config)")),
            "the scalar write reports success: {:?}",
            valid.effects
        );
        assert!(
            std::fs::read_to_string(&user)
                .unwrap()
                .contains("context = 9"),
            "the user config holds the new scalar"
        );
        assert_eq!(service.config().diff.context, 9);
        let (render, _keymap) = valid.opened.first().expect("the config menu reopens");
        let menu = test.menu(&render.view_id).expect("config menu model");
        assert_eq!(
            menu.item("c").expect("diff.context row").label(),
            "Set diff.context (9)"
        );
    }
}
