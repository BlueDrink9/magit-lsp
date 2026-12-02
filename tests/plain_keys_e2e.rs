//! Targeted Plain-key safety regressions against real disposable repositories.
//!
//! Each test pins one edge of the key-admission contract: only an armed,
//! eligible, correctly shaped single-character edit of the displayed status
//! document may run a command, and every refusal repairs the document to the
//! authoritative render without touching Git.

#[cfg(unix)]
use fixtures::fake_git;
use fixtures::stdio;
use magit_lsp_test_support as fixtures;
use magit_lsp_test_support::fake_editor::{FakeEditor, Profile};

use magit_lsp::file_uri::uri_from_path;
use serde_json::{json, Value};
use std::time::Duration;

fn open(
    repo: &fixtures::RepoFixture,
    client_name: &str,
    keys: bool,
) -> (stdio::TestServer, FakeEditor, String) {
    open_config(
        repo,
        client_name,
        json!({"plain":{"keys":{"default":keys}}}),
        &[],
    )
}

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
    apply(&mut server, &mut editor, &uri);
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

/// Apply one authoritative edit of `uri` and send its echo.
fn apply(server: &mut stdio::TestServer, editor: &mut FakeEditor, uri: &str) -> Vec<String> {
    let (edit, mut messages) = next_apply(server);
    answer_request(server, editor, &edit);
    messages.extend(settle(server, editor, uri));
    messages
}

