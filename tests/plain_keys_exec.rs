#[cfg(unix)]
use fixtures::fake_git;
use fixtures::stdio;
use magit_lsp_test_support as fixtures;
use magit_lsp_test_support::fake_editor;

use fake_editor::{FakeEditor, Profile};
use magit_lsp::file_uri::uri_from_path;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

fn open(
    repo: &fixtures::RepoFixture,
    client_name: &str,
    keys: bool,
) -> (stdio::TestServer, FakeEditor, String) {
    open_with_env(repo, client_name, keys, &[])
}

fn open_with_env(
    repo: &fixtures::RepoFixture,
    client_name: &str,
    keys: bool,
    env: &[(String, String)],
) -> (stdio::TestServer, FakeEditor, String) {
    open_config(
        repo,
        client_name,
        json!({"plain":{"keys":{"default":keys}}}),
        env,
    )
}

/// Open a Plain session with explicit initialization options (for example a
/// non-default profile) and child environment.
fn open_config(
    repo: &fixtures::RepoFixture,
    client_name: &str,
    initialization_options: Value,
    env: &[(String, String)],
) -> (stdio::TestServer, FakeEditor, String) {
    magit_lsp_test_support::cargo_server_binary!();
    let uri = uri_from_path(&repo.path().join(".magit"))
        .expect("native path has a file URI")
        .as_str()
        .to_owned();
    let env: Vec<_> = env
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let mut server = stdio::TestServer::spawn(&env);
    let mut init = stdio::initialize_message();
    init["params"]["capabilities"] = json!({
        "window":{"showDocument":{"support":true}},
        "workspace":{"applyEdit":true,"workspaceEdit":{"documentChanges":true},"executeCommand":{"dynamicRegistration":true}},
        "textDocument":{"codeAction":{"dynamicRegistration":true},"general":{"positionEncodings":["utf-16"]}}
    });
    init["params"]["clientInfo"] = json!({"name":client_name,"version":"1"});
    init["params"]["initializationOptions"] = initialization_options;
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

/// Replace one exact byte range and send the ranged didChange for it.
fn replace(
    server: &mut stdio::TestServer,
    editor: &mut FakeEditor,
    uri: &str,
    line: u32,
    character: u32,
    length: usize,
    text: &str,
) -> Value {
    let document = editor.documents.get_mut(uri).expect("open document");
    let start = line_offset(&document.text, line) + character as usize;
    let end = start + length;
    let mut next = document.text.clone();
    next.replace_range(start..end, text);
    document.text = next;
    document.version += 1;
    let message = json!({
        "jsonrpc":"2.0","method":"textDocument/didChange",
        "params":{
            "textDocument":{"uri":uri,"version":document.version},
            "contentChanges":[{
                "range":{
                    "start":{"line":line,"character":character},
                    "end":{"line":line,"character":character + length as u32}
                },
                "text":text
            }]
        }
    });
    server.send(message.clone());
    message
}

/// Replace an arbitrary document span and send its ranged didChange.
fn replace_span(
    server: &mut stdio::TestServer,
    editor: &mut FakeEditor,
    uri: &str,
    start: (u32, u32),
    end: (u32, u32),
    text: &str,
) -> Value {
    let document = editor.documents.get_mut(uri).expect("open document");
    let from = line_offset(&document.text, start.0) + start.1 as usize;
    let to = line_offset(&document.text, end.0) + end.1 as usize;
    let mut next = document.text.clone();
    next.replace_range(from..to, text);
    document.text = next;
    document.version += 1;
    let message = json!({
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
    });
    server.send(message.clone());
    message
}

/// Read the semantic token type rendered at one document position.
fn token_type_at(
    server: &mut stdio::TestServer,
    editor: &mut FakeEditor,
    uri: &str,
    line: u32,
    character: u32,
    id: i64,
) -> String {
    server.send(json!({"jsonrpc":"2.0","id":id,"method":"textDocument/semanticTokens/full","params":{"textDocument":{"uri":uri}}}));
    let result = loop {
        let message = server.recv();
        if message["id"] == json!(id) {
            break message["result"].clone();
        }
        if message["method"] == "workspace/applyEdit" {
            for frame in editor.dispatch(&message) {
                server.send(frame);
            }
        }
    };
    let data: Vec<u64> = result["data"]
        .as_array()
        .expect("semantic token data")
        .iter()
        .map(|value| value.as_u64().expect("semantic token number"))
        .collect();
    let legend = magit_lsp::semantic_tokens::legend();
    let (mut current_line, mut current_start) = (0u64, 0u64);
    for token in data.chunks(5) {
        current_line += token[0];
        current_start = if token[0] == 0 {
            current_start + token[1]
        } else {
            token[1]
        };
        if current_line == u64::from(line) && current_start == u64::from(character) {
            return legend.token_types[token[3] as usize].as_str().to_owned();
        }
    }
    panic!("no semantic token at {line}:{character}: {data:?}");
}

/// Replace the whole document with a rangeless change.
fn replace_all(
    server: &mut stdio::TestServer,
    editor: &mut FakeEditor,
    uri: &str,
    text: &str,
) -> Value {
    let document = editor.documents.get_mut(uri).expect("open document");
    document.text = text.to_owned();
    document.version += 1;
    let message = json!({
        "jsonrpc":"2.0","method":"textDocument/didChange",
        "params":{
            "textDocument":{"uri":uri,"version":document.version},
            "contentChanges":[{"text":text}]
        }
    });
    server.send(message.clone());
    message
}

fn line_of(editor: &FakeEditor, uri: &str, needle: &str) -> u32 {
    editor
        .text(uri)
        .lines()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("missing line containing {needle}")) as u32
}

/// The first line at or after `from` that contains `needle`.
fn line_from(editor: &FakeEditor, uri: &str, from: u32, needle: &str) -> u32 {
    editor
        .text(uri)
        .lines()
        .enumerate()
        .skip(from as usize)
        .find(|(_, line)| line.contains(needle))
        .map(|(index, _)| index)
        .unwrap_or_else(|| panic!("missing {needle} after line {from}")) as u32
}

/// The nearest line at or above `from` that contains `needle`.
fn line_upto(editor: &FakeEditor, uri: &str, from: u32, needle: &str) -> u32 {
    editor
        .text(uri)
        .lines()
        .enumerate()
        .take(from as usize + 1)
        .filter(|(_, line)| line.contains(needle))
        .last()
        .map(|(index, _)| index)
        .unwrap_or_else(|| panic!("missing {needle} at or above line {from}")) as u32
}

