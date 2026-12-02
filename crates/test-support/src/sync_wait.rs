//! Timing-agnostic synchronization for live-server tests.
//!
//! A real server binary over stdio cannot be put on a virtual clock, so a test
//! that needs "nothing more will happen" must not wait for a quiet window: a
//! slow runner can stretch that window, and a fast one can hide a regression.
//! The harness instead uses two sound tools.
//!
//! * **In-band fences.** `$` frames are written by one `writer_loop` that drains
//!   the channel in send order and flushes per frame, so wire order equals
//!   channel send order. A request handled on the reader's ordered lane
//!   (`workspace/executeCommand` plain arms and draft barriers) has its response
//!   enqueued after every frame those producers sent earlier; every frame the
//!   client received before that response is therefore the complete set from
//!   the ordered lane. Unordered producers (spawned handler tasks, the progress
//!   announcer, the config poll, the watcher) can send after any fence, so a
//!   fence never proves global quiescence — only absence on its own lane.
//! * **Record then assert.** [`ClientPump`] keeps a [`Transcript`] of every
//!   frame it sends and receives in causally accurate order. [`assert_absent_before`]
//!   waits for a *positive* terminal event (each progress token's `end`), fences
//!   the ordered lane, and hands the complete pre-fence record to the pure
//!   checkers here. The checkers can be driven from hand-made logs, so their
//!   negative controls run without a server.
//!
//! Every wait in this module is bounded only as a generous hang guard; the
//! assertions themselves are event-based, never elapsed-time based.

use crate::client_pump::{ClientPump, Transcript};
use crate::stdio::TestServer;
use serde_json::Value;
use std::collections::HashMap;

/// Child environment key the server reads for its watcher debounce.
pub const WATCH_DEBOUNCE_ENV: &str = "MAGIT_LSP_WATCH_DEBOUNCE_MS";

/// Environment variable that seeds [`crate::fake_git::ChaosGit`]'s per-git-call
/// delays.
pub const CHAOS_SEED_ENV: &str = "MAGIT_LSP_TEST_CHAOS_SEED";

/// The phase of one work-done progress token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The token was announced.
    Begin,
    /// The token reported intermediate work.
    Report,
    /// The token reached its terminal state.
    End,
}

/// One frame of the LSP work-done contract, reduced to what the harness asserts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The server asked the client to create `token` under request `id`.
    ///
    /// The server allocates create ids as `magit-lsp/outbound/<n>` strings, so
    /// the id is kept in its JSON-RPC text form.
    Create {
        /// JSON-RPC request id of the create request, as text.
        id: String,
        /// Opaque progress token.
        token: String,
    },
    /// The client acknowledged the create request `id`.
    Ack {
        /// JSON-RPC request id being acknowledged, as text.
        id: String,
    },
    /// A `$/progress` phase for `token`.
    Progress {
        /// Opaque progress token.
        token: String,
        /// Announced phase.
        phase: Phase,
    },
    /// The client asked the server to cancel `token`.
    Cancel {
        /// Opaque progress token.
        token: String,
    },
}

