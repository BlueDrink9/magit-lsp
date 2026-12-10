//! Git-absorb integration: PATH-gated `git absorb` / `git absorb --and-rebase`.
//!
//! PATH manipulation is scoped to a re-executed child of the test binary
//! (the `errors.rs` fake-git precedent); the parent environment is never
//! mutated.

use super::*;

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

const REPO_URL: &str = "https://github.com/tummychow/git-absorb";

/// Spawn this test binary as a child with `vars` added to its environment.
fn spawn_child(name: &str, vars: &[(&str, &str)], path: &std::ffi::OsStr) -> std::process::Output {
    let mut command = std::process::Command::new(std::env::current_exe().expect("test binary"));
    command.args(["--exact", name]).env("PATH", path);
    for (key, value) in vars {
        command.env(key, value);
    }
    command.output().expect("run absorb child")
}

/// Assert the child succeeded, quoting its output on failure.
fn assert_child_ok(name: &str, output: &std::process::Output) {
    assert!(
        output.status.success(),
        "{name} child failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The absolute path of `name` on the parent's `PATH`.
fn real_on_path(name: &str) -> PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").expect("PATH"))
        .map(|dir| dir.join(name))
        .find(|path| path.is_file())
        .unwrap_or_else(|| panic!("{name} is not on PATH"))
}

/// Write `script` as an executable file named `name` in `dir`.
fn write_executable(dir: &std::path::Path, name: &str, script: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, script).expect("write fake executable");
    let mut permissions = std::fs::metadata(&path)
        .expect("fake metadata")
        .permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&path, permissions).expect("chmod fake executable");
    path
}

/// `PATH` with `dirs` first, then the parent's `PATH`.
fn prepend_path(dirs: &[PathBuf]) -> std::ffi::OsString {
    let mut paths: Vec<PathBuf> = dirs.to_vec();
    paths.extend(std::env::split_paths(
        &std::env::var_os("PATH").expect("PATH"),
    ));
    std::env::join_paths(paths).expect("join PATH")
}

/// Invoke `command` on a fresh status session; effects own their data, so the
/// fixture can drop before the caller asserts.
fn invoke_fresh(command: &str) -> (Vec<Effect>, bool) {
    let (tmp, _) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    let mut test = TestSession::new(tmp.path().to_string_lossy().into_owned(), Profile::Vim);
    test.open_status_view(STATUS_VIEWPORT);
    let result = test.invoke(command);
    (result.effects, result.render.is_some())
}

