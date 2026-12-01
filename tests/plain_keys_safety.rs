//! Property coverage for the Plain-key safety contract.
//!
//! Randomized edit sequences (inserts, pastes, selection replacements, lone
//! deletions, undo-like re-inserts and explicit renders) run against a real
//! disposable repository. Git may change only for an armed, eligible key typed
//! with the accepted single-insert shape onto a rendered status row, and the
//! document must be the authoritative render after every step.

use fixtures::stdio;
use magit_lsp::file_uri::uri_from_path;
use magit_lsp_test_support as fixtures;
use magit_lsp_test_support::fake_editor;
use magit_lsp_test_support::fake_editor::{FakeEditor, Profile};
use serde_json::{json, Value};

fn open(repo: &fixtures::RepoFixture, keys: bool) -> (stdio::TestServer, FakeEditor, String) {
    magit_lsp_test_support::cargo_server_binary!();
    let uri = uri_from_path(&repo.path().join(".magit"))
        .expect("native path has a file URI")
        .as_str()
        .to_owned();
    let mut server = stdio::TestServer::spawn(&[]);
    let mut init = stdio::initialize_message();
    init["params"]["capabilities"] = json!({
        "window":{"showDocument":{"support":true}},
        "workspace":{"applyEdit":true,"workspaceEdit":{"documentChanges":true},"executeCommand":{"dynamicRegistration":true}},
        "textDocument":{"codeAction":{"dynamicRegistration":true},"general":{"positionEncodings":["utf-16"]}}
    });
    init["params"]["clientInfo"] = json!({"name":"Key Safety Property Client","version":"1"});
    init["params"]["initializationOptions"] = json!({
        "plain":{"keys":{"default":keys,"pair_timeout_ms":50}}
    });
    init["params"]["workspaceFolders"] = json!([{"uri":uri_from_path(repo.path()).expect("native path has a file URI").as_str(),"name":"repo"}]);
    server.send(init);
    server.response_with_id(1);
    server.send(json!({"jsonrpc":"2.0","method":"initialized","params":{}}));
    let mut editor = FakeEditor::new(Profile::Standard);
    server.send(editor.open(&uri, "old"));
    apply(&mut server, &mut editor);
    (server, editor, uri)
}