/// A JSON-RPC request id in comparable text form (string or integer).
fn id_key(id: &Value) -> Option<String> {
    match id {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// The `Phase` a `$/progress` kind names, if it is a work-done kind.
fn phase_of(kind: &str) -> Option<Phase> {
    match kind {
        "begin" => Some(Phase::Begin),
        "report" => Some(Phase::Report),
        "end" => Some(Phase::End),
        _ => None,
    }
}

/// The work-done events a transcript records, in causal order.
///
/// A create request is a server-to-client request, so its `Event::Create` comes
/// from the received frame and its `Event::Ack` from the client's reply; the
/// transcript keeps them in the order they crossed the pump. Responses are only
/// read as acknowledgements when their id matches a create request, so unrelated
/// null results never become `Ack`s.
pub fn events(transcript: &[Transcript]) -> Vec<Event> {
    let mut creates: HashMap<String, String> = HashMap::new();
    for entry in transcript {
        if let Transcript::Received(frame) = entry {
            if frame["method"] == "window/workDoneProgress/create" {
                if let (Some(id), Some(token)) =
                    (id_key(&frame["id"]), frame["params"]["token"].as_str())
                {
                    creates.insert(id, token.to_string());
                }
            }
        }
    }
    let mut events = Vec::new();
    for entry in transcript {
        match entry {
            Transcript::Received(frame) => {
                if frame["method"] == "window/workDoneProgress/create" {
                    if let (Some(id), Some(token)) =
                        (id_key(&frame["id"]), frame["params"]["token"].as_str())
                    {
                        events.push(Event::Create {
                            id,
                            token: token.to_string(),
                        });
                    }
                } else if frame["method"] == "$/progress" {
                    if let (Some(token), Some(kind)) = (
                        frame["params"]["token"].as_str(),
                        frame["params"]["value"]["kind"].as_str(),
                    ) {
                        if let Some(phase) = phase_of(kind) {
                            events.push(Event::Progress {
                                token: token.to_string(),
                                phase,
                            });
                        }
                    }
                }
            }
            Transcript::Sent(frame) => {
                if frame["method"] == "window/workDoneProgress/cancel" {
                    if let Some(token) = frame["params"]["token"].as_str() {
                        events.push(Event::Cancel {
                            token: token.to_string(),
                        });
                    }
                } else if let Some(id) = id_key(&frame["id"]) {
                    if creates.contains_key(&id) && frame["result"] == Value::Null {
                        events.push(Event::Ack { id });
                    }
                }
            }
        }
    }
    events
}

/// Every token a log creates, in first-seen order.
fn created_tokens(log: &[Event]) -> Vec<&str> {
    let mut tokens: Vec<&str> = Vec::new();
    for event in log {
        if let Event::Create { token, .. } = event {
            if !tokens.contains(&token.as_str()) {
                tokens.push(token);
            }
        }
    }
    tokens
}

/// The phases a log records for `token`, in order.
fn phases(log: &[Event], token: &str) -> Vec<Phase> {
    log.iter()
        .filter_map(|event| match event {
            Event::Progress { token: at, phase } if at == token => Some(*phase),
            _ => None,
        })
        .collect()
}

/// Assert every created token is framed `begin`, reports, then one `end`.
///
/// This is the framing half of the record contract: a token whose first phase is
/// not `begin`, whose last phase is not `end`, or that reports after its `end`
/// is a broken handshake.
pub fn assert_framing(log: &[Event]) {
    for token in created_tokens(log) {
        let phases = phases(log, token);
        assert!(
            !phases.is_empty(),
            "progress token {token:?} has a create request but no $/progress frame"
        );
        assert_eq!(
            phases.first(),
            Some(&Phase::Begin),
            "progress token {token:?} does not begin with `begin`: {phases:?}"
        );
        assert_eq!(
            phases.last(),
            Some(&Phase::End),
            "progress token {token:?} does not end with `end`: {phases:?}"
        );
        assert!(
            phases[1..phases.len() - 1]
                .iter()
                .all(|phase| *phase == Phase::Report),
            "progress token {token:?} has a phase outside begin…report…end: {phases:?}"
        );
    }
}

/// Assert each created token reaches exactly one terminal `end`.
///
/// A doubled `end` fails: after the one terminal event the server's progress
/// mutex makes any further `$` frame for the token impossible, so a second end
/// means the record (or the server) is wrong.
pub fn assert_ends_once(log: &[Event]) {
    let mut ends: HashMap<&str, usize> = HashMap::new();
    for event in log {
        if let Event::Progress {
            token,
            phase: Phase::End,
        } = event
        {
            *ends.entry(token).or_default() += 1;
        }
    }
    for token in created_tokens(log) {
        let count = ends.get(token).copied().unwrap_or_default();
        assert_eq!(
            count, 1,
            "progress token {token:?} must end exactly once, ended {count} times"
        );
    }
}

/// Assert each create request was acknowledged before its token's `end`.
///
/// A reordered record where a token ends before its create was acknowledged
/// fails, and so does a missing acknowledgement.
pub fn assert_ack_before_end(log: &[Event]) {
    for event in log {
        let Event::Create { id, token } = event else {
            continue;
        };
        let ack = log
            .iter()
            .position(|candidate| matches!(candidate, Event::Ack { id: at } if at == id))
            .unwrap_or_else(|| panic!("progress token {token:?} was never acknowledged ({id})"));
        let end = log
            .iter()
            .position(|candidate| {
                matches!(candidate, Event::Progress { token: at, phase: Phase::End } if at == token)
            })
            .unwrap_or_else(|| panic!("progress token {token:?} never ended"));
        assert!(
            ack < end,
            "progress token {token:?} ended before its create was acknowledged: {log:?}"
        );
    }
}

/// Assert a recorded work-done transcript satisfies the whole contract.
///
/// [`assert_absent_before`] runs this over the complete pre-fence record it
/// returns, so a record with broken `begin…end` framing, a doubled `end` or an
/// acknowledgement after the end fails here.
pub fn assert_complete_record(log: &[Event]) {
    assert_framing(log);
    assert_ends_once(log);
    assert_ack_before_end(log);
}

/// Wait for every token's terminal `end`, fence the ordered lane, and return
/// the complete pre-fence record.
///
/// `fence` must send a request the server handles on its ordered reader lane
/// (a plain `workspace/executeCommand` arm or a draft barrier) and return its
/// id; a `view/resync` or `view/invoke` fence is unsound because those requests
/// run in unordered tasks. Once the fence's response is observed, every frame
/// the client received before it is the complete pre-fence set, so the returned
/// log is the record to check. The helper asserts that no token which had
/// already ended sent another frame before the fence response and then runs
/// [`assert_complete_record`] over the whole transcript; callers that need to
/// inspect or re-check the record do so on the returned log.
pub fn assert_absent_before(
    client: &mut ClientPump,
    fence: impl FnOnce(&mut ClientPump) -> i64,
) -> Vec<Event> {
    // Positive terminal event, never a quiet window: every token already created
    // has its `end` on the wire. The wait is bounded only as a hang guard, and a
    // timeout names the tokens still open.
    const TERMINAL_WAIT: std::time::Duration = std::time::Duration::from_secs(15);
    let deadline = std::time::Instant::now() + TERMINAL_WAIT;
    loop {
        let log = events(&client.transcript);
        let tokens = created_tokens(&log);
        let open: Vec<&str> = tokens
            .iter()
            .copied()
            .filter(|token| !phases(&log, token).contains(&Phase::End))
            .collect();
        if !tokens.is_empty() && open.is_empty() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no terminal `end` for progress tokens {open:?} after {TERMINAL_WAIT:?}\nlast sent: {:?}\nserver stderr:\n{}",
            client.server.sent.last(),
            client.server.stderr_text(),
        );
        client.step();
    }
    let settled: Vec<String> = created_tokens(&events(&client.transcript))
        .into_iter()
        .map(str::to_string)
        .collect();
    let mark = client.transcript.len();

    let fence_id = fence(client);
    let _ = client.until_response(fence_id);

    let after = events(&client.transcript[mark..]);
    for event in &after {
        if let Event::Progress { token, .. } = event {
            assert!(
                !settled.contains(token),
                "progress token {token:?} sent a frame after its terminal end and before the \
                 ordered-lane fence response: {event:?}"
            );
        }
    }

    let log = events(&client.transcript);
    assert_complete_record(&log);
    log
}

/// Wait for every token's terminal `end` on a raw [`TestServer`], fence the
/// ordered lane, and return the complete pre-fence record.
///
/// This is the raw-transport twin of [`assert_absent_before`], for tests that
/// drive [`TestServer`] directly because their real editor-helper flow does not
/// fit the [`ClientPump`] editor model. [`TestServer::transcript`] records every
/// frame in causal order, so the same terminal wait, ordered-lane fence and
/// pure checks apply. `fence` must send a request the server handles on its
/// ordered reader lane (a plain `workspace/executeCommand` arm or a draft
/// barrier) and return its id; a `view/resync` or `view/invoke` fence is
/// unsound because those requests run in unordered tasks.
pub fn assert_absent_before_server(
    server: &mut TestServer,
    fence: impl FnOnce(&mut TestServer) -> i64,
) -> Vec<Event> {
    // Positive terminal event, never a quiet window: every token already created
    // has its `end` on the wire. The wait is bounded only as a hang guard, and a
    // timeout names the tokens still open.
    const TERMINAL_WAIT: std::time::Duration = std::time::Duration::from_secs(15);
    let started = std::time::Instant::now();
    let deadline = started + TERMINAL_WAIT;
    loop {
        let log = events(&server.transcript);
        let tokens = created_tokens(&log);
        let open: Vec<&str> = tokens
            .iter()
            .copied()
            .filter(|token| !phases(&log, token).contains(&Phase::End))
            .collect();
        if !tokens.is_empty() && open.is_empty() {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "no terminal `end` for progress tokens {open:?} after {TERMINAL_WAIT:?} \
             (waited {} ms)\nlast sent: {:?}\nserver stderr:\n{}",
            started.elapsed().as_millis(),
            server.sent.last(),
            server.stderr_text(),
        );
        server.recv();
    }
    let settled: Vec<String> = created_tokens(&events(&server.transcript))
        .into_iter()
        .map(str::to_string)
        .collect();
    let mark = server.transcript.len();

    let fence_id = fence(server);
    let _ = server.response_with_id(fence_id);

    let after = events(&server.transcript[mark..]);
    for event in &after {
        if let Event::Progress { token, .. } = event {
            assert!(
                !settled.contains(token),
                "progress token {token:?} sent a frame after its terminal end and before the \
                 ordered-lane fence response: {event:?}"
            );
        }
    }

    let log = events(&server.transcript);
    assert_complete_record(&log);
    log
}

/// Whether rendered status text holds acquired contents rather than the
/// acquisition placeholder.
///
/// The status view renders `"Loading repository status…"` while its deferred
/// fetch runs (`src/status_view.rs`) and replaces it once acquisition installs.
/// An empty line set has rendered nothing yet, so it is not acquired either.
/// This is the pure predicate [`until_resync`] drives, kept here so it can be
/// exercised from hand-made line vectors without a server.
pub fn is_acquired_status(lines: &[Value]) -> bool {
    !lines.is_empty()
        && !lines.iter().any(|line| {
            line.as_str()
                .is_some_and(|line| line.contains("Loading repository status"))
        })
}

/// Wait for a `view/resync` response whose text lines satisfy `accept`.
///
/// `label` names the phase in hang-guard diagnostics. The wait is a positive
/// event: each iteration asks the production resync endpoint for the whole
/// rendered view and the helper returns as soon as `accept` holds over its text
/// lines, so it never waits for a quiet window. `view/resync` runs in an
/// unordered task, which is sound here because the wait needs only a positive
/// result, never a global-quiescence claim. The guard is generous and its
/// expiry names the phase waited on plus elapsed milliseconds.
pub fn until_resync(
    client: &mut ClientPump,
    label: &str,
    view_id: &str,
    accept: impl Fn(&[Value]) -> bool,
) -> Vec<Value> {
    const RESYNC_HANG_GUARD: std::time::Duration = std::time::Duration::from_secs(15);
    let started = std::time::Instant::now();
    let deadline = started + RESYNC_HANG_GUARD;
    loop {
        let id = client.send(serde_json::json!({
            "jsonrpc": "2.0",
            "id": 0,
            "method": "view/resync",
            "params": {"viewId": view_id},
        }));
        client.server.await_step = Some(format!("view/resync for {label}"));
        while !client.has_response(id) {
            assert!(
                std::time::Instant::now() < deadline,
                "no {label} resync for view {view_id} after {} ms\nlast sent: {:?}\nserver stderr:\n{}",
                started.elapsed().as_millis(),
                client.server.sent.last(),
                client.server.stderr_text(),
            );
            client.step();
        }
        let response = client.until_response(id);
        let lines = response["result"]["text"]
            .as_array()
            .unwrap_or_else(|| panic!("full {label} resync: {response}"));
        if accept(lines) {
            return lines.clone();
        }
        assert!(
            std::time::Instant::now() < deadline,
            "view {view_id} still not {label} after {} ms\nlast resync: {response}\nserver stderr:\n{}",
            started.elapsed().as_millis(),
            client.server.stderr_text(),
        );
    }
}

/// The prefix of the error message an Instant autosquash stall reports.
///
/// The producer is `src/server/view_execution.rs`: the `RebaseStopped` outcome
/// renders `Instant autosquash stopped during {phase}; marker {marker} retained:
/// {error}` as an error-level `message` effect.
pub const INSTANT_AUTOSQUASH_STOP_PREFIX: &str = "Instant autosquash stopped during";

/// The stall text carried by `frame`, if `frame` is the Instant autosquash stop.
///
/// Only a `view/effects` notification with a `message` effect at `error` level
/// whose text starts with [`INSTANT_AUTOSQUASH_STOP_PREFIX`] qualifies, so
/// adjacent feedback (a completion notice, a warning, or the same text carried
/// by another effect type) can never satisfy a wait on this event.
pub fn instant_autosquash_stop(frame: &Value) -> Option<&str> {
    if frame["method"] != "view/effects" {
        return None;
    }
    frame["params"]["effects"]
        .as_array()?
        .iter()
        .find_map(|effect| {
            (effect["type"] == "message"
                && effect["level"] == "error"
                && effect["text"]
                    .as_str()
                    .is_some_and(|text| text.starts_with(INSTANT_AUTOSQUASH_STOP_PREFIX)))
            .then(|| effect["text"].as_str())
            .flatten()
        })
}

/// The hang guard for a caller-driven positive-event wait on a raw server.
///
/// A wait returns the moment its event arrives, so this bounds only a genuine
/// stall on a loaded runner. It is named here instead of written at a call site
/// so a wait can never quietly turn into a timing assertion.
pub const FRAME_HANG_GUARD: std::time::Duration = std::time::Duration::from_secs(20);

/// A positive-event wait over a raw [`TestServer`]'s frame stream.
///
/// Frames the server already queued in [`TestServer::notifications`] are fed
/// first (a live receive alone would lose them), then live frames are received,
/// each appended to [`FrameWatch::observed`] in arrival order so the caller can
/// report readiness state when the hang guard expires. One watch covers several
/// [`FrameWatch::until`] conditions under a single hang guard.
pub struct FrameWatch<'a> {
    server: &'a mut TestServer,
    pending: std::vec::IntoIter<Value>,
    observed: Vec<Value>,
    deadline: std::time::Instant,
}

