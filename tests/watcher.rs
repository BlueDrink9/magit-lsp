//! Integration tests for the repository file watcher (R-3.5).
//!
//! Deterministic by construction: every wait polls with a bounded timeout and
//! small debounce values, never with sleeps.

use magit_lsp_test_support as common;

use common::stdio::TestServer;
use common::{init_repo, write};
use magit_lsp::watcher::{Refresh, RepoWatcher, WatcherConfig};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Test timing: a burst is debounced after 20 ms, and a lock is retried three
/// times 10 ms apart, so the whole test stays well inside a bounded wait.
fn test_config() -> WatcherConfig {
    WatcherConfig {
        debounce: Duration::from_millis(20),
        lock_retry_delay: Duration::from_millis(10),
        lock_retries: 3,
    }
}

/// How long any bounded poll may run before the test fails.
const WAIT: Duration = Duration::from_secs(5);

/// Wait for the next `Refresh` matching `predicate`, failing after `WAIT`.
fn wait_for(
    rx: &mpsc::Receiver<Refresh>,
    description: &str,
    predicate: impl Fn(&Refresh) -> bool,
) -> Refresh {
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(!remaining.is_zero(), "timed out waiting for {description}");
        match rx.recv_timeout(remaining.min(Duration::from_millis(50))) {
            Ok(refresh) if predicate(&refresh) => return refresh,
            Ok(Refresh::IndexLocked) => continue, // not the event under test
            Ok(Refresh::Changed(_)) => continue,
            Err(mpsc::RecvTimeoutError::Timeout) => continue,
            Err(error) => panic!("watcher channel broke while waiting for {description}: {error}"),
        }
    }
}

/// Assert no `Refresh` arrives within `quiet`, then drain and return whether
/// anything did.
fn nothing_within(rx: &mpsc::Receiver<Refresh>, quiet: Duration) -> bool {
    match rx.recv_timeout(quiet) {
        Ok(_) => false,
        Err(mpsc::RecvTimeoutError::Timeout) => true,
        Err(_) => false,
    }
}

/// Quiet window used to drain events the fixture queued before the watch armed.
///
/// Several times the test debounce, so a burst held by a coalescing backend
/// (FSEvents delivers events queued before registration once the stream arms)
/// has settled; still well inside `WAIT`.
const DRAIN_QUIET: Duration = Duration::from_millis(300);

/// Discard `Refresh`es until the channel is quiet for [`DRAIN_QUIET`], failing
/// after `WAIT`.
///
/// Setup runs Git (`git add`, `commit`) before `RepoWatcher::start`; a platform
/// that coalesces may still deliver those events after registration, and they
/// are correctly relevant (`index`, `refs/`), so a test asserting quiet must
/// drain them first and measure only the writes it performs afterwards.
fn drain_until_quiet(rx: &mpsc::Receiver<Refresh>) {
    let deadline = std::time::Instant::now() + WAIT;
    loop {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for the fixture's refreshes to settle"
        );
        if nothing_within(rx, DRAIN_QUIET.min(remaining)) {
            return;
        }
    }
}

#[test]
fn modifying_a_tracked_file_outside_the_editor_refreshes() {
    let (fixture, _repo) = init_repo();
    let repo = fixture.path().to_path_buf();
    let (tx, rx) = mpsc::channel();
    let mut watcher = RepoWatcher::start(&repo, test_config(), move |refresh| {
        tx.send(refresh).expect("send refresh");
    })
    .expect("start watcher");

    // The change happens outside the editor, like another process writing.
    write(&repo.join("f.txt"), "line1\nCHANGED\nline3\n");

    let refresh = wait_for(&rx, "the modified file", |refresh| match refresh {
        Refresh::Changed(paths) => paths
            .iter()
            .any(|path| path.file_name().is_some_and(|name| name == "f.txt")),
        Refresh::IndexLocked => false,
    });
    let Refresh::Changed(paths) = refresh else {
        unreachable!("wait_for returned only Changed");
    };
    assert!(paths.iter().any(|path| path.ends_with("f.txt")));

    watcher.join();
}