fn actions(server: &mut stdio::TestServer, uri: &str, id: i64) -> Vec<Value> {
    server.send(json!({"jsonrpc":"2.0","id":id,"method":"textDocument/codeAction","params":{"textDocument":{"uri":uri},"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"context":{"diagnostics":[]}}}));
    server.response_with_id(id)["result"]
        .as_array()
        .unwrap()
        .clone()
}

fn plain_args(actions: &[Value], command: &str) -> Value {
    actions
        .iter()
        .find(|action| action["command"]["arguments"][0]["command"] == command)
        .unwrap_or_else(|| panic!("missing Plain action {command}"))["command"]["arguments"][0]
        .clone()
}

/// Pump one frame: answer server requests and let the editor apply their edits.
fn pump(server: &mut stdio::TestServer, editor: &mut FakeEditor, seen: &mut Vec<Value>) -> Value {
    let message = server.recv();
    seen.push(message.clone());
    if message["method"].is_string() && !message["id"].is_null() {
        for frame in editor.dispatch(&message) {
            server.send(frame);
        }
    }
    message
}

/// Execute one Plain action, pumping frames until its own reply.
fn execute_action(
    server: &mut stdio::TestServer,
    editor: &mut FakeEditor,
    seen: &mut Vec<Value>,
    args: Value,
    id: i64,
) -> Value {
    server.send(json!({"jsonrpc":"2.0","id":id,"method":"workspace/executeCommand","params":{"command":"magit.command","arguments":[args]}}));
    loop {
        let message = pump(server, editor, seen);
        if message["id"] == json!(id) && message["method"].is_null() {
            return message;
        }
    }
}

/// Query the actions offered for one line, pumping until the reply.
fn offered_actions(
    server: &mut stdio::TestServer,
    editor: &mut FakeEditor,
    seen: &mut Vec<Value>,
    uri: &str,
    line: u32,
    id: i64,
) -> Vec<Value> {
    server.send(json!({"jsonrpc":"2.0","id":id,"method":"textDocument/codeAction","params":{"textDocument":{"uri":uri},"range":{"start":{"line":line,"character":0},"end":{"line":line,"character":0}},"context":{"diagnostics":[]}}}));
    loop {
        let message = pump(server, editor, seen);
        if message["id"] == json!(id) && message["method"].is_null() {
            return message["result"].as_array().unwrap().clone();
        }
    }
}

/// Drain frames until a reader barrier answers, recording any extra edits.
///
/// Extra edits are answered without their echoes so the server stays live while
/// the assertion sees every push the key task made.
fn drain_until(server: &mut stdio::TestServer, uri: &str, id: i64, frames: &mut Vec<Value>) {
    server.send(json!({"jsonrpc":"2.0","id":id,"method":"textDocument/codeAction","params":{"textDocument":{"uri":uri},"range":{"start":{"line":0,"character":0},"end":{"line":0,"character":0}},"context":{"diagnostics":[]}}}));
    loop {
        let message = server.recv();
        if message["id"] == json!(id) {
            return;
        }
        if message["method"] == "workspace/applyEdit" {
            frames.push(message.clone());
            server.send(json!({"jsonrpc":"2.0","id":message["id"],"result":{"applied":false}}));
        } else {
            frames.push(message);
        }
    }
}

/// Poll for the Plain action `command` offered on `needle`'s row.
#[cfg(unix)]
fn wait_for_action(
    server: &mut stdio::TestServer,
    editor: &mut FakeEditor,
    seen: &mut Vec<Value>,
    uri: &str,
    needle: &str,
    command: &str,
    mut id: i64,
) -> (Value, i64) {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        assert!(
            Instant::now() < deadline,
            "action {command} was not offered for {needle}"
        );
        if editor.text(uri).contains(needle) {
            let line = line_of(editor, uri, needle);
            let offered = offered_actions(server, editor, seen, uri, line, id);
            id += 1;
            if let Some(found) = offered
                .iter()
                .find(|action| action["command"]["arguments"][0]["command"] == command)
            {
                return (found["command"]["arguments"][0].clone(), id);
            }
        } else {
            pump(server, editor, seen);
        }
    }
}

#[cfg(unix)]
#[test]
fn gated_plain_key_keeps_reader_live_and_drops_busy_input() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n"), ("g.txt", "one\n")])
        .modify("f.txt", "two\n")
        .modify("g.txt", "two\n")
        .build();
    let gate = fake_git::GatedGit::arm("add");
    let (mut server, mut editor, uri) =
        open_with_env(&repo, "Key Exec Client", true, &gate.child_env());
    let line = line_of(&editor, &uri, "f.txt");
    replace(&mut server, &mut editor, &uri, line, 0, 0, "s");
    gate.wait_entered();
    let other = line_of(&editor, &uri, "g.txt");
    replace(&mut server, &mut editor, &uri, other, 0, 0, "s");
    server.recv_timeout = Duration::from_secs(3);
    let reader = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // An unknown request still requires the transport reader to dispatch it.
        server.send(json!({"jsonrpc":"2.0","id":8000,"method":"test/reader","params":{}}));
        loop {
            let message = pump(&mut server, &mut editor, &mut Vec::new());
            if message["id"] == 8000 {
                break message;
            }
        }
    }));
    assert!(
        reader.is_ok(),
        "reader must answer while Plain Git is gated"
    );
    assert!(!gate.is_released());
    gate.release();
    server.recv_timeout = Duration::from_secs(10);
    apply(&mut server, &mut editor);
    assert_eq!(
        fixtures::git(repo.path(), &["diff", "--cached", "--name-only"]),
        "f.txt\n",
        "busy input must not stage g.txt later"
    );
    let other = line_of(&editor, &uri, "g.txt");
    replace(&mut server, &mut editor, &uri, other, 0, 0, "s");
    apply(&mut server, &mut editor);
    assert_eq!(
        fixtures::git(repo.path(), &["diff", "--cached", "--name-only"]),
        "f.txt\ng.txt\n",
        "completion must allow a fresh key"
    );
}