impl<'a> FrameWatch<'a> {
    /// Start a wait on `server`, taking the frames it already queued.
    pub fn new(server: &'a mut TestServer) -> Self {
        let pending = std::mem::take(&mut server.notifications).into_iter();
        Self {
            server,
            pending,
            observed: Vec::new(),
            deadline: std::time::Instant::now() + FRAME_HANG_GUARD,
        }
    }

    /// Frames observed so far, in arrival order.
    pub fn observed(&self) -> &[Value] {
        &self.observed
    }

    /// Wait for a frame `accept` selects and return it.
    ///
    /// `step` labels the awaited event in the server's own receive diagnostics.
    /// If the hang guard expires, `describe` renders the caller's readiness
    /// report over [`FrameWatch::observed`] and the server's stderr tail is
    /// appended, so a genuine stall names the state it stopped in.
    #[track_caller]
    pub fn until(
        &mut self,
        step: &str,
        accept: impl Fn(&Value) -> bool,
        describe: impl Fn(&[Value]) -> String,
    ) -> Value {
        loop {
            let frame = match self.pending.next() {
                Some(frame) => Some(frame),
                None => {
                    let remaining = self
                        .deadline
                        .saturating_duration_since(std::time::Instant::now());
                    if remaining.is_zero() {
                        None
                    } else {
                        self.server.await_step = Some(step.to_string());
                        self.server.try_recv_within(remaining)
                    }
                }
            };
            if let Some(frame) = frame {
                self.observed.push(frame.clone());
                if accept(&frame) {
                    return frame;
                }
                continue;
            }
            assert!(
                std::time::Instant::now() < self.deadline,
                "no {step} frame within {FRAME_HANG_GUARD:?}\n{}\nserver stderr:\n{}",
                describe(&self.observed),
                self.server.stderr_text(),
            );
        }
    }
}