fn warns_of(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Message {
                level: MessageLevel::Warn,
                text,
                ..
            } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn infos_of(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Message {
                level: MessageLevel::Info,
                text,
                ..
            } => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[cfg(unix)]
#[test]
fn absorb_runs_git_absorb_with_expected_args() {
    const CHILD: &str = "MAGIT_LSP_ABSORB_PRESENT_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let bin = tempfile::TempDir::new().expect("fake bin");
        let log = bin.path().join("argv.log");
        write_executable(
            bin.path(),
            "git-absorb",
            &format!(
                "#!/bin/sh\necho \"called $#\" >> \"{}\"\nif [ \"$#\" -gt 0 ]; then printf '%s\\n' \"$@\" >> \"{}\"; fi\n",
                log.display(),
                log.display()
            ),
        );
        let output = spawn_child(
            "absorb::absorb_runs_git_absorb_with_expected_args",
            &[
                (CHILD, "1"),
                ("MAGIT_LSP_ABSORB_LOG", &log.to_string_lossy()),
            ],
            &prepend_path(&[bin.path().to_path_buf()]),
        );
        assert_child_ok("absorb present", &output);
        // `git absorb` dispatches to `git-absorb` without the subcommand word:
        // the plain call passes no args, the rebase call passes --and-rebase.
        assert_eq!(
            std::fs::read_to_string(&log).expect("read argv log"),
            "called 0\ncalled 1\n--and-rebase\n"
        );
        return;
    }

    let (effects, refreshed) = invoke_fresh("commit.absorb");
    assert!(
        infos_of(&effects)
            .iter()
            .any(|text| text.contains("Absorbed staged changes") && !text.contains("rebased")),
        "absorb must report success: {effects:?}"
    );
    assert!(warns_of(&effects).is_empty(), "{effects:?}");
    assert!(refreshed, "absorb must refresh");

    let (effects, refreshed) = invoke_fresh("commit.absorb-and-rebase");
    assert!(
        infos_of(&effects)
            .iter()
            .any(|text| text.contains("rebased")),
        "absorb-and-rebase must report success: {effects:?}"
    );
    assert!(warns_of(&effects).is_empty(), "{effects:?}");
    assert!(refreshed, "absorb-and-rebase must refresh");
}

#[cfg(unix)]
#[test]
fn absorb_without_git_absorb_warns_with_install_guidance() {
    const CHILD: &str = "MAGIT_LSP_ABSORB_MISSING_CHILD";
    if std::env::var_os(CHILD).is_none() {
        // A PATH mirroring the parent's executables except git-absorb: the
        // probe cannot resolve it, while Git's auxiliary shell helpers
        // (notably the `basename`/`sed`/`uname` used by Homebrew's
        // git-submodule on macOS) keep resolving. Child-only; the parent
        // environment is untouched.
        let bin = tempfile::TempDir::new().expect("scrubbed bin");
        let mut seen = std::collections::HashSet::new();
        for dir in std::env::split_paths(&std::env::var_os("PATH").expect("PATH")) {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let name = entry.file_name();
                if name == "git-absorb" || !seen.insert(name.clone()) {
                    continue;
                }
                let target = entry.path();
                if target.is_file() {
                    let _ = std::os::unix::fs::symlink(&target, bin.path().join(&name));
                }
            }
        }
        for name in ["git", "sh"] {
            if !bin.path().join(name).exists() {
                std::os::unix::fs::symlink(real_on_path(name), bin.path().join(name))
                    .expect("link tool");
            }
        }
        let output = spawn_child(
            "absorb::absorb_without_git_absorb_warns_with_install_guidance",
            &[(CHILD, "1")],
            std::env::join_paths([bin.path().to_path_buf()])
                .expect("join PATH")
                .as_os_str(),
        );
        assert_child_ok("absorb missing", &output);
        return;
    }

    let (tmp, _) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    let mut test = TestSession::new(tmp.path().to_string_lossy().into_owned(), Profile::Vim);
    test.open_status_view(STATUS_VIEWPORT);
    for command in ["commit.absorb", "commit.absorb-and-rebase"] {
        let result = test.invoke(command);
        let warns = warns_of(&result.effects);
        assert!(
            !warns.is_empty(),
            "{command} must warn: {:?}",
            result.effects
        );
        for text in &warns {
            assert!(text.contains("git-absorb"), "{command}: {text}");
            assert!(text.contains(REPO_URL), "{command}: {text}");
            assert!(
                !text.contains("failed to run git"),
                "{command} must not be a generic spawn error: {text}"
            );
        }
        assert!(
            infos_of(&result.effects).is_empty(),
            "{command} must not report success: {:?}",
            result.effects
        );
        assert!(result.render.is_some(), "{command} must still refresh");
    }
    // Startup succeeded above, and an unrelated op still works (A5).
    let refresh = test.invoke("common.refresh");
    assert!(
        warns_of(&refresh.effects).is_empty(),
        "{:?}",
        refresh.effects
    );
    // Nothing was installed or written beside the repo (A3).
    assert!(
        !tmp.path().join("git-absorb").exists(),
        "no git-absorb binary may be written"
    );
}

#[cfg(unix)]
#[test]
fn absorb_failure_propagates_stderr_without_success() {
    const CHILD: &str = "MAGIT_LSP_ABSORB_FAILURE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let bin = tempfile::TempDir::new().expect("fake bin");
        write_executable(
            bin.path(),
            "git-absorb",
            "#!/bin/sh\necho 'absorb-test-failure: no one to absorb to' >&2\nexit 1\n",
        );
        let output = spawn_child(
            "absorb::absorb_failure_propagates_stderr_without_success",
            &[(CHILD, "1")],
            &prepend_path(&[bin.path().to_path_buf()]),
        );
        assert_child_ok("absorb failure", &output);
        return;
    }

    let (effects, _) = invoke_fresh("commit.absorb");
    let stderr_surfaced = effects.iter().any(|effect| match effect {
        Effect::Message { text, detail, .. } => {
            text.contains("absorb-test-failure")
                || detail
                    .as_deref()
                    .is_some_and(|detail| detail.contains("absorb-test-failure"))
        }
        _ => false,
    });
    assert!(
        stderr_surfaced,
        "git-absorb stderr must surface: {effects:?}"
    );
    assert!(
        infos_of(&effects).is_empty(),
        "a failing absorb must not report success: {effects:?}"
    );
}

#[cfg(unix)]
#[test]
fn absorb_probe_checks_executability_without_running() {
    const CHILD: &str = "MAGIT_LSP_ABSORB_NONEXEC_CHILD";
    if std::env::var_os(CHILD).is_none() {
        // A non-executable file named git-absorb: the probe must treat it as
        // missing without attempting to run it.
        let bin = tempfile::TempDir::new().expect("fake bin");
        std::fs::write(bin.path().join("git-absorb"), "#!/bin/sh\nexit 99\n")
            .expect("write non-executable git-absorb");
        let output = spawn_child(
            "absorb::absorb_probe_checks_executability_without_running",
            &[(CHILD, "1")],
            &prepend_path(&[bin.path().to_path_buf()]),
        );
        assert_child_ok("absorb non-executable", &output);
        return;
    }

    let (effects, _) = invoke_fresh("commit.absorb");
    let warns = warns_of(&effects);
    assert!(!warns.is_empty(), "{effects:?}");
    for text in &warns {
        assert!(text.contains("git-absorb"), "{text}");
        assert!(text.contains(REPO_URL), "{text}");
    }
}