#[cfg(unix)]
#[test]
fn plain_key_waits_for_an_earlier_same_repository_mutation() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n"), ("g.txt", "one\n")])
        .modify("f.txt", "two\n")
        .modify("g.txt", "two\n")
        .build();
    let gate = fake_git::GatedGit::arm("add");
    let (mut server, mut editor, uri) =
        open_with_env(&repo, "Key Exec Client", true, &gate.child_env());
    let offered = actions(&mut server, &uri, 8100);
    let args = plain_args(&offered, "open.commit");
    server.send(json!({"jsonrpc":"2.0","id":8101,"method":"view/invoke","params":{"viewId":args["target"]["viewId"],"command":"status.stage-all"}}));
    gate.wait_entered();
    let line = line_of(&editor, &uri, "g.txt");
    replace(&mut server, &mut editor, &uri, line, 0, 0, "s");
    server.send(json!({"jsonrpc":"2.0","id":8102,"method":"test/reader","params":{}}));
    let mut seen = Vec::new();
    loop {
        let message = pump(&mut server, &mut editor, &mut seen);
        assert_ne!(message["id"], 8101, "earlier mutation must still be held");
        if message["id"] == 8102 {
            break;
        }
    }
    assert_eq!(
        repo.git(&["diff", "--cached", "--name-only"]),
        "",
        "later key must not overtake the held mutation"
    );
    gate.release();
    while !seen.iter().any(|m| m["id"] == 8101)
        || !seen.iter().any(|m| {
            m["method"] == "window/showMessage"
                && m["params"]["message"] == "changed since displayed; refreshed"
        })
    {
        pump(&mut server, &mut editor, &mut seen);
    }
    settle(&mut server, &mut editor);
    assert_eq!(
        repo.git(&["diff", "--cached", "--name-only"]),
        "f.txt\ng.txt\n"
    );
    assert!(
        !server
            .stderr_text()
            .contains("args=[\"add\", \"--\", \"g.txt\"]"),
        "stale queued key must be refused at admission, not replayed"
    );
    let line = line_of(&editor, &uri, "g.txt");
    replace(&mut server, &mut editor, &uri, line, 0, 0, "u");
    apply(&mut server, &mut editor);
    assert_eq!(
        repo.git(&["diff", "--cached", "--name-only"]),
        "f.txt\n",
        "fresh key works after stale admission repair"
    );
}

#[test]
fn plain_key_git_error_repairs_and_allows_retry() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n")])
        .modify("f.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Exec Client", true);
    let before = editor.text(&uri).to_owned();
    let index = std::fs::read(repo.path().join(".git/index")).unwrap();
    std::fs::write(repo.path().join(".git/index.lock"), "").unwrap();
    let line = line_of(&editor, &uri, "f.txt");
    replace(&mut server, &mut editor, &uri, line, 0, 0, "s");
    let messages = apply(&mut server, &mut editor);
    assert!(
        messages.iter().any(|m| m.contains("Another Git process")),
        "readable Git failure: {messages:?}"
    );
    assert_eq!(
        std::fs::read(repo.path().join(".git/index")).unwrap(),
        index
    );
    assert_eq!(
        std::fs::read_to_string(repo.path().join("f.txt")).unwrap(),
        "two\n"
    );
    assert_eq!(editor.text(&uri), before, "failure repairs typed input");
    std::fs::remove_file(repo.path().join(".git/index.lock")).unwrap();
    replace(&mut server, &mut editor, &uri, line, 0, 0, "s");
    apply(&mut server, &mut editor);
    assert_eq!(
        repo.git(&["diff", "--cached", "--name-only"]),
        "f.txt\n",
        "Git failure must clear busy state"
    );
}

#[test]
fn refusing_a_plain_key_repair_does_not_leave_the_document_busy() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n")])
        .modify("f.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Exec Client", true);
    let before = editor.text(&uri).to_owned();
    let offered = actions(&mut server, &uri, 8300);
    let args = plain_args(&offered, "open.commit");
    let line = line_of(&editor, &uri, "f.txt");
    replace(&mut server, &mut editor, &uri, line, 0, 0, "R");
    let (repair, messages) = next_apply(&mut server);
    assert!(messages.iter().any(|m| m.contains("planned")));
    // A subsequent repository turn proves the Plain worker has completed,
    // while the editor still has not answered its repair.
    server.send(json!({"jsonrpc":"2.0","id":8301,"method":"view/key","params":{"viewId":args["target"]["viewId"],"version":args["viewGeneration"],"key":"F12","editorMode":"normal","cursor":{"line":line,"column":0}}}));
    let barrier = server.response_with_id(8301);
    assert!(barrier["error"].is_null(), "{barrier}");
    server.send(json!({"jsonrpc":"2.0","id":repair["id"],"result":{"applied":false}}));
    // A later client edit is not the repair's exact version/hash echo.
    editor.documents.get_mut(&uri).unwrap().version += 1;
    replace_all(&mut server, &mut editor, &uri, &before);
    settle(&mut server, &mut editor);
    replace(&mut server, &mut editor, &uri, line, 0, 0, "s");
    apply(&mut server, &mut editor);
    assert_eq!(
        repo.git(&["diff", "--cached", "--name-only"]),
        "f.txt\n",
        "refused repair must release the idle Executing classifier"
    );
}

#[cfg(unix)]
#[test]
fn closing_and_reopening_during_plain_key_does_not_repair_the_new_incarnation() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n"), ("g.txt", "one\n")])
        .modify("f.txt", "two\n")
        .modify("g.txt", "two\n")
        .build();
    let gate = fake_git::GatedGit::arm("add");
    let (mut server, mut editor, uri) =
        open_with_env(&repo, "Key Exec Client", true, &gate.child_env());
    let line = line_of(&editor, &uri, "f.txt");
    replace(&mut server, &mut editor, &uri, line, 0, 0, "s");
    gate.wait_entered();
    // Leave a busy-input repair unanswered until after the URI is reopened.
    let other = line_of(&editor, &uri, "g.txt");
    replace(&mut server, &mut editor, &uri, other, 0, 0, "s");
    let (old_repair, _) = next_apply(&mut server);
    server.send(editor.close(&uri));
    server.send(editor.open(&uri, "replacement incarnation"));
    server.send(json!({"jsonrpc":"2.0","id":8200,"method":"test/reader","params":{}}));
    server.recv_timeout = Duration::from_secs(3);
    let barrier = server.response_with_id(8200);
    assert!(
        barrier["error"].is_object(),
        "close/reopen must reach the reader while Git is held"
    );
    assert_eq!(editor.text(&uri), "replacement incarnation");
    assert!(!gate.is_released());
    gate.release();
    server.recv_timeout = Duration::from_secs(10);
    let (initial, _) = next_apply(&mut server);
    assert_eq!(
        initial["params"]["edit"]["documentChanges"][0]["textDocument"]["version"], 1,
        "only the new incarnation's initial version may be repaired"
    );
    // Answer the old request only once the replacement controller has its
    // own edit in flight; the old callback must not reset that controller.
    server.send(json!({"jsonrpc":"2.0","id":old_repair["id"],"result":{"applied":false}}));
    for frame in editor.dispatch(&initial) {
        server.send(frame);
    }
    settle(&mut server, &mut editor);
    assert_eq!(
        repo.git(&["diff", "--cached", "--name-only"]),
        "f.txt\n",
        "busy key never survived close"
    );
    assert!(editor.text(&uri).contains("Staged changes (1)"));
    let other = line_of(&editor, &uri, "g.txt");
    replace(&mut server, &mut editor, &uri, other, 0, 0, "s");
    apply(&mut server, &mut editor);
    assert_eq!(
        repo.git(&["diff", "--cached", "--name-only"]),
        "f.txt\ng.txt\n",
        "new incarnation remains usable after old completion and reply"
    );
}