/// A named server spawn recipe for synchronization-sensitive tests.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpawnProfile {
    /// Stable name used in failure messages and profile tests.
    pub name: &'static str,
    /// Extra server arguments.
    pub args: Vec<String>,
    /// Extra child environment entries.
    pub env: Vec<(String, String)>,
}

impl SpawnProfile {
    /// Spawn the real server with this profile's arguments and environment.
    ///
    /// [`TestServer::spawn_with_args`] still pins the watcher debounce unless
    /// the profile names it, so a profile only overrides what it means to.
    pub fn spawn(&self) -> TestServer {
        let args: Vec<&str> = self.args.iter().map(String::as_str).collect();
        let env: Vec<(&str, &str)> = self
            .env
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_str()))
            .collect();
        TestServer::spawn_with_args(&args, &env)
    }

    /// The value this profile pins `key` to, if it names it.
    pub fn env_value(&self, key: &str) -> Option<&str> {
        self.env
            .iter()
            .find_map(|(name, value)| (name == key).then_some(value.as_str()))
    }
}

/// The watcher is off for any realistic test lifetime.
///
/// This is the default every spawned server already carries; the profile names
/// it so a test states its intent instead of relying on an implicit pin.
pub fn watcher_off() -> SpawnProfile {
    SpawnProfile {
        name: "watcher off",
        args: Vec::new(),
        env: vec![(WATCH_DEBOUNCE_ENV.to_string(), "60000".to_string())],
    }
}