#[test]
fn debounce_collapses_a_burst_into_one_refresh() {
    let (fixture, _repo) = init_repo();
    let repo = fixture.path().to_path_buf();
    let (tx, rx) = mpsc::channel();
    // A burst is defined by every event landing inside one debounce window.
    // Under coverage instrumentation and CI load, notify's delivery of the
    // four writes can be spaced past the 20 ms test debounce — two windows,
    // hence two correct refreshes. Widen only this test's window so the four
    // writes stay one burst; 500 ms is still far below WAIT.
    let mut config = test_config();
    config.debounce = Duration::from_millis(500);
    let mut watcher = RepoWatcher::start(&repo, config, move |refresh| {
        tx.send(refresh).expect("send refresh");
    })
    .expect("start watcher");

    // Several writes inside one debounce window become a single burst.
    for line in ["a", "b", "c", "d"] {
        write(&repo.join("f.txt"), &format!("{line}\n"));
    }

    wait_for(&rx, "the burst's refresh", |refresh| {
        matches!(refresh, Refresh::Changed(_))
    });
    // Quiet check is 2x the debounce: a genuine duplicate within the window
    // still fails, while a correctly coalesced burst stays silent.
    assert!(
        nothing_within(&rx, Duration::from_millis(1000)),
        "one burst produced more than one refresh"
    );

    watcher.join();
}

#[test]
fn a_rescan_request_is_one_full_refresh_burst_without_a_loop() {
    let (fixture, _repo) = init_repo();
    let repo = fixture.path().to_path_buf();
    let (tx, rx) = mpsc::channel();
    let mut watcher = RepoWatcher::start(&repo, test_config(), move |refresh| {
        tx.send(refresh).expect("send refresh");
    })
    .expect("start watcher");

    // The fixture's commit ran before the watch armed; discard any coalesced
    // delivery of its relevant `.git/index` change so the burst measured below
    // belongs to `rescan()` alone.
    drain_until_quiet(&rx);

    // Arming leaves lost-event windows (the recursive walk is not atomic, a
    // platform may report a pathless rescan); the owner repairs them with one
    // synthetic full refresh through the debounce path.
    assert!(watcher.rescan(), "the watcher thread is running");

    let refresh = wait_for(&rx, "the rescan burst", |refresh| {
        matches!(refresh, Refresh::Changed(_))
    });
    // FSEvents may coalesce the fixture commit's relevant `.git/index` event
    // into this window, which legitimately joins the same batch; the owner
    // ignores burst members anyway (src/server.rs:649), so only require that
    // the repository root is named.
    let Refresh::Changed(paths) = refresh else {
        unreachable!("wait_for returned only Changed");
    };
    assert!(
        paths.contains(&repo),
        "the rescan burst names the repository root: {paths:?}"
    );
    assert!(
        nothing_within(&rx, Duration::from_millis(100)),
        "the rescan looped instead of settling on a quiet repository"
    );

    watcher.join();
}

#[test]
fn git_internals_do_not_trigger_a_refresh() {
    let (fixture, _repo) = init_repo();
    let repo = fixture.path().to_path_buf();
    let (tx, rx) = mpsc::channel();
    let mut watcher = RepoWatcher::start(&repo, test_config(), move |refresh| {
        tx.send(refresh).expect("send refresh");
    })
    .expect("start watcher");

    // The fixture's own Git commands ran before the watch armed; discard any
    // coalesced delivery of those (a relevant `.git/index` change) so the
    // assertion below measures only the noise writes.
    drain_until_quiet(&rx);

    // Noise: `.git` internals that never change what a view renders.
    std::fs::create_dir_all(repo.join(".git/objects/ab")).expect("create objects dir");
    write(&repo.join(".git/objects/ab/cd"), "blob");
    write(
        &repo.join(".git/config"),
        "[core]\n\trepositoryformatversion = 0\n",
    );
    write(&repo.join(".git/refs/heads/main.lock"), "");

    match rx.recv_timeout(Duration::from_millis(150)) {
        Err(mpsc::RecvTimeoutError::Timeout) => {}
        Ok(other) => panic!("git internals triggered a refresh: repo={repo:?} other={other:?}"),
        Err(error) => panic!("{error}"),
    }

    watcher.join();
}