#[test]
fn eligible_key_stages_exactly_and_repairs_authoritative_text() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n")])
        .modify("f.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Exec Client", true);
    let line = line_of(&editor, &uri, "f.txt");
    // A single-character replacement over the row's leading space is still key input.
    replace(&mut server, &mut editor, &uri, line, 0, 1, "s");
    apply(&mut server, &mut editor);
    assert_eq!(
        fixtures::git(repo.path(), &["diff", "--cached", "--name-only"]),
        "f.txt\n",
        "the key staged exactly the edited file: {}",
        server.stderr_text()
    );
    assert_eq!(
        fixtures::git(repo.path(), &["diff", "--name-only"]),
        "",
        "the worktree is clean after staging"
    );
    assert!(
        !editor.text(&uri).starts_with('s'),
        "the typed key was removed by the authoritative repair"
    );
    assert!(
        editor.text(&uri).contains("Staged changes"),
        "the repair shows the refreshed status view"
    );
    let text = editor.text(&uri);
    let mut lines = text.lines();
    let hint = lines.next().expect("status view has a hint line");
    assert!(
        hint.contains("?") && hint.contains("ctrl+t"),
        "the repair keeps the key-hint line first: {hint}"
    );
    let head = lines.next().expect("status view has a Head line");
    assert!(
        head.starts_with("Head: ") && head.contains(" main "),
        "the repair shows the refreshed enriched Head line: {head}"
    );
    assert_eq!(&text[hint.len() + 1 + head.len() + 1..], "\nStaged changes (1)\n  M f.txt\n    @@ -1,1 +1,1 @@\n    -one\n    +two\n\nUnstaged changes (0)\n\nUntracked files (0)\n\nStashes (0)\n\nUnpushed (no upstream)\n\nRecent commits (1)\n  41c0d0d init\nKeys: on (default)");
    let repaired_version = editor.documents[&uri].version;
    settle(&mut server, &mut editor);
    assert_eq!(
        editor.documents[&uri].version, repaired_version,
        "repair echo never triggers another edit"
    );
    assert_eq!(
        fixtures::git(repo.path(), &["diff", "--cached", "--name-only"]),
        "f.txt\n",
        "repair echo never repeats staging"
    );
}

/// A typed key that enters another view keeps its transition navigation through
/// the repair that follows the key task: the reader sees one applyEdit, then one
/// showDocument after that edit's applied response.
#[test]
fn typed_key_view_transition_navigates_after_its_apply_edit_response() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n")])
        .commit("tip", [("f.txt", "two\n")])
        .modify("f.txt", "three\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Exec Client", true);
    let line = line_of(&editor, &uri, "f.txt");
    replace(&mut server, &mut editor, &uri, line, 0, 0, "c");
    apply(&mut server, &mut editor);
    // The first key opens the commit menu; the second selects Fixup and enters
    // the log selection view, whose render carries the transition intent.
    let line = line_of(&editor, &uri, "Fixup");
    replace(&mut server, &mut editor, &uri, line, 0, 0, "f");
    let (edit, _) = next_apply(&mut server);

    let mut frames = Vec::new();
    drain_until(&mut server, &uri, 8450, &mut frames);
    assert!(
        !frames.iter().any(|m| m["method"] == "workspace/applyEdit"),
        "the post-key repair must not push before the transition's response: {frames:#?}"
    );

    server.send(json!({"jsonrpc":"2.0","id":edit["id"],"result":{"applied":true}}));
    for id in 8451..8456 {
        drain_until(&mut server, &uri, id, &mut frames);
    }
    let navigation: Vec<_> = frames
        .iter()
        .filter(|m| m["method"] == "window/showDocument")
        .collect();
    assert_eq!(
        navigation.len(),
        1,
        "exactly one transition navigation: {frames:#?}"
    );
    assert_eq!(
        navigation[0]["params"],
        json!({"uri":uri,"external":false,"takeFocus":true,
               "selection":{"start":{"line":0,"character":0},"end":{"line":2,"character":0}}}),
        "navigation must span the heading through the new view's cursor"
    );
    assert!(
        !frames.iter().any(|m| m["method"] == "workspace/applyEdit"),
        "the accepted push must not be re-pushed by the repair: {frames:#?}"
    );
}

/// An applied response that beats the edit echo must not make the repair push
/// the stale client snapshot a second time.
#[test]
fn applied_response_before_echo_does_not_repush_the_key_render() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n")])
        .modify("f.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Exec Client", true);
    let line = line_of(&editor, &uri, "f.txt");
    replace(&mut server, &mut editor, &uri, line, 0, 1, "s");
    let (edit, _) = next_apply(&mut server);
    let frames = editor.dispatch(&edit);
    let response = frames
        .iter()
        .find(|frame| frame.get("result").is_some())
        .expect("the applyEdit response")
        .clone();
    let echo = frames
        .iter()
        .find(|frame| frame["method"] == "textDocument/didChange")
        .expect("the applyEdit echo")
        .clone();

    server.send(response);
    let mut seen = Vec::new();
    drain_until(&mut server, &uri, 8460, &mut seen);
    assert!(
        !seen.iter().any(|m| m["method"] == "workspace/applyEdit"),
        "an applied response without an echo must not re-push: {seen:#?}"
    );
    server.send(echo);
    drain_until(&mut server, &uri, 8461, &mut seen);
    assert!(
        !seen.iter().any(|m| m["method"] == "workspace/applyEdit"),
        "the late echo must not trigger a second repair push: {seen:#?}"
    );
    assert_eq!(
        fixtures::git(repo.path(), &["diff", "--cached", "--name-only"]),
        "f.txt\n",
        "the key staged exactly once"
    );
}