/// Process all edits preceding a reader barrier for `uri`.
fn settle(server: &mut stdio::TestServer, editor: &mut FakeEditor, uri: &str) -> Vec<String> {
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
                    answer_request(server, editor, &message);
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

/// Replace one exact span and send its ranged didChange.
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

fn line_of(editor: &FakeEditor, uri: &str, needle: &str) -> u32 {
    editor
        .text(uri)
        .lines()
        .position(|line| line.contains(needle))
        .unwrap_or_else(|| panic!("missing line containing {needle}")) as u32
}

fn line_length(editor: &FakeEditor, uri: &str, line: u32) -> u32 {
    editor
        .text(uri)
        .lines()
        .nth(line as usize)
        .expect("rendered line")
        .len() as u32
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

/// Answer one server request after it has already been read.
///
/// The applied response is sent before the document echo: a render delivery can
/// hold the Plain lifecycle guard until its response arrives, and an echo that
/// reaches the reader first then blocks the response behind it.
fn answer_request(server: &mut stdio::TestServer, editor: &mut FakeEditor, message: &Value) {
    let frames = editor.dispatch(message);
    let (mut responses, echoes): (Vec<Value>, Vec<Value>) = frames
        .into_iter()
        .partition(|frame| frame["method"].is_null() && frame.get("result").is_some());
    responses.extend(echoes);
    for frame in responses {
        server.send(frame);
    }
}

/// Pump one frame: answer server requests and let the editor apply their edits.
fn pump(server: &mut stdio::TestServer, editor: &mut FakeEditor, seen: &mut Vec<Value>) -> Value {
    let message = server.recv();
    seen.push(message.clone());
    if message["method"].is_string() && !message["id"].is_null() {
        answer_request(server, editor, &message);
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

fn git_state(repo: &fixtures::RepoFixture) -> (String, String, String, String) {
    (
        repo.git(&["rev-parse", "HEAD"]),
        repo.git(&["write-tree"]),
        repo.git(&["status", "--porcelain=v1"]),
        repo.git(&["diff", "--cached", "--name-only"]),
    )
}

#[cfg(unix)]
#[test]
fn fast_repeated_key_drops_the_second_edit_and_stages_only_the_first_target() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n"), ("g.txt", "one\n")])
        .modify("f.txt", "two\n")
        .modify("g.txt", "two\n")
        .build();
    let gate = fake_git::GatedGit::arm("add");
    let (mut server, mut editor, uri) = open_config(
        &repo,
        "Key Safety Client",
        json!({"plain":{"keys":{"default":true}}}),
        &gate.child_env(),
    );
    let before = editor.text(&uri).to_owned();
    let line = line_of(&editor, &uri, "f.txt");
    replace_span(&mut server, &mut editor, &uri, (line, 0), (line, 0), "s");
    gate.wait_entered();
    // A second key arrives while the first command still owns Git. It must be
    // dropped and repaired, never queued for later execution.
    let other = line_of(&editor, &uri, "g.txt");
    replace_span(&mut server, &mut editor, &uri, (other, 0), (other, 0), "s");
    gate.release();
    server.recv_timeout = Duration::from_secs(10);
    apply(&mut server, &mut editor, &uri);
    assert_eq!(
        fixtures::git(repo.path(), &["diff", "--cached", "--name-only"]),
        "f.txt\n",
        "only the first key staged: {}",
        server.stderr_text()
    );
    assert_eq!(
        fixtures::git(repo.path(), &["diff", "--name-only"]),
        "g.txt\n",
        "the dropped busy key never staged g.txt"
    );
    assert!(
        !editor.text(&uri).lines().any(|row| row.starts_with('s')),
        "both typed keys were removed by the authoritative repair"
    );
    // The dropped busy edit leaves the key worker finishing its repair. A
    // fresh key after that completion must stage g.txt; retry a bounded number
    // of times while the worker's post-repair cleanup is still unobservable.
    let mut staged = false;
    for attempt in 0..4 {
        let line = line_of(&editor, &uri, "g.txt");
        replace_span(&mut server, &mut editor, &uri, (line, 0), (line, 0), "s");
        apply(&mut server, &mut editor, &uri);
        if fixtures::git(repo.path(), &["diff", "--cached", "--name-only"]) == "f.txt\ng.txt\n" {
            staged = true;
            break;
        }
        assert!(attempt < 3, "a fresh key works after the busy refusal");
    }
    assert!(
        staged,
        "a fresh key works after the busy refusal: {}",
        server.stderr_text()
    );
    let _ = before;
}

#[test]
fn server_repair_echo_is_never_read_as_a_key() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n"), ("g.txt", "one\n")])
        .modify("f.txt", "two\n")
        .modify("g.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Safety Client", true);
    let line = line_of(&editor, &uri, "f.txt");
    replace_span(&mut server, &mut editor, &uri, (line, 0), (line, 0), "s");
    let messages = apply(&mut server, &mut editor, &uri);
    assert!(messages.is_empty(), "{messages:?}");
    let after = git_state(&repo);
    assert_eq!(after.3, "f.txt\n");
    // Replay the echo's exact text once more as a no-op notification. The
    // server must neither dispatch another command nor push a repair.
    let text = editor.text(&uri).to_owned();
    let version = {
        let document = editor.documents.get_mut(&uri).expect("open document");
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
    let replay = settle(&mut server, &mut editor, &uri);
    assert!(
        replay.is_empty(),
        "a replayed repair echo must not run a key: {replay:?}"
    );
    assert_eq!(editor.text(&uri), text, "a replayed echo changes nothing");
    assert_eq!(git_state(&repo), after, "a replayed echo never mutates Git");
}

#[test]
fn paste_and_many_character_input_are_rejected_and_repaired() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n")])
        .modify("f.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Safety Client", true);
    let before = editor.text(&uri).to_owned();
    let git = git_state(&repo);
    let line = line_of(&editor, &uri, "f.txt");
    for paste in ["ss", "s ", "stage", "s\n"] {
        replace_span(&mut server, &mut editor, &uri, (line, 0), (line, 0), paste);
        let messages = apply(&mut server, &mut editor, &uri);
        assert!(
            messages.is_empty(),
            "a multi-character edit is refused without a command message: {paste:?} {messages:?}"
        );
        assert!(
            !editor.text(&uri).starts_with(paste.trim_end()),
            "paste {paste:?} was repaired"
        );
        assert_eq!(
            editor.text(&uri),
            before,
            "paste {paste:?} repairs to the authoritative text"
        );
        assert_eq!(git_state(&repo), git, "paste {paste:?} never mutates Git");
    }
}

#[test]
fn edits_in_another_uri_are_ignored() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n")])
        .modify("f.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Safety Client", true);
    let status = editor.text(&uri).to_owned();
    let git = git_state(&repo);
    let other = uri_from_path(&repo.path().join("f.txt"))
        .expect("native path has a file URI")
        .as_str()
        .to_owned();
    server.send(editor.open(&other, "two\n"));
    // A file document is not a Plain status document: its edit is ordinary
    // document synchronization and never a key.
    replace_span(&mut server, &mut editor, &other, (0, 0), (0, 0), "s");
    settle(&mut server, &mut editor, &uri);
    assert_eq!(
        editor.text(&other),
        "stwo\n",
        "the other document keeps its own edit"
    );
    assert_eq!(
        editor.text(&uri),
        status,
        "the status document is untouched"
    );
    assert_eq!(
        git_state(&repo),
        git,
        "an edit in another URI never mutates Git"
    );
    server.send(editor.close(&other));
}

#[test]
fn prompt_field_edits_are_field_input_not_keys() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n")])
        .modify("f.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Safety Client", true);
    let mut seen = Vec::new();
    let open_commit = plain_args(&actions(&mut server, &uri, 9200), "open.commit");
    let opened = execute_action(&mut server, &mut editor, &mut seen, open_commit, 9201);
    assert!(opened["error"].is_null(), "{opened}");
    settle(&mut server, &mut editor, &uri);
    let author_row = line_of(&editor, &uri, "Override the author");
    server.send(json!({"jsonrpc":"2.0","id":9202,"method":"textDocument/codeAction","params":{"textDocument":{"uri":uri},"range":{"start":{"line":author_row,"character":0},"end":{"line":author_row,"character":0}},"context":{"diagnostics":[]}}}));
    let author = plain_args(
        &server.response_with_id(9202)["result"]
            .as_array()
            .unwrap()
            .clone(),
        "menu.run-option",
    );
    let prompted = execute_action(&mut server, &mut editor, &mut seen, author, 9203);
    assert!(prompted["error"].is_null(), "{prompted}");
    settle(&mut server, &mut editor, &uri);
    let submit = line_of(&editor, &uri, "Submit");
    let field = submit - 1;
    assert_eq!(
        editor.text(&uri).lines().nth(field as usize),
        Some(""),
        "the author field starts empty"
    );
    let git = git_state(&repo);
    replace_span(&mut server, &mut editor, &uri, (field, 0), (field, 0), "s");
    let messages = settle(&mut server, &mut editor, &uri);
    assert!(
        messages.is_empty(),
        "a field edit is not a key refusal: {messages:?}"
    );
    assert_eq!(
        editor.text(&uri).lines().nth(field as usize),
        Some("s"),
        "the field keeps the typed input: {}",
        editor.text(&uri)
    );
    assert_eq!(
        git_state(&repo),
        git,
        "a prompt field edit never mutates Git"
    );
    assert!(
        editor.text(&uri).contains("Submit"),
        "the prompt stayed open"
    );
}