/// Read until the next applyEdit, returning the request and any messages seen first.
fn next_apply(server: &mut stdio::TestServer) -> (Value, Vec<String>) {
    let mut messages = Vec::new();
    loop {
        let message = server.recv();
        match message["method"].as_str() {
            Some("workspace/applyEdit") => return (message, messages),
            Some("window/showMessage") => messages.push(
                message["params"]["message"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            ),
            _ => {}
        }
    }
}

/// Apply one authoritative edit and send its echo, returning messages seen first.
fn apply(server: &mut stdio::TestServer, editor: &mut FakeEditor) -> Vec<String> {
    let (edit, mut messages) = next_apply(server);
    for frame in editor.dispatch(&edit) {
        server.send(frame);
    }
    messages.extend(settle(server, editor));
    messages
}

/// Process all edits preceding a reader barrier, including their repair echoes.
fn settle(server: &mut stdio::TestServer, editor: &mut FakeEditor) -> Vec<String> {
    let uri = editor.documents.keys().next().unwrap().clone();
    let mut messages = Vec::new();
    for _ in 0..8 {
        server.send(json!({"jsonrpc":"2.0","id":9001,"method":"textDocument/codeAction","params":{"textDocument":{"uri":uri},"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"context":{"diagnostics":[]}}}));
        let mut edited = false;
        loop {
            let message = server.recv();
            if message["id"] == 9001 {
                break;
            }
            match message["method"].as_str() {
                Some("workspace/applyEdit") => {
                    edited = true;
                    for frame in editor.dispatch(&message) {
                        server.send(frame);
                    }
                }
                Some("window/showMessage") => messages.push(
                    message["params"]["message"]
                        .as_str()
                        .unwrap_or_default()
                        .to_owned(),
                ),
                _ => {}
            }
        }
        if !edited {
            return messages;
        }
    }
    panic!("authoritative repairs did not converge");
}

fn line_offset(text: &str, line: u32) -> usize {
    text.split_inclusive('\n')
        .take(line as usize)
        .map(str::len)
        .sum()
}

/// Replace an arbitrary document span and send its ranged didChange.
fn replace_span(
    server: &mut stdio::TestServer,
    editor: &mut FakeEditor,
    uri: &str,
    start: (u32, u32),
    end: (u32, u32),
    text: &str,
) {
    let document = editor.documents.get_mut(uri).expect("open document");
    let from = line_offset(&document.text, start.0) + start.1 as usize;
    let to = line_offset(&document.text, end.0) + end.1 as usize;
    let mut next = document.text.clone();
    next.replace_range(from..to, text);
    document.text = next;
    document.version += 1;
    server.send(json!({
        "jsonrpc":"2.0","method":"textDocument/didChange",
        "params":{
            "textDocument":{"uri":uri,"version":document.version},
            "contentChanges":[{
                "range":{
                    "start":{"line":start.0,"character":start.1},
                    "end":{"line":end.0,"character":end.1}
                },
                "text":text
            }]
        }
    }));
}

fn line_length(editor: &FakeEditor, uri: &str, line: u32) -> u32 {
    editor
        .text(uri)
        .lines()
        .nth(line as usize)
        .expect("rendered line")
        .len() as u32
}

/// Force the session to re-render the status view and apply its repair.
fn render(server: &mut stdio::TestServer, editor: &mut FakeEditor, view_id: &str) {
    let id = fake_editor::allocate_request_id();
    server.send(json!({"jsonrpc":"2.0","id":id,"method":"view/invoke","params":{"viewId":view_id,"command":"common.refresh"}}));
    loop {
        let message = server.recv();
        if message["id"] == json!(id) && message["method"].is_null() {
            break;
        }
        if message["method"] == "workspace/applyEdit" {
            for frame in editor.dispatch(&message) {
                server.send(frame);
            }
        }
    }
    settle(server, editor);
}

/// The status view identifier offered by an always-available status action.
fn status_view_id(server: &mut stdio::TestServer, uri: &str) -> String {
    server.send(json!({"jsonrpc":"2.0","id":9100,"method":"textDocument/codeAction","params":{"textDocument":{"uri":uri},"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"context":{"diagnostics":[]}}}));
    let result = server.response_with_id(9100)["result"].clone();
    result
        .as_array()
        .unwrap()
        .iter()
        .find(|action| action["command"]["arguments"][0]["command"] == "open.commit")
        .expect("status offers the commit menu")["command"]["arguments"][0]["target"]["viewId"]
        .as_str()
        .expect("view id")
        .to_owned()
}

/// Fail unless the editor document equals the server's authoritative text.
///
/// A rangeless no-op notification must not produce a repair: it derives an
/// empty edit, so any differing client text is a divergence the server would
/// otherwise fix. This check never accepts a repair, it reports it.
fn assert_authoritative(server: &mut stdio::TestServer, editor: &mut FakeEditor, uri: &str) {
    let text = editor.text(uri).to_owned();
    let version = {
        let document = editor.documents.get_mut(uri).expect("open document");
        document.version += 1;
        document.version
    };
    server.send(json!({
        "jsonrpc":"2.0","method":"textDocument/didChange",
        "params":{
            "textDocument":{"uri":uri,"version":version},
            "contentChanges":[{"text":text}]
        }
    }));
    let id = fake_editor::allocate_request_id();
    server.send(json!({"jsonrpc":"2.0","id":id,"method":"textDocument/codeAction","params":{"textDocument":{"uri":uri},"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"context":{"diagnostics":[]}}}));
    loop {
        let message = server.recv();
        if message["id"] == json!(id) {
            return;
        }
        assert_ne!(
            message["method"], "workspace/applyEdit",
            "a no-op notification produced a repair; the document diverged from the authoritative text: {}",
            message["params"]["edit"]
        );
    }
}

/// Git state compared before and after each randomized step.
#[derive(Debug, PartialEq)]
struct GitState {
    head: String,
    tree: String,
    status: String,
    cached: String,
    unstaged: String,
    f: Option<Vec<u8>>,
    g: Option<Vec<u8>>,
}

fn git_state(repo: &fixtures::RepoFixture) -> GitState {
    GitState {
        head: repo.git(&["rev-parse", "HEAD"]),
        tree: repo.git(&["write-tree"]),
        status: repo.git(&["status", "--porcelain=v1"]),
        cached: repo.git(&["diff", "--cached", "--name-only"]),
        unstaged: repo.git(&["diff", "--name-only"]),
        f: std::fs::read(repo.path().join("f.txt")).ok(),
        g: std::fs::read(repo.path().join("g.txt")).ok(),
    }
}

/// Deterministic xorshift generator: the sequence is reproducible per seed.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const CHARS: &[char] = &['s', 'u', ';', 'x', 'n', 'p'];

/// A rendered line that names a candidate status target.
fn target_line(editor: &FakeEditor, uri: &str, rng: &mut Rng) -> (u32, bool) {
    let text = editor.text(uri);
    let lines: Vec<&str> = text.lines().collect();
    let targets: Vec<u32> = lines
        .iter()
        .enumerate()
        .filter(|(_, line)| line.contains("f.txt") || line.contains("g.txt") || line.contains("@@"))
        .map(|(index, _)| index as u32)
        .collect();
    if !targets.is_empty() && rng.below(10) < 8 {
        (targets[rng.below(targets.len())], true)
    } else {
        let line = rng.below(lines.len().max(1)) as u32;
        let ok = lines.get(line as usize).is_some_and(|row| {
            row.contains("f.txt") || row.contains("g.txt") || row.contains("@@")
        });
        (line, ok)
    }
}

/// One randomized step's expected Git permission.
struct Step {
    candidate: bool,
}

fn run_property(seed: u64, keys: bool) {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n"), ("g.txt", "one\n")])
        .modify("f.txt", "two\n")
        .modify("g.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, keys);
    let view_id = status_view_id(&mut server, &uri);
    let mut rng = Rng::new(seed);
    let mut history = vec![editor.text(&uri).to_owned()];

    for _step in 0..5 {
        let before = git_state(&repo);
        let kind = rng.below(100);
        let step = if kind < 35 {
            // A single-character insert: the only shape that may become a key.
            let (line, target) = target_line(&editor, &uri, &mut rng);
            let character = CHARS[rng.below(CHARS.len())];
            replace_span(
                &mut server,
                &mut editor,
                &uri,
                (line, 0),
                (line, 0),
                &character.to_string(),
            );
            apply(&mut server, &mut editor);
            Step {
                candidate: target && keys && matches!(character, 's' | 'u'),
            }
        } else if kind < 50 {
            // A paste or many-character input is never a key.
            let (line, _) = target_line(&editor, &uri, &mut rng);
            let length = 2 + rng.below(4);
            let paste: String = (0..length).map(|_| CHARS[rng.below(CHARS.len())]).collect();
            replace_span(&mut server, &mut editor, &uri, (line, 0), (line, 0), &paste);
            apply(&mut server, &mut editor);
            Step { candidate: false }
        } else if kind < 65 {
            // A selection replacement is a deletion then a one-character insert.
            let (start, _) = target_line(&editor, &uri, &mut rng);
            let (end, _) = target_line(&editor, &uri, &mut rng);
            let (start, end) = (start.min(end), start.max(end));
            let end_column = line_length(&editor, &uri, end);
            replace_span(
                &mut server,
                &mut editor,
                &uri,
                (start, 0),
                (end, end_column),
                "",
            );
            let character = CHARS[rng.below(CHARS.len())];
            replace_span(
                &mut server,
                &mut editor,
                &uri,
                (start, 0),
                (start, 0),
                &character.to_string(),
            );
            apply(&mut server, &mut editor);
            Step { candidate: false }
        } else if kind < 78 {
            // A lone deletion waits for its pair; a render then restores it.
            let (line, _) = target_line(&editor, &uri, &mut rng);
            let end_column = line_length(&editor, &uri, line);
            replace_span(
                &mut server,
                &mut editor,
                &uri,
                (line, 0),
                (line, end_column),
                "",
            );
            render(&mut server, &mut editor, &view_id);
            Step { candidate: false }
        } else if kind < 90 && history.len() > 1 {
            // An undo-like re-insert of an older render is stale, not key input.
            // Never pick the current text: a no-op produces no repair to await.
            let current = editor.text(&uri).to_owned();
            let stale = history[..history.len() - 1]
                .iter()
                .rev()
                .find(|text| **text != current)
                .cloned();
            if let Some(stale) = stale {
                let document = editor.documents.get_mut(&uri).expect("open document");
                document.text = stale.clone();
                document.version += 1;
                server.send(json!({
                    "jsonrpc":"2.0","method":"textDocument/didChange",
                    "params":{
                        "textDocument":{"uri":uri,"version":document.version},
                        "contentChanges":[{"text":stale}]
                    }
                }));
                apply(&mut server, &mut editor);
            } else {
                render(&mut server, &mut editor, &view_id);
            }
            Step { candidate: false }
        } else {
            // An explicit render is not an edit.
            render(&mut server, &mut editor, &view_id);
            Step { candidate: false }
        };

        let after = git_state(&repo);
        if !step.candidate {
            assert_eq!(
                after, before,
                "seed {seed} kind {kind}: a non-candidate edit changed Git"
            );
        }
        if after != before {
            assert_eq!(after.head, before.head, "a Plain key never commits");
            assert_eq!(
                after.f, before.f,
                "a Plain key never edits the worktree file f.txt"
            );
            assert_eq!(
                after.g, before.g,
                "a Plain key never edits the worktree file g.txt"
            );
            assert_ne!(
                after.tree, before.tree,
                "a changed Git state must change the index tree"
            );
            for name in after
                .cached
                .lines()
                .chain(after.unstaged.lines())
                .filter(|name| !name.is_empty())
            {
                assert!(
                    matches!(name, "f.txt" | "g.txt"),
                    "a Plain key touched an unexpected path: {name}"
                );
            }
        }
        assert_authoritative(&mut server, &mut editor, &uri);
        history.push(editor.text(&uri).to_owned());
    }
}

#[test]
fn random_plain_edits_change_git_only_for_armed_eligible_keys() {
    for seed in 0..6 {
        run_property(seed, seed % 2 == 0);
    }
}