/// Toggling keys on through the offered action must arm the very next typed key.
///
/// This mirrors the real Plain client flow: a code-action toggle applies a new
/// header, then debounces its echo together with `s` on a file row.
#[test]
fn plain_key_toggle_then_typed_stage_stages_exactly_that_file() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n"), ("g.txt", "one\n")])
        .modify("f.txt", "two\n")
        .modify("g.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Exec Client", false);
    assert!(editor.text(&uri).contains("Keys: off"));
    let line = line_of(&editor, &uri, "g.txt");
    replace(&mut server, &mut editor, &uri, line, 0, 0, "s");
    apply(&mut server, &mut editor);
    assert_eq!(
        fixtures::git(repo.path(), &["diff", "--cached", "--name-only"]),
        "",
        "keys off never stages"
    );
    let offered = actions(&mut server, &uri, 8300);
    let args = plain_args(&offered, "plain.keys.toggle");
    server.send(json!({"jsonrpc":"2.0","id":8301,"method":"workspace/executeCommand","params":{"command":"magit.command","arguments":[args]}}));
    let (edit, _) = next_apply(&mut server);
    let mut echo = None;
    for frame in editor.dispatch(&edit) {
        if frame["method"] == "textDocument/didChange" {
            echo = Some(frame);
        } else {
            server.send(frame);
        }
    }
    server.response_with_id(8301);
    assert!(
        editor.text(&uri).contains("Keys: on"),
        "the toggle edit reached the client"
    );
    let line = line_of(&editor, &uri, "g.txt");
    let document = editor.documents.get_mut(&uri).unwrap();
    let offset = line_offset(&document.text, line);
    document.text.insert(offset, 's');
    document.version += 1;
    let mut echo = echo.expect("toggle echo");
    let edits = edit["params"]["edit"]["documentChanges"][0]["edits"]
        .as_array()
        .unwrap();
    assert_eq!(
        edits.len(),
        1,
        "one toggle edit produces one incremental echo"
    );
    echo["params"]["contentChanges"] = json!([{
        "range":edits[0]["range"], "text":edits[0]["newText"]
    }]);
    echo["params"]["textDocument"]["version"] = json!(document.version);
    echo["params"]["contentChanges"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "range":{"start":{"line":line,"character":0},"end":{"line":line,"character":0}},
            "text":"s"
        }));
    server.send(echo);
    apply(&mut server, &mut editor);
    assert_eq!(
        fixtures::git(repo.path(), &["diff", "--cached", "--name-only"]),
        "g.txt\n",
        "the first typed key after the toggle stages exactly g.txt: {}",
        server.stderr_text()
    );
    assert_eq!(
        fixtures::git(repo.path(), &["diff", "--name-only"]),
        "f.txt\n",
        "only g.txt left the unstaged set"
    );
}

#[test]
fn destructive_paste_planned_and_off_keys_never_mutate() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n")])
        .modify("f.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Exec Client", true);
    let line = line_of(&editor, &uri, "f.txt");
    let before = fixtures::git(repo.path(), &["status", "--porcelain"]);
    let authoritative = editor.text(&uri).to_owned();
    let head = fixtures::git(repo.path(), &["rev-parse", "HEAD"]);
    let messages = {
        replace(&mut server, &mut editor, &uri, line, 0, 0, "x");
        apply(&mut server, &mut editor)
    };
    assert!(
        messages
            .iter()
            .any(|message| message.contains("destructive")),
        "the destructive key points to the code action: {messages:?}"
    );
    assert_eq!(
        fixtures::git(repo.path(), &["status", "--porcelain"]),
        before
    );
    assert_eq!(editor.text(&uri), authoritative);
    replace(&mut server, &mut editor, &uri, line, 0, 0, "ss");
    apply(&mut server, &mut editor);
    assert_eq!(
        fixtures::git(repo.path(), &["status", "--porcelain"]),
        before
    );
    assert_eq!(editor.text(&uri), authoritative);
    // The unchanged space shared by the whole document must not shrink this
    // two-character replacement to the stage key.
    replace(&mut server, &mut editor, &uri, line, 0, 1, "s ");
    apply(&mut server, &mut editor);
    assert_eq!(
        fixtures::git(repo.path(), &["rev-parse", "HEAD"]),
        head,
        "overlapping paste never commits"
    );
    assert_eq!(
        fixtures::git(repo.path(), &["diff", "--cached", "--name-only"]),
        "",
        "overlapping paste never touches the index"
    );
    assert_eq!(
        fixtures::git(repo.path(), &["status", "--porcelain"]),
        before,
        "overlapping paste leaves index and worktree unchanged"
    );
    assert_eq!(
        editor.text(&uri),
        authoritative,
        "overlapping paste is repaired to the authoritative text"
    );
    replace(&mut server, &mut editor, &uri, line, 0, 0, "R");
    let messages = apply(&mut server, &mut editor);
    assert!(
        messages.iter().any(|message| message.contains("planned")),
        "planned key refused: {messages:?}"
    );
    assert_eq!(
        fixtures::git(repo.path(), &["status", "--porcelain"]),
        before
    );
    assert_eq!(editor.text(&uri), authoritative);
    assert!(
        !editor.text(&uri).starts_with('x'),
        "destructive edit repaired"
    );
    assert!(!editor.text(&uri).starts_with("ss"), "paste repaired");

    let (off_repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n")])
        .modify("f.txt", "two\n")
        .build();
    let (mut off_server, mut off_editor, off_uri) = open(&off_repo, "Keys Off Client", false);
    let off_line = line_of(&off_editor, &off_uri, "f.txt");
    let off_text = off_editor.text(&off_uri).to_owned();
    replace(
        &mut off_server,
        &mut off_editor,
        &off_uri,
        off_line,
        0,
        0,
        "s",
    );
    apply(&mut off_server, &mut off_editor);
    assert_eq!(off_editor.text(&off_uri), off_text);
    assert_eq!(
        fixtures::git(off_repo.path(), &["diff", "--cached", "--name-only"]),
        "",
        "keys off never stages"
    );
}