#[test]
fn index_lock_defers_the_refresh_until_it_clears() {
    let (fixture, _repo) = init_repo();
    let repo = fixture.path().to_path_buf();
    let (tx, rx) = mpsc::channel();
    let mut watcher = RepoWatcher::start(&repo, test_config(), move |refresh| {
        tx.send(refresh).expect("send refresh");
    })
    .expect("start watcher");

    // A concurrent Git mutation holds the lock.
    write(&repo.join(".git/index.lock"), "");
    write(&repo.join("f.txt"), "line1\nline2 CHANGED\nline3\n");

    // The retries cannot outlive the lock, so the watcher reports it once
    // instead of racing the mutation or failing.
    let first = wait_for(&rx, "the lock report", |refresh| {
        matches!(refresh, Refresh::IndexLocked)
    });
    assert_eq!(first, Refresh::IndexLocked);
    assert!(
        nothing_within(&rx, Duration::from_millis(80)),
        "the lock was reported more than once"
    );

    // Git releases the lock; the deferred burst now fires.
    std::fs::remove_file(repo.join(".git/index.lock")).expect("remove lock");
    let refresh = wait_for(&rx, "the deferred refresh", |refresh| {
        matches!(refresh, Refresh::Changed(_))
    });
    let Refresh::Changed(paths) = refresh else {
        unreachable!("wait_for returned only Changed");
    };
    assert!(paths.iter().any(|path| path.ends_with("f.txt")));

    watcher.join();
}

#[test]
fn stopping_the_watcher_ends_its_thread() {
    let (fixture, _repo) = init_repo();
    let repo = fixture.path().to_path_buf();
    let (tx, rx) = mpsc::channel();
    let mut watcher = RepoWatcher::start(&repo, test_config(), move |refresh| {
        tx.send(refresh).expect("send refresh");
    })
    .expect("start watcher");

    watcher.join();
    // After a stop the channel is closed; further changes must not arrive.
    assert!(matches!(
        rx.try_recv(),
        Err(mpsc::TryRecvError::Disconnected)
    ));
}

/// A test-only file whose existence holds the server's watcher arm walk.
///
/// `MAGIT_LSP_WATCH_ARM_GATE` makes [`ensure_watcher`] block after its start
/// marker until the file disappears, so a test can prove a dispatch returned
/// while the recursive walk was still pending. A release build ignores it.
struct ArmGate {
    path: PathBuf,
}

impl ArmGate {
    fn hold(dir: &Path) -> Self {
        let path = dir.join("watcher-arm-gate");
        write(&path, "hold the watcher arm\n");
        Self { path }
    }