#[cfg(unix)]
#[test]
fn commit_file_edits_are_never_read_as_keys() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("initial", [("f.txt", "one\n"), ("g.txt", "unchanged\n")])
        .modify("f.txt", "two\n")
        .modify("g.txt", "changed\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Safety Client", true);
    let mut seen = Vec::new();

    // Stage f.txt so commit creation has something to commit.
    let mut stage = None;
    for line in 0..editor.text(&uri).lines().count() as u32 {
        let offered = offered_actions(
            &mut server,
            &mut editor,
            &mut seen,
            &uri,
            line,
            9300 + i64::from(line),
        );
        if let Some(found) = offered.iter().find_map(|action| {
            let args = &action["command"]["arguments"][0];
            (args["command"] == "status.stage").then(|| args.clone())
        }) {
            stage = Some(found);
            break;
        }
    }
    let stage = stage.expect("the status offers a stage action");
    let staged = execute_action(&mut server, &mut editor, &mut seen, stage, 9350);
    assert!(staged["error"].is_null(), "{staged}");
    settle(&mut server, &mut editor, &uri);
    assert!(
        fixtures::git(repo.path(), &["diff", "--cached", "--name-only"]).contains("f.txt"),
        "the staging action prepared a commit: {}",
        server.stderr_text()
    );
    let open_commit = plain_args(&actions(&mut server, &uri, 9351), "open.commit");
    let opened = execute_action(&mut server, &mut editor, &mut seen, open_commit, 9352);
    assert!(opened["error"].is_null(), "{opened}");
    settle(&mut server, &mut editor, &uri);
    let draft_uri = uri_from_path(&repo.path().join(".git/COMMIT_EDITMSG"))
        .expect("native path has a file URI")
        .as_str()
        .to_owned();
    // Open the draft buffer before the run so its template edit applies to a
    // known client version instead of racing a later user edit.
    server.send(editor.open(&draft_uri, ""));
    // Select the commit creation through the offered code action, so a late
    // menu render can never race a typed key.
    let mut id = 9353;
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    let create = 'search: loop {
        for line in 0..editor.text(&uri).lines().count() as u32 {
            let offered = offered_actions(&mut server, &mut editor, &mut seen, &uri, line, id);
            id += 1;
            if let Some(create) = offered.iter().find_map(|action| {
                let args = &action["command"]["arguments"][0];
                (args["command"] == "menu.run-action" && args["target"]["itemKey"].is_string())
                    .then(|| args.clone())
            }) {
                break 'search create;
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the commit menu never offered commit creation"
        );
    };
    let created = execute_action(&mut server, &mut editor, &mut seen, create, id);
    assert!(created["error"].is_null(), "{created}");
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while !seen.iter().any(|message| {
        message["method"] == "window/showDocument" && message["params"]["uri"] == draft_uri
    }) {
        assert!(
            std::time::Instant::now() < deadline,
            "commit draft was not opened: {seen:#?}"
        );
        pump(&mut server, &mut editor, &mut seen);
    }
    let template =
        std::fs::read_to_string(repo.path().join(".git/COMMIT_EDITMSG")).expect("commit template");
    // The template edit may follow the showDocument request; drain it before
    // editing so the draft text has a known base.
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while editor.text(&draft_uri) != template {
        assert!(
            std::time::Instant::now() < deadline,
            "the commit draft never received its template: {:?}",
            editor.text(&draft_uri)
        );
        pump(&mut server, &mut editor, &mut seen);
    }

    let git = git_state(&repo);
    let status = editor.text(&uri).to_owned();
    let draft_before = editor.text(&draft_uri).to_owned();
    assert_eq!(
        draft_before, template,
        "the draft template was applied before any edit"
    );
    // `s` is the stage key on the status document, but here it is ordinary
    // commit-message text.
    replace_span(&mut server, &mut editor, &draft_uri, (0, 0), (0, 0), "s");
    settle(&mut server, &mut editor, &draft_uri);
    assert_eq!(
        editor.text(&draft_uri),
        format!("s{draft_before}"),
        "the commit file keeps the typed character"
    );
    assert_eq!(
        editor.text(&uri),
        status,
        "the status document is untouched by a commit-file edit"
    );
    assert_eq!(
        git_state(&repo),
        git,
        "a commit-file edit never stages, unstages or commits"
    );
}