#[test]
fn plain_stale_key_edit_reports_and_changes_nothing() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n")])
        .modify("f.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Exec Client", true);
    let stale_text = editor.text(&uri).to_owned();
    let stale_line = line_of(&editor, &uri, "f.txt");
    let written = actions(&mut server, &uri, 10);
    let open_commit = plain_args(&written, "open.commit");
    server.send(json!({"jsonrpc":"2.0","id":11,"method":"workspace/executeCommand","params":{"command":"magit.command","arguments":[open_commit]}}));
    let mut menu_text = None;
    loop {
        let message = server.recv();
        if message["method"] == "workspace/applyEdit" {
            for frame in editor.dispatch(&message) {
                server.send(frame);
            }
            menu_text = Some(editor.text(&uri).to_owned());
        }
        if message["id"] == 11 {
            break;
        }
    }
    assert!(
        menu_text.as_deref().is_some_and(|text| text != stale_text),
        "the commit menu advanced the session"
    );
    // Return to a text the document still matches but the session has moved past.
    replace_all(&mut server, &mut editor, &uri, &stale_text);
    let before = fixtures::git(repo.path(), &["status", "--porcelain"]);
    replace(&mut server, &mut editor, &uri, stale_line, 0, 0, "s");
    let mut reported = false;
    for _ in 0..40 {
        let message = server.recv();
        match message["method"].as_str() {
            Some("window/showMessage") => {
                let text = message["params"]["message"].as_str().unwrap_or_default();
                if text.contains("changed since displayed") {
                    reported = true;
                    break;
                }
            }
            Some("workspace/applyEdit") => {
                server.send(json!({"jsonrpc":"2.0","id":message["id"],"result":{"applied":false}}));
            }
            _ => {}
        }
    }
    assert!(reported, "the stale edit reported its refresh");
    let repaired = apply(&mut server, &mut editor);
    assert!(
        repaired.is_empty(),
        "the refresh itself reports nothing: {repaired:?}"
    );
    settle(&mut server, &mut editor);
    assert_eq!(
        editor.text(&uri),
        menu_text.expect("the commit menu text"),
        "a stale key repairs the document to the exact current view"
    );
    assert_eq!(
        fixtures::git(repo.path(), &["status", "--porcelain"]),
        before,
        "a stale key edit never mutates Git"
    );
}

#[test]
fn chord_and_menu_steps_keep_server_state() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n")])
        .modify("f.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Exec Client", true);
    let line = line_of(&editor, &uri, "f.txt");
    let before = fixtures::git(repo.path(), &["status", "--porcelain"]);
    replace(&mut server, &mut editor, &uri, line, 0, 0, "g");
    assert!(
        apply(&mut server, &mut editor).is_empty(),
        "safe chord prefix accepted"
    );
    assert!(!editor.text(&uri).starts_with('g'), "chord prefix repaired");
    replace(&mut server, &mut editor, &uri, line, 0, 0, "r");
    assert!(
        apply(&mut server, &mut editor).is_empty(),
        "pending chord completed rather than refusing an unbound r"
    );
    assert_eq!(
        fixtures::git(repo.path(), &["status", "--porcelain"]),
        before,
        "the chord only refreshed"
    );
    let line = line_of(&editor, &uri, "f.txt");
    replace(&mut server, &mut editor, &uri, line, 0, 0, "c");
    apply(&mut server, &mut editor);
    assert!(
        editor.text(&uri).contains("Commit"),
        "the commit menu replaced the status document: {:?}\n{}",
        editor.text(&uri),
        server.stderr_text()
    );
    let menu = editor.text(&uri).to_owned();
    replace(&mut server, &mut editor, &uri, 0, 0, 0, "-");
    apply(&mut server, &mut editor);
    replace(&mut server, &mut editor, &uri, 0, 0, 0, "a");
    apply(&mut server, &mut editor);
    assert!(
        editor.text(&uri).contains("Commit"),
        "menu progression kept the menu view"
    );
    assert_ne!(editor.text(&uri), menu, "-a toggled the commit menu switch");
    assert!(
        editor.text(&uri).contains("git commit --all"),
        "the authoritative menu reflects --all"
    );
    assert_eq!(
        fixtures::git(repo.path(), &["status", "--porcelain"]),
        before,
        "menu keys never mutated Git"
    );
}