    fn env(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    fn release(&self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The server trace file for a client trace path (see `runner::TRACE_ENV`).
fn server_trace(trace: &Path) -> PathBuf {
    PathBuf::from(format!("{}.server", trace.display()))
}

/// Every server trace record written so far.
fn trace_records(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .collect()
}

/// Poll the server trace until `predicate` holds, failing after [`WAIT`].
fn wait_for_trace(trace: &Path, what: &str, predicate: impl Fn(&[Value]) -> bool) -> Vec<Value> {
    let deadline = Instant::now() + WAIT;
    loop {
        let records = trace_records(trace);
        if predicate(&records) {
            return records;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}: {records:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Poll the server's captured stderr until one line contains every `needle`.
fn wait_for_log_line(server: &mut TestServer, what: &str, needles: &[&str]) {
    let deadline = Instant::now() + WAIT;
    loop {
        let log = server.stderr_text();
        if log
            .lines()
            .any(|line| needles.iter().all(|needle| line.contains(needle)))
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "the server log never showed {what}:\n{log}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn repo_param(path: &Path) -> Value {
    json!(path.to_string_lossy())
}

/// Open a status view and acknowledge its deferred completion render.
///
/// Returns the view id and the acknowledged render version, so a later key
/// cites the version the client applied rather than the loading one.
fn open_status_versioned(server: &mut TestServer, id: i64, repo: &Value) -> (String, u64) {
    server.send(json!({
        "jsonrpc": "2.0", "id": id, "method": "view/open",
        "params": {
            "kind": "status",
            "args": {"repo_path": repo},
            "viewport": {"cols": 100, "rows": 40},
            "traceId": id,
        },
    }));
    let opened = server.response_with_id(id);
    assert!(opened["error"].is_null(), "{opened}");
    let view = opened["result"]["id"]
        .as_str()
        .expect("status view id")
        .to_string();
    let loading = server.recv();
    assert_eq!(loading["method"], json!("view/render"), "{loading}");
    let loading_version = loading["params"]["version"]
        .as_u64()
        .expect("loading render version");
    let keymap = server.recv();
    assert_eq!(keymap["method"], json!("view/keymap"), "{keymap}");
    let ready = server.wait_for_view_render_after(&view, loading_version);
    let version = ready["params"]["version"]
        .as_u64()
        .expect("ready render version");
    server.send(json!({"jsonrpc":"2.0","method":"view/rendered",
        "params":{"viewId":view,"version":version}}));
    (view, version)
}

/// Wait until the gated arm for trace `id` has emitted its start marker, so the
/// repository's single-flight arm is claimed before the test drives more keys.
fn wait_for_watcher_start(trace: &Path, id: i64) {
    wait_for_trace(trace, "the gated watcher walk start", |records| {
        records.iter().any(|record| {
            record["id"] == json!(id) && record["event"] == json!("phase_watcher_setup_start")
        })
    });
}

fn armed_count(records: &[Value]) -> usize {
    records
        .iter()
        .filter(|record| {
            record["event"] == json!("phase_watcher_setup")
                && record["detail"]["outcome"] == json!("armed")
        })
        .count()
}

fn start_count(records: &[Value]) -> usize {
    records
        .iter()
        .filter(|record| record["event"] == json!("phase_watcher_setup_start"))
        .count()
}

/// A key whose outcome pushes a view arms the watcher off the calling thread.
///
/// The status open arms on a deferred task, which the gate holds after its
/// start marker. Pressing `l` (the log menu) then must not walk the tree on the
/// key's handler thread: its response lands while the arm is still gated, and
/// releasing the gate yields exactly one walk and one armed watcher.
#[test]
fn a_menu_key_arms_the_watcher_off_the_calling_thread() {
    magit_lsp_test_support::cargo_server_binary!();
    let (fixture, _repo) = init_repo();
    let repo = repo_param(fixture.path());
    let control = tempfile::tempdir().unwrap();
    let gate = ArmGate::hold(control.path());
    let trace = control.path().join("menu-key-arm");
    let trace_env = trace.to_string_lossy().into_owned();
    let gate_env = gate.env();
    let mut server = TestServer::spawn(&[
        ("MAGIT_LSP_TRACE", trace_env.as_str()),
        ("MAGIT_LSP_WATCH_ARM_GATE", gate_env.as_str()),
    ]);
    assert!(server.initialize_rich(json!({}))["error"].is_null());

    let (view, version) = open_status_versioned(&mut server, 2, &repo);
    let trace_path = server_trace(&trace);
    wait_for_watcher_start(&trace_path, 2);

    server.send(json!({
        "jsonrpc": "2.0", "id": 3, "method": "view/key",
        "params": {
            "viewId": view, "version": version, "key": "l",
            "editorMode": "normal", "cursor": {"line": 0, "column": 0},
            "traceId": 3,
        },
    }));
    let records = wait_for_trace(
        &trace_path,
        "the menu key's handler_end while the arm is gated",
        |records| {
            records
                .iter()
                .any(|record| record["id"] == json!(3) && record["event"] == json!("handler_end"))
        },
    );
    assert!(
        gate.path.exists(),
        "the menu key walked while the arm was gated: {records:?}"
    );
    let response = server.response_with_id(3);
    assert!(
        response["result"]["effects"]
            .as_array()
            .is_some_and(|effects| effects
                .iter()
                .any(|effect| effect["type"] == json!("pushView"))),
        "the key must push the log menu view: {response}"
    );

    gate.release();
    let records = wait_for_trace(&trace_path, "the single armed watcher", |records| {
        armed_count(records) == 1
    });
    assert_eq!(
        start_count(&records),
        1,
        "one walk per repository: {records:?}"
    );
    assert_eq!(armed_count(&records), 1, "{records:?}");
    wait_for_log_line(
        &mut server,
        "the armed watcher marker",
        &["repository watcher armed"],
    );
    server.shutdown_and_exit();
}

/// Duplicate arms for one repository collapse into the walk already running.
///
/// With the status arm gated, two more views in the same repository each ask
/// to arm. Both requests answer while the walk is held and contribute no second
/// walk once the gate is released.
#[test]
fn concurrent_watcher_arms_collapse_to_one_walk() {
    magit_lsp_test_support::cargo_server_binary!();
    let (fixture, _repo) = init_repo();
    let repo = repo_param(fixture.path());
    let control = tempfile::tempdir().unwrap();
    let gate = ArmGate::hold(control.path());
    let trace = control.path().join("concurrent-arms");
    let trace_env = trace.to_string_lossy().into_owned();
    let gate_env = gate.env();
    let mut server = TestServer::spawn(&[
        ("MAGIT_LSP_TRACE", trace_env.as_str()),
        ("MAGIT_LSP_WATCH_ARM_GATE", gate_env.as_str()),
    ]);
    assert!(server.initialize_rich(json!({}))["error"].is_null());

    let (_status, _version) = open_status_versioned(&mut server, 2, &repo);
    let trace_path = server_trace(&trace);
    wait_for_watcher_start(&trace_path, 2);

    for id in [3, 4] {
        server.send(json!({
            "jsonrpc": "2.0", "id": id, "method": "view/open",
            "params": {
                "kind": "process-log",
                "args": {"repo_path": &repo},
                "viewport": {"cols": 100, "rows": 40},
                "traceId": id,
            },
        }));
    }
    let records = wait_for_trace(&trace_path, "both joined opens' handler_end", |records| {
        [3, 4].iter().all(|id| {
            records
                .iter()
                .any(|record| record["id"] == json!(id) && record["event"] == json!("handler_end"))
        })
    });
    assert!(
        gate.path.exists(),
        "an arm walked while the walk was gated: {records:?}"
    );
    // The two responses may arrive in either order.
    let mut answered = Vec::new();
    while answered.len() < 2 {
        let message = server.recv();
        let id = message["id"].as_i64();
        if matches!(id, Some(3 | 4)) {
            assert!(message["error"].is_null(), "{message}");
            answered.push(id.unwrap());
        } else {
            server.notifications.push(message);
        }
    }

    gate.release();
    let records = wait_for_trace(&trace_path, "the single armed watcher", |records| {
        armed_count(records) == 1
    });
    assert_eq!(
        start_count(&records),
        1,
        "duplicate arms walked more than once: {records:?}"
    );
    assert_eq!(armed_count(&records), 1, "{records:?}");
    server.shutdown_and_exit();
}

/// An arm that lands after the repository's last view closed is dropped.
///
/// The gated arm outlives the status view it was armed for. Releasing it must
/// skip arming rather than strand a watcher with no view to refresh.
#[test]
fn an_arm_after_the_last_view_closed_is_dropped() {
    magit_lsp_test_support::cargo_server_binary!();
    let (fixture, _repo) = init_repo();
    let repo = repo_param(fixture.path());
    let control = tempfile::tempdir().unwrap();
    let gate = ArmGate::hold(control.path());
    let trace = control.path().join("dropped-arm");
    let trace_env = trace.to_string_lossy().into_owned();
    let gate_env = gate.env();
    let mut server = TestServer::spawn(&[
        ("MAGIT_LSP_TRACE", trace_env.as_str()),
        ("MAGIT_LSP_WATCH_ARM_GATE", gate_env.as_str()),
    ]);
    assert!(server.initialize_rich(json!({}))["error"].is_null());

    let (view, _version) = open_status_versioned(&mut server, 2, &repo);
    let trace_path = server_trace(&trace);
    wait_for_watcher_start(&trace_path, 2);

    server.send(json!({
        "jsonrpc": "2.0", "id": 3, "method": "view/close",
        "params": {"viewId": view, "traceId": 3},
    }));
    let closed = server.response_with_id(3);
    assert!(closed["error"].is_null(), "{closed}");

    gate.release();
    let records = wait_for_trace(&trace_path, "the dropped watcher arm", |records| {
        records.iter().any(|record| {
            record["event"] == json!("phase_watcher_setup")
                && record["detail"]["outcome"] == json!("skipped")
        })
    });
    assert_eq!(
        armed_count(&records),
        0,
        "a watcher was stranded after the last view closed: {records:?}"
    );
    assert!(
        !server.stderr_text().contains("repository watcher armed"),
        "a watcher was stranded after the last view closed:\n{}",
        server.stderr_text()
    );
    server.shutdown_and_exit();
}