#[test]
fn keys_off_ignores_every_edit_and_repairs_without_mutating_git() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n")])
        .modify("f.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Safety Client", false);
    assert!(editor.text(&uri).contains("Keys: off"));
    let before = editor.text(&uri).to_owned();
    let git = git_state(&repo);
    let line = line_of(&editor, &uri, "f.txt");
    replace_span(&mut server, &mut editor, &uri, (line, 0), (line, 0), "s");
    apply(&mut server, &mut editor, &uri);
    assert_eq!(editor.text(&uri), before, "keys-off typing is repaired");
    replace_span(&mut server, &mut editor, &uri, (line, 0), (line, 0), "ss");
    apply(&mut server, &mut editor, &uri);
    assert_eq!(editor.text(&uri), before, "keys-off paste is repaired");
    let end = line_length(&editor, &uri, line);
    replace_span(&mut server, &mut editor, &uri, (line, 0), (line, end), "");
    apply(&mut server, &mut editor, &uri);
    assert_eq!(editor.text(&uri), before, "keys-off deletion is repaired");
    assert_eq!(git_state(&repo), git, "keys off never mutates Git");
}

#[test]
fn stale_pending_deletion_never_joins_a_later_insert() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n"), ("g.txt", "one\n")])
        .modify("f.txt", "two\n")
        .modify("g.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open_config(
        &repo,
        "Key Safety Client",
        json!({"plain":{"keys":{"default":true,"pair_timeout_ms":30}}}),
        &[],
    );
    let git = git_state(&repo);
    let before = editor.text(&uri).to_owned();
    let f = line_of(&editor, &uri, "f.txt");
    let g = line_of(&editor, &uri, "g.txt");
    let f_end = line_length(&editor, &uri, f);

    // The deletion waits, but an insertion at a different start is not its pair.
    replace_span(&mut server, &mut editor, &uri, (f, 0), (f, f_end), "");
    replace_span(&mut server, &mut editor, &uri, (g, 0), (g, 0), "s");
    apply(&mut server, &mut editor, &uri);
    assert_eq!(
        git_state(&repo),
        git,
        "an unrelated insertion never joins a pending deletion"
    );
    assert_eq!(
        editor.text(&uri),
        before,
        "the unrelated pair is repaired to the authoritative text"
    );

    // A deletion whose pair arrives after the timeout is stale too.
    let f = line_of(&editor, &uri, "f.txt");
    let f_end = line_length(&editor, &uri, f);
    replace_span(&mut server, &mut editor, &uri, (f, 0), (f, f_end), "");
    std::thread::sleep(Duration::from_millis(80));
    replace_span(&mut server, &mut editor, &uri, (f, 0), (f, 0), "s");
    apply(&mut server, &mut editor, &uri);
    assert_eq!(
        git_state(&repo),
        git,
        "a timed-out pending deletion never becomes a key"
    );
    assert_eq!(
        editor.text(&uri),
        before,
        "the expired pair is repaired to the authoritative text"
    );
}