// Managed commit drafts need the Unix helper/validated-fd boundary. On Windows
// `EditRegistry::create` is the platform stub at src/editor.rs:791-794
// ("managed commit drafts require Unix"), so commit creation answers the open
// request with a showMessage and the `.git/COMMIT_EDITMSG` frames awaited below
// never arrive; the test then stalls in `pump`'s bounded receive instead of
// failing clearly. Real Windows draft support belongs to the deferred Windows
// phase; tests/plain_draft_windows.rs pins the refusal.
#[cfg(unix)]
#[test]
fn plain_armed_stage_key_is_refused_while_a_commit_draft_owns_the_repository() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("initial", [("f.txt", "one\n"), ("g.txt", "unchanged\n")])
        .modify("f.txt", "two\n")
        .modify("g.txt", "changed\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Exec Client", true);
    let mut seen = Vec::new();

    // Stage f.txt so commit creation has something to commit.
    let (stage, id) = wait_for_action(
        &mut server,
        &mut editor,
        &mut seen,
        &uri,
        "f.txt",
        "status.stage",
        20,
    );
    let staged = execute_action(&mut server, &mut editor, &mut seen, stage, id);
    assert!(staged["error"].is_null(), "{staged}");
    let mut id = id + 1;
    let _ = settle(&mut server, &mut editor);

    // Open the commit menu and start a commit draft that owns the repository.
    let (open_commit, next) = wait_for_action(
        &mut server,
        &mut editor,
        &mut seen,
        &uri,
        "f.txt",
        "open.commit",
        id,
    );
    id = next;
    let opened = execute_action(&mut server, &mut editor, &mut seen, open_commit, id);
    assert!(opened["error"].is_null(), "{opened}");
    id += 1;
    let _ = settle(&mut server, &mut editor);
    replace(&mut server, &mut editor, &uri, 0, 0, 0, "c");
    let draft_uri = uri_from_path(&repo.path().join(".git/COMMIT_EDITMSG"))
        .expect("native path has a file URI")
        .as_str()
        .to_owned();
    let deadline = Instant::now() + Duration::from_secs(20);
    while !seen.iter().any(|message| {
        message["method"] == "window/showDocument" && message["params"]["uri"] == draft_uri
    }) {
        assert!(
            Instant::now() < deadline,
            "commit draft was not opened: {seen:#?}"
        );
        pump(&mut server, &mut editor, &mut seen);
    }
    let template =
        std::fs::read_to_string(repo.path().join(".git/COMMIT_EDITMSG")).expect("commit template");
    server.send(editor.open(&draft_uri, &template));

    // The draft holds mutation authority while the status document stays usable.
    let deadline = Instant::now() + Duration::from_secs(20);
    while !(editor.text(&uri).contains("g.txt") && editor.text(&uri).contains(&draft_uri)) {
        assert!(
            Instant::now() < deadline,
            "status document did not return: {:#?}",
            editor.text(&uri)
        );
        pump(&mut server, &mut editor, &mut seen);
    }
    let _ = settle(&mut server, &mut editor);

    let head = repo.git(&["rev-parse", "HEAD"]);
    let index = repo.git(&["write-tree"]);
    let worktree = repo.git(&["status", "--porcelain=v1"]);
    let diff = repo.git(&["diff", "--binary"]);
    let before = editor.text(&uri).to_owned();
    let line = line_of(&editor, &uri, "g.txt");
    replace(&mut server, &mut editor, &uri, line, 0, 0, "s");
    let deadline = Instant::now() + Duration::from_secs(15);
    let mut refusal = None;
    while refusal.is_none() {
        assert!(
            Instant::now() < deadline,
            "deferred key was not refused: {seen:#?}"
        );
        let message = pump(&mut server, &mut editor, &mut seen);
        if message["method"] == "window/showMessage" {
            let text = message["params"]["message"].as_str().unwrap_or_default();
            if text == "Wait for the current Git operation to finish" {
                refusal = Some(text.to_owned());
            }
        }
    }
    let _ = settle(&mut server, &mut editor);
    assert_eq!(
        editor.text(&uri),
        before,
        "the refused key was repaired to the authoritative status text"
    );
    assert_eq!(
        repo.git(&["rev-parse", "HEAD"]),
        head,
        "the refused key never committed"
    );
    assert_eq!(
        repo.git(&["write-tree"]),
        index,
        "the refused key never touched the index"
    );
    assert_eq!(
        repo.git(&["status", "--porcelain=v1"]),
        worktree,
        "the refused key never touched the worktree"
    );
    assert_eq!(
        repo.git(&["diff", "--binary"]),
        diff,
        "the refused key left the diff unchanged"
    );

    // Abort the draft, releasing repository mutation authority.
    for _ in 0..2 {
        let offered = offered_actions(&mut server, &mut editor, &mut seen, &draft_uri, 0, id);
        id += 1;
        let Some(cancel) = offered
            .iter()
            .find(|action| action["command"]["arguments"][0]["command"] == "common.cancel")
        else {
            break;
        };
        let cancelled = execute_action(
            &mut server,
            &mut editor,
            &mut seen,
            cancel["command"]["arguments"][0].clone(),
            id,
        );
        id += 1;
        assert!(cancelled["error"].is_null(), "{cancelled}");
    }
    server.send(editor.close(&draft_uri));
    let deadline = Instant::now() + Duration::from_secs(20);
    while editor.text(&uri).contains(&draft_uri) || !editor.text(&uri).contains("g.txt") {
        assert!(
            Instant::now() < deadline,
            "status document did not return after abort: {:#?}",
            editor.text(&uri)
        );
        pump(&mut server, &mut editor, &mut seen);
    }
    let _ = settle(&mut server, &mut editor);

    // The same armed key stages once the deferred operation has released ownership.
    let line = line_of(&editor, &uri, "g.txt");
    replace(&mut server, &mut editor, &uri, line, 0, 0, "s");
    apply(&mut server, &mut editor);
    assert_eq!(
        fixtures::git(repo.path(), &["diff", "--cached", "--name-only"]),
        "f.txt\ng.txt\n",
        "the same key stages after the draft is aborted: {}",
        server.stderr_text()
    );
    assert_eq!(
        fixtures::git(repo.path(), &["diff", "--name-only"]),
        "",
        "the worktree is clean after the released key staged"
    );
    assert!(
        !editor.text(&uri).lines().any(|line| line.starts_with('s')),
        "the typed key was removed by the authoritative repair"
    );
    assert_eq!(
        repo.git(&["rev-parse", "HEAD"]),
        head,
        "staging after release never commits"
    );
}