/// The watcher rescans immediately, for tests that exercise watcher behavior.
pub fn watcher_immediate() -> SpawnProfile {
    SpawnProfile {
        name: "watcher immediate",
        args: Vec::new(),
        env: vec![(WATCH_DEBOUNCE_ENV.to_string(), "0".to_string())],
    }
}

/// The deferred status open never completes inside the test.
///
/// The promise bounds the whole deferred fetch batch, so a value past any test
/// lifetime keeps a repository stuck in its loading state without relying on a
/// slow host: the fast path is unreachable rather than merely unlikely.
pub fn promise_never() -> SpawnProfile {
    SpawnProfile {
        name: "promise never",
        args: vec!["--open-promise-ms".to_string(), "600000".to_string()],
        env: Vec::new(),
    }
}

/// Parse the chaos seed from an environment value.
///
/// `None` when unset or unparsable, so an ordinary run never sleeps and a typo
/// cannot silently turn chaos off while the caller believes it is on.
pub fn parse_chaos_seed(value: Option<&str>) -> Option<u64> {
    value.and_then(|value| value.trim().parse().ok())
}

/// The active chaos seed, read from [`CHAOS_SEED_ENV`].
pub fn chaos_seed() -> Option<u64> {
    parse_chaos_seed(std::env::var(CHAOS_SEED_ENV).ok().as_deref())
}

/// A one-line reproduction note for a failure under a seeded chaos run.
///
/// `None` outside chaos mode, so ordinary failures stay uncluttered.
pub fn chaos_note() -> Option<String> {
    chaos_seed().map(|seed| {
        format!("chaos: {CHAOS_SEED_ENV}={seed} reproduces this ordering deterministically")
    })
}