#[test]
fn undo_after_repair_is_repaired_and_known_reinsert_risk_is_documented() {
    let (repo, _) = fixtures::RepoFixture::new()
        .commit("init", [("f.txt", "one\n")])
        .modify("f.txt", "two\n")
        .build();
    let (mut server, mut editor, uri) = open(&repo, "Key Safety Client", true);
    let before = editor.text(&uri).to_owned();
    let line = line_of(&editor, &uri, "f.txt");
    replace_span(&mut server, &mut editor, &uri, (line, 0), (line, 0), "s");
    apply(&mut server, &mut editor, &uri);
    let repaired = editor.text(&uri).to_owned();
    let git = git_state(&repo);
    assert_eq!(git.3, "f.txt\n");

    // Known re-insert risk: an editor undo restores the pre-repair text, which
    // contains the typed character. Approximate that undo as a rangeless
    // restore; a batched or multi-character undo is refused as a non-key shape,
    // and a net one-character re-insert only executes against a matching
    // displayed snapshot, never this stale text.
    let line = line_of(&editor, &uri, "f.txt");
    let mut undone = before.clone();
    let offset = line_offset(&undone, line);
    undone.insert(offset, 's');
    let document = editor.documents.get_mut(&uri).expect("open document");
    document.text = undone.clone();
    document.version += 1;
    server.send(json!({
        "jsonrpc":"2.0","method":"textDocument/didChange",
        "params":{
            "textDocument":{"uri":uri,"version":document.version},
            "contentChanges":[{"text":undone}]
        }
    }));
    apply(&mut server, &mut editor, &uri);
    settle(&mut server, &mut editor, &uri);
    assert_eq!(
        editor.text(&uri),
        repaired,
        "the undo re-insert is repaired to the post-stage render"
    );
    assert_eq!(
        git_state(&repo),
        git,
        "the undo re-insert never repeats the staged mutation"
    );
}