/// The hunk text with git's function-context suffix dropped from each header.
fn hunk_text(diff: &str) -> String {
    let mut out = String::new();
    for line in diff.lines() {
        if let Some(rest) = line.strip_prefix("@@") {
            if let Some(end) = rest.find("@@") {
                out.push_str("@@");
                out.push_str(&rest[..end + 2]);
                out.push('\n');
                continue;
            }
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// The staged hunk header of the only staged section.
fn staged_hunk_line(editor: &FakeEditor, uri: &str) -> u32 {
    let staged = line_of(editor, uri, "Staged changes");
    line_from(editor, uri, staged, "@@")
}

#[test]
fn typed_key_stages_and_unstages_one_hunk_with_exact_diff() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", fixtures::lines(40).to_string())])
        .modify("f.txt", fixtures::two_hunk_changes())
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Exec Client", true);
    // The first hunk header is the nearest one above the changed line.
    let changed = line_of(&editor, &uri, "+line5 CHANGED");
    let hunk = line_upto(&editor, &uri, changed, "@@");

    replace(&mut server, &mut editor, &uri, hunk, 0, 1, "s");
    let messages = apply(&mut server, &mut editor);
    assert!(messages.is_empty(), "{messages:?}");
    let cached = fixtures::git(repo.path(), &["diff", "--cached", "-U0", "--", "f.txt"]);
    assert_eq!(
        hunk_text(&cached[cached.find("@@").expect("staged hunk header")..]),
        "@@ -5 +5 @@\n-line5\n+line5 CHANGED\n",
        "the key staged exactly the edited hunk: {cached}"
    );
    let unstaged = fixtures::git(repo.path(), &["diff", "-U0", "--", "f.txt"]);
    assert_eq!(
        hunk_text(&unstaged[unstaged.find("@@").expect("unstaged hunk header")..]),
        "@@ -35 +35 @@\n-line35\n+line35 CHANGED\n",
        "the sibling hunk stays unstaged: {unstaged}"
    );
    assert!(
        !editor.text(&uri).lines().any(|line| line.starts_with('s')),
        "the typed key was removed by the authoritative repair"
    );
    assert!(
        editor.text(&uri).contains("Staged changes (1)")
            && editor.text(&uri).contains("Unstaged changes (1)"),
        "the repair shows both sections: {}",
        editor.text(&uri)
    );

    let hunk = staged_hunk_line(&editor, &uri);
    replace(&mut server, &mut editor, &uri, hunk, 0, 1, "u");
    let messages = apply(&mut server, &mut editor);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(
        fixtures::git(repo.path(), &["diff", "--cached", "--name-only"]),
        "",
        "the unstage key emptied the index"
    );
    let unstaged = fixtures::git(repo.path(), &["diff", "-U0", "--", "f.txt"]);
    assert_eq!(
        hunk_text(&unstaged[unstaged.find("@@").expect("unstaged hunk header")..]),
        "@@ -5 +5 @@\n-line5\n+line5 CHANGED\n@@ -35 +35 @@\n-line35\n+line35 CHANGED\n",
        "both hunks are unstaged with exactly their content: {unstaged}"
    );
    assert!(
        !editor.text(&uri).lines().any(|line| line.starts_with('u')),
        "the unstage key was removed by the authoritative repair"
    );
    assert!(
        editor.text(&uri).contains("Staged changes (0)")
            && editor.text(&uri).contains("Unstaged changes (1)"),
        "the repair shows the refreshed sections: {}",
        editor.text(&uri)
    );
}

#[test]
fn visual_selection_key_stages_both_selected_files() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n"), ("g.txt", "one\n")])
        .modify("f.txt", "two\n")
        .modify("g.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Exec Client", true);
    let start = line_of(&editor, &uri, "f.txt");
    let end = line_of(&editor, &uri, "g.txt");
    let end_column = editor
        .text(&uri)
        .lines()
        .nth(end as usize)
        .expect("g.txt row")
        .len() as u32;
    // A selection replacement is a deletion paired with the one-character key
    // typed at its start, so both steps keep the displayed selection.
    replace_span(
        &mut server,
        &mut editor,
        &uri,
        (start, 0),
        (end, end_column),
        "",
    );
    replace_span(&mut server, &mut editor, &uri, (start, 0), (start, 0), "s");
    let messages = apply(&mut server, &mut editor);
    assert!(messages.is_empty(), "{messages:?}");
    assert_eq!(
        fixtures::git(repo.path(), &["diff", "--cached", "--name-only"]),
        "f.txt\ng.txt\n",
        "the selected rows staged exactly both files: {}",
        server.stderr_text()
    );
    assert_eq!(
        fixtures::git(repo.path(), &["diff", "--name-only"]),
        "",
        "no selected change was left unstaged"
    );
    assert!(
        !editor.text(&uri).lines().any(|line| line.starts_with('s')),
        "the typed key was removed by the authoritative repair"
    );
    assert!(
        editor.text(&uri).contains("Staged changes (2)"),
        "the repair shows both files staged: {}",
        editor.text(&uri)
    );
}

#[test]
fn standard_profile_motion_keys_are_admitted_and_repaired_verbatim() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n")])
        .modify("f.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open_config(
        &repo,
        "Key Exec Client",
        json!({"profile":"standard","plain":{"keys":{"default":true}}}),
        &[],
    );
    assert!(editor.text(&uri).contains("Keys: on (default)"));
    let before = editor.text(&uri).to_owned();
    let git_before = fixtures::git(repo.path(), &["status", "--porcelain"]);
    let head = fixtures::git(repo.path(), &["rev-parse", "HEAD"]);

    // `n` and `p` are the standard profile's section motions and are admitted
    // against the live view rather than refused as unbound.
    for key in ["n", "p"] {
        replace(&mut server, &mut editor, &uri, 0, 0, 0, key);
        let messages = apply(&mut server, &mut editor);
        assert!(
            messages.is_empty(),
            "motion {key} is admitted without a refusal: {messages:?}"
        );
        settle(&mut server, &mut editor);
        assert_eq!(
            editor.text(&uri),
            before,
            "motion {key} repairs the typed character byte for byte"
        );
        assert_eq!(
            fixtures::git(repo.path(), &["status", "--porcelain"]),
            git_before,
            "motion {key} never mutates Git"
        );
        assert_eq!(fixtures::git(repo.path(), &["rev-parse", "HEAD"]), head);
    }
}

#[test]
fn commit_menu_dash_a_pending_token_toggles_and_quit_restores() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n")])
        .modify("f.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Exec Client", true);
    let status_before = editor.text(&uri).to_owned();
    let git_before = fixtures::git(repo.path(), &["status", "--porcelain"]);
    let head = fixtures::git(repo.path(), &["rev-parse", "HEAD"]);
    let line = line_of(&editor, &uri, "f.txt");
    replace(&mut server, &mut editor, &uri, line, 0, 0, "c");
    apply(&mut server, &mut editor);
    assert!(
        editor.text(&uri).lines().any(|row| row == " Commit"),
        "the commit menu replaced the status document: {}",
        editor.text(&uri)
    );

    let row = line_of(&editor, &uri, "-a");
    replace(&mut server, &mut editor, &uri, row, 0, 0, "-");
    apply(&mut server, &mut editor);
    assert_eq!(
        token_type_at(&mut server, &mut editor, &uri, row, 2, 900),
        "muted",
        "the typed `-` is the visible pending prefix of the `-a` item"
    );

    replace(&mut server, &mut editor, &uri, row, 0, 0, "a");
    apply(&mut server, &mut editor);
    let row = line_of(&editor, &uri, "-a");
    assert_eq!(
        editor.text(&uri).lines().nth(row as usize),
        Some("  -a  Stage all modified and deleted files (--all)  [x]"),
        "the completed `-a` toggles the switch: {}",
        editor.text(&uri)
    );
    assert!(
        editor.text(&uri).contains("git commit --all"),
        "the preview reflects --all: {}",
        editor.text(&uri)
    );

    replace(&mut server, &mut editor, &uri, 0, 0, 0, "q");
    apply(&mut server, &mut editor);
    settle(&mut server, &mut editor);
    assert!(
        !editor.text(&uri).lines().any(|row| row == " Commit"),
        "q closed the menu: {}",
        editor.text(&uri)
    );
    assert_eq!(
        editor.text(&uri).lines().skip(1).collect::<Vec<_>>(),
        status_before.lines().skip(1).collect::<Vec<_>>(),
        "quitting the menu restores the status document"
    );
    assert_eq!(
        fixtures::git(repo.path(), &["status", "--porcelain"]),
        git_before,
        "the toggled and cancelled menu never mutates Git"
    );
    assert_eq!(fixtures::git(repo.path(), &["rev-parse", "HEAD"]), head);
}

#[test]
fn unbound_key_sends_one_line_and_repairs_without_changes() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n")])
        .modify("f.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Exec Client", true);
    let before = editor.text(&uri).to_owned();
    let git_before = fixtures::git(repo.path(), &["status", "--porcelain"]);
    let line = line_of(&editor, &uri, "f.txt");
    replace(&mut server, &mut editor, &uri, line, 0, 0, ";");
    let messages = apply(&mut server, &mut editor);
    assert_eq!(
        messages,
        vec!["key is not bound in the active profile".to_string()],
        "an unbound key reports exactly one line"
    );
    assert_eq!(
        editor.text(&uri),
        before,
        "the authoritative repair removed the typed character"
    );
    assert_eq!(
        fixtures::git(repo.path(), &["status", "--porcelain"]),
        git_before,
        "an unbound key changes nothing"
    );
}
