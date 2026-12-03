//! `textDocument/semanticTokens/full` over real pipes: the encoded data must
//! decode back to the tree's tokens, with UTF-16 columns and modifiers.

use magit_lsp_test_support as common;

use common::stdio::*;
use common::*;
use magit_lsp::status_view;
use magit_lsp::status_view::StatusView;
use magit_lsp::tree::{NodeKind, Token, Tree};
use magit_lsp::view::{Ctx, Placement, View, ViewKind, Viewport};
use serde_json::{json, Value};
use std::time::Duration;

#[test]
fn semantic_role_table_has_unique_names_and_client_metadata() {
    let roles = magit_lsp::semantic_tokens::roles();
    let mut names = std::collections::HashSet::new();
    for role in roles {
        assert!(names.insert(role.name), "duplicate role {}", role.name);
        assert!(!role.group.is_empty(), "missing group for {}", role.name);
        assert!(!role.scope.is_empty(), "missing scope for {}", role.name);
        assert!(
            !role.name.starts_with("magit."),
            "legacy role {}",
            role.name
        );
    }
}

fn emitted_roles(tree: &Tree) -> std::collections::HashSet<&'static str> {
    magit_lsp::semantic_tokens::encode(tree)
        .data
        .iter()
        .map(|token| magit_lsp::semantic_tokens::roles()[token.token_type as usize].name)
        .collect()
}

#[test]
fn log_view_semantic_response_emits_identifiers_and_refs() {
    let (fixture, _) = RepoFixture::new()
        .commit("role fixture", [("file.txt", "content\n")])
        .build();
    let mut test = TestSession::new(
        fixture.path().to_string_lossy(),
        magit_lsp::config::Profile::Vim,
    );
    test.open_view("log", ViewKind::Log, Placement::Main, WIDE_VIEWPORT);
    let roles = emitted_roles(test.tree_of("log"));
    assert!(
        roles.contains("identifier"),
        "log response roles: {roles:?}"
    );
    assert!(roles.contains("ref"), "log response roles: {roles:?}");

    // The hash and decoration spans must sit at their exact rendered offsets:
    // an 8-char OID prefix carrying `identifier`, immediately followed by the
    // ` (...)` decoration range carrying `ref`. Either span missing or shifted
    // leaves the log hashes/branch hints uncoloured, so this fails loudly.
    let tree = test.tree_of("log");
    let oid = tree
        .nodes
        .iter()
        .find_map(|node| node.copy.clone())
        .expect("log tree has a commit node with the full OID");
    let short = &oid[..oid.len().min(8)];
    assert_eq!(short.len(), 8, "log fixture OID has an 8-char display form");
    let line = tree
        .lines
        .iter()
        .position(|line| line.contains(short))
        .expect("rendered log line shows the short hash");
    let text = &tree.lines[line];
    let hash_start = text.find(short).unwrap();
    let hash_token = tree
        .tokens
        .iter()
        .find(|token| token.line == line && token.token_type == "identifier")
        .expect("log hash identifier span");
    assert_eq!(
        (hash_token.start, hash_token.length),
        (hash_start, 8),
        "identifier span must cover exactly the 8-char hash"
    );
    assert_eq!(&text[hash_start..hash_start + 8], short);
    let decoration_start = hash_start + 8;
    assert!(
        text[decoration_start..].starts_with(" ("),
        "decorations immediately follow the hash: {text:?}"
    );
    let decoration_end = text.find(')').expect("decorations close") + 1;
    let ref_token = tree
        .tokens
        .iter()
        .find(|token| token.line == line && token.token_type == "ref")
        .expect("log decoration ref span");
    assert_eq!(
        (ref_token.start, ref_token.length),
        (decoration_start, decoration_end - decoration_start),
        "ref span must cover exactly the decoration range"
    );
    assert!(text[ref_token.start..ref_token.start + ref_token.length].starts_with(" ("));

    // The header title must carry a `heading` span at the row start, and the
    // span must survive the real semantic encoding unchanged.
    let header = &tree.lines[0];
    let heading = tree
        .tokens
        .iter()
        .find(|token| token.line == 0 && token.token_type == "heading")
        .expect("log header heading span");
    assert_eq!(
        (heading.start, heading.length),
        (0, header.len()),
        "heading span must cover the title: {header:?}"
    );

    // The same spans must survive semantic encoding: `encode_lines` drops
    // unknown or overlapping tokens, so decode the real response and require
    // both spans back at the identical positions.
    let decoded = response_tokens(tree);
    assert!(
        decoded.iter().any(|candidate| candidate.line == 0
            && candidate.start == 0
            && candidate.length == utf16_len(header)
            && candidate.token_type == "heading"),
        "encoded response drops the heading span: {decoded:?}"
    );
    for token in [hash_token, ref_token] {
        let start = utf16_len(&text[..token.start]);
        let length = utf16_len(&text[token.start..token.start + token.length]);
        assert!(
            decoded.iter().any(|candidate| candidate.line == line as u32
                && candidate.start == start
                && candidate.length == length
                && candidate.token_type == token.token_type),
            "encoded response drops the {} span at {start}:{length}: {decoded:?}",
            token.token_type,
        );
    }
}

#[test]
fn menu_view_semantic_response_emits_key_role_and_item_attributes() {
    let (fixture, _) = RepoFixture::new()
        .commit("menu fixture", [("file.txt", "content\n")])
        .build();
    let (mut test, _) =
        TestSession::open_status_at(&fixture, magit_lsp::config::Profile::Vim, WIDE_VIEWPORT);
    let (menu, _) = test.open_via_command("open.commit");

    {
        let tree = test.tree_of(&menu.id);
        let roles = emitted_roles(tree);
        assert!(roles.contains("key"), "menu response roles: {roles:?}");

        let decoded = response_tokens(tree);
        let (types, modifiers) = legend_names();
        assert_eq!(
            decoded,
            expected_tokens(tree, &types, &modifiers),
            "the response must carry the rendered tree's spans and modifiers"
        );

        // `d` is the planned Reshelve action; `e` is the implemented Extend.
        let planned = label_attribute_modifiers(tree, &decoded, "Reshelve");
        assert_eq!(planned, vec!["planned".to_string()], "planned label span");
        let planned_key = key_attribute_modifiers(tree, &decoded, "d", "Reshelve");
        assert_eq!(planned_key, planned, "planned key span");
        let implemented = label_attribute_modifiers(tree, &decoded, "Extend");
        assert!(
            implemented.is_empty(),
            "implemented label span: {implemented:?}"
        );
        let implemented_key = key_attribute_modifiers(tree, &decoded, "e", "Extend");
        assert!(
            implemented_key.is_empty(),
            "implemented key span: {implemented_key:?}"
        );
    }

    // A pending `-` leaves the switches reachable and disables the actions.
    test.press("-");
    let tree = test.tree_of(&menu.id);
    let decoded = response_tokens(tree);
    let (types, modifiers) = legend_names();
    assert_eq!(
        decoded,
        expected_tokens(tree, &types, &modifiers),
        "the pending-step response must carry the rendered tree's spans and modifiers"
    );

    let disabled = label_attribute_modifiers(tree, &decoded, "Extend");
    assert_eq!(
        disabled,
        vec!["disabled".to_string()],
        "disabled label span"
    );
    let disabled_key = key_attribute_modifiers(tree, &decoded, "e", "Extend");
    assert_eq!(disabled_key, disabled, "disabled key span");
    let both = label_attribute_modifiers(tree, &decoded, "Reshelve");
    assert_eq!(
        both,
        vec!["planned".to_string(), "disabled".to_string()],
        "a planned action disabled by the pending step keeps both attributes"
    );
    let both_key = key_attribute_modifiers(tree, &decoded, "d", "Reshelve");
    assert_eq!(both_key, both, "planned+disabled key span");
    let enabled = label_attribute_modifiers(tree, &decoded, "Stage all modified and deleted files");
    assert!(
        enabled.is_empty(),
        "the still-enabled switch span stays untagged: {enabled:?}"
    );
}

#[test]
fn process_log_semantic_response_emits_warning_and_error_roles() {
    let (fixture, _) = RepoFixture::new()
        .commit("process fixture", [("file.txt", "content\n")])
        .build();
    let cwd = fixture.path().display().to_string();
    magit_lsp::runner::global_log().record(
        std::path::Path::new(&cwd),
        &["failed"],
        1,
        std::time::Duration::ZERO,
        b"",
        b"failure",
    );
    magit_lsp::runner::global_log().record(
        std::path::Path::new(&cwd),
        &["warning"],
        0,
        std::time::Duration::ZERO,
        b"",
        b"warning",
    );
    let mut test = TestSession::new(cwd, magit_lsp::config::Profile::Vim);
    test.open_view(
        "process",
        ViewKind::ProcessLog,
        Placement::Main,
        WIDE_VIEWPORT,
    );
    let roles = emitted_roles(test.tree_of("process"));
    assert!(
        roles.contains("warning"),
        "process-log response roles: {roles:?}"
    );
    assert!(
        roles.contains("error"),
        "process-log response roles: {roles:?}"
    );
}

/// One decoded semantic token, in absolute positions.
#[derive(Debug, PartialEq, Eq)]
struct DecodedToken {
    line: u32,
    start: u32,
    length: u32,
    token_type: String,
    modifiers: Vec<String>,
}

/// Expand the flat `[deltaLine, deltaStart, length, type, modifiers]` data.
fn decode(data: &[Value], token_types: &[String], token_modifiers: &[String]) -> Vec<DecodedToken> {
    let numbers: Vec<u32> = data
        .iter()
        .map(|value| value.as_u64().expect("integer token field") as u32)
        .collect();
    assert_eq!(numbers.len() % 5, 0, "data is not groups of five");

    let mut line = 0;
    let mut start = 0;
    let mut tokens = Vec::new();
    for chunk in numbers.as_chunks::<5>().0 {
        line += chunk[0];
        start = if chunk[0] == 0 {
            start + chunk[1]
        } else {
            chunk[1]
        };
        let modifiers = chunk[4];
        tokens.push(DecodedToken {
            line,
            start,
            length: chunk[2],
            token_type: token_types[chunk[3] as usize].clone(),
            modifiers: token_modifiers
                .iter()
                .enumerate()
                .filter(|(index, _)| modifiers & (1 << index) != 0)
                .map(|(_, modifier)| modifier.clone())
                .collect(),
        });
    }
    tokens
}

fn utf16_len(text: &str) -> u32 {
    text.encode_utf16().count() as u32
}

/// The real encoded semantic response for `tree`, decoded for assertions.
fn response_tokens(tree: &Tree) -> Vec<DecodedToken> {
    let encoded = magit_lsp::semantic_tokens::encode(tree);
    let mut line: u32 = 0;
    let mut start: u32 = 0;
    encoded
        .data
        .iter()
        .map(|token| {
            line += token.delta_line;
            start = if token.delta_line == 0 {
                start + token.delta_start
            } else {
                token.delta_start
            };
            DecodedToken {
                line,
                start,
                length: token.length,
                token_type: magit_lsp::semantic_tokens::roles()[token.token_type as usize]
                    .name
                    .to_string(),
                modifiers: magit_lsp::semantic_tokens::TOKEN_MODIFIERS
                    .iter()
                    .enumerate()
                    .filter(|(index, _)| token.token_modifiers_bitset & (1 << index) != 0)
                    .map(|(_, modifier)| (*modifier).to_string())
                    .collect(),
            }
        })
        .collect()
}

/// The advertised legend names, as the decode helpers consume them.
fn legend_names() -> (Vec<String>, Vec<String>) {
    (
        magit_lsp::semantic_tokens::roles()
            .iter()
            .map(|role| role.name.to_string())
            .collect(),
        magit_lsp::semantic_tokens::TOKEN_MODIFIERS
            .iter()
            .map(|name| name.to_string())
            .collect(),
    )
}

/// The decoded response token covering a tree token's rendered span.
fn decoded_for<'a>(tree: &Tree, decoded: &'a [DecodedToken], token: &Token) -> &'a DecodedToken {
    let line = &tree.lines[token.line];
    let start = utf16_len(&line[..token.start]);
    let length = utf16_len(&line[token.start..token.start + token.length]);
    decoded
        .iter()
        .find(|candidate| {
            candidate.line == token.line as u32
                && candidate.start == start
                && candidate.length == length
        })
        .unwrap_or_else(|| panic!("no decoded token for {token:?}"))
}

/// Modifiers on the rendered label span of `label`, found in the real tokens.
fn label_attribute_modifiers(tree: &Tree, decoded: &[DecodedToken], label: &str) -> Vec<String> {
    let index = tree
        .tokens
        .iter()
        .position(|token| {
            let line = &tree.lines[token.line];
            &line[token.start..token.start + token.length] == label
        })
        .unwrap_or_else(|| panic!("no label span for {label}"));
    decoded_for(tree, decoded, &tree.tokens[index])
        .modifiers
        .clone()
}

/// Modifiers on an intact key span ending two columns before its label.
fn key_attribute_modifiers(
    tree: &Tree,
    decoded: &[DecodedToken],
    item_key: &str,
    label: &str,
) -> Vec<String> {
    let label_token = tree
        .tokens
        .iter()
        .find(|token| {
            let line = &tree.lines[token.line];
            &line[token.start..token.start + token.length] == label
        })
        .unwrap_or_else(|| panic!("no label span for {label}"));
    let key_token = tree
        .tokens
        .iter()
        .find(|token| {
            token.line == label_token.line
                && token.start + token.length + 2 == label_token.start
                && &tree.lines[token.line][token.start..token.start + token.length] == item_key
        })
        .unwrap_or_else(|| panic!("no intact key span for {item_key}"));
    decoded_for(tree, decoded, key_token).modifiers.clone()
}

/// The tree's tokens as the client should see them, computed independently.
fn expected_tokens(
    tree: &Tree,
    token_types: &[String],
    token_modifiers: &[String],
) -> Vec<DecodedToken> {
    let mut tokens: Vec<_> = tree.tokens.iter().collect();
    tokens.sort_by_key(|token| (token.line, token.start));
    tokens
        .into_iter()
        .filter_map(|token| {
            let text = tree.lines.get(token.line)?;
            let start = utf16_len(&text[..token.start]);
            let length = utf16_len(&text[token.start..token.start + token.length]);
            let index = token_types
                .iter()
                .position(|candidate| *candidate == token.token_type)?;
            let modifiers = token_modifiers
                .iter()
                .enumerate()
                .filter(|(_, modifier)| token.modifiers.contains(modifier))
                .map(|(_, modifier)| modifier.clone())
                .collect();
            Some(DecodedToken {
                line: token.line as u32,
                start,
                length,
                token_type: token_types[index].clone(),
                modifiers,
            })
        })
        .collect()
}

fn strings(value: &Value, key: &str) -> Vec<String> {
    value[key]
        .as_array()
        .unwrap_or_else(|| panic!("{key} is not an array: {value}"))
        .iter()
        .map(|entry| entry.as_str().expect("legend entry").to_string())
        .collect()
}

/// A repo with a unicode tracked file (unstaged change) and a unicode staged
/// file, so tokens cover both sections and both modifier states.
fn unicode_fixture() -> (RepoFixture, magit_lsp::git::GitRepo) {
    let (fixture, repo) = RepoFixture::new()
        .commit("init", [("üñï.txt", TEN_LINES), ("deleted.txt", "gone\n")])
        .staged_file("staged ünï.txt", "a\nb\n")
        .modify("üñï.txt", standard_changes())
        .build();
    fixture.git(&["rm", "deleted.txt"]);
    (fixture, repo)
}

#[test]
fn capabilities_advertise_the_legend_and_full_tokens() {
    magit_lsp_test_support::cargo_server_binary!();
    let mut server = TestServer::spawn(&[(magit_lsp::logging::LEVEL_ENV, "warn")]);
    let initialize = server.initialize(json!({}));
    let provider = &initialize["result"]["capabilities"]["semanticTokensProvider"];
    assert_eq!(provider["full"], json!(true), "{provider}");
    let token_types = strings(&provider["legend"], "tokenTypes");
    for expected in [
        "heading",
        "muted",
        "added",
        "removed",
        "changed",
        "path",
        "identifier",
        "ref",
        "key",
        "warning",
        "error",
    ] {
        assert!(
            token_types.iter().any(|candidate| candidate == expected),
            "legend is missing {expected}: {token_types:?}"
        );
    }
    assert_eq!(
        strings(&provider["legend"], "tokenModifiers"),
        vec![
            "staged".to_string(),
            "selected".to_string(),
            "planned".to_string(),
            "disabled".to_string(),
            "bold".to_string()
        ]
    );
    server.send(json!({"jsonrpc":"2.0","id":99,"method":"shutdown","params":null}));
    server.response_with_id(99);
    server.send(json!({"jsonrpc":"2.0","method":"exit","params":null}));
    assert!(server.finish(Duration::from_secs(10)).success());
}

#[test]
fn semantic_tokens_decode_back_to_the_tree_tokens() {
    magit_lsp_test_support::cargo_server_binary!();
    let (tmp, repo) = unicode_fixture();
    let mut server = TestServer::spawn(&[(magit_lsp::logging::LEVEL_ENV, "warn")]);
    let initialize = server.initialize(json!({}));
    let legend = &initialize["result"]["capabilities"]["semanticTokensProvider"]["legend"];
    let token_types = strings(legend, "tokenTypes");
    let token_modifiers = strings(legend, "tokenModifiers");

    server.send(json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "view/open",
        "params": {
            "kind": "status",
            "args": {"repo_path": tmp.path().to_string_lossy()},
            "viewport": {"cols": 80, "rows": 24},
        },
    }));
    let opened = server.response_with_id(2);
    let view_id = opened["result"]["id"]
        .as_str()
        .expect("view id")
        .to_string();
    let uri = opened["result"]["uri"]
        .as_str()
        .expect("view uri")
        .to_string();

    // This client negotiates no presentation and may receive no pushed renders,
    // so poll the server-owned render until the status acquisition installs its
    // contents (the same readiness pattern as tests/plain_harness.rs).
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let mut resync_id = 4;
    loop {
        assert!(
            std::time::Instant::now() < deadline,
            "status view {view_id} did not publish acquired contents"
        );
        server.send(json!({
            "jsonrpc": "2.0",
            "id": resync_id,
            "method": "view/resync",
            "params": {"viewId": view_id},
        }));
        let resync = server.response_with_id(resync_id);
        let lines = resync["result"]["text"]
            .as_array()
            .unwrap_or_else(|| panic!("full status resync: {resync}"));
        resync["result"]["version"].as_u64().expect("view version");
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

    // The acquired status opens with its sections closed; open them so the
    // token stream covers the full tree built below.
    server.send(json!({"jsonrpc":"2.0","id":1000,"method":"view/invoke",
        "params":{"viewId":view_id,"command":"common.show-all"}}));
    let opened_all = server.response_with_id(1000);
    assert!(opened_all["error"].is_null(), "{opened_all}");

    server.send(json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "textDocument/semanticTokens/full",
        "params": {"textDocument": {"uri": uri}},
    }));
    let response = server.response_with_id(3);
    let data = response["result"]["data"]
        .as_array()
        .unwrap_or_else(|| panic!("no token data: {response}"));
    let decoded = decode(data, &token_types, &token_modifiers);
    let emitted: std::collections::HashSet<_> = decoded
        .iter()
        .map(|token| token.token_type.as_str())
        .collect();
    for role in ["heading", "muted", "added", "removed", "changed", "path"] {
        assert!(
            emitted.contains(role),
            "fixture response did not emit {role}: {decoded:?}"
        );
    }

    let tree = status_view::build(&repo.status().expect("status"));
    // The server render prepends the key-hint line with its `muted` span, so
    // every build-tree token sits one line below the hint-less builder.
    let hint = decoded.first().expect("the hint line carries a span");
    assert_eq!(hint.line, 0, "the hint span anchors the document");
    assert_eq!((hint.start, hint.token_type.as_str()), (0, "muted"));
    assert!(hint.length > 0, "the hint span covers rendered text");
    let expected: Vec<DecodedToken> = expected_tokens(&tree, &token_types, &token_modifiers)
        .into_iter()
        .map(|token| DecodedToken {
            line: token.line + 1,
            ..token
        })
        .collect();
    assert_eq!(&decoded[1..], expected.as_slice());

    // A unicode path is longer in bytes than in UTF-16 code units, so the
    // decoded length proves the conversion happened.
    let path_line = tree
        .lines
        .iter()
        .position(|line| line == "  M üñï.txt")
        .expect("unstaged unicode path line");
    let path = decoded
        .iter()
        .find(|token| token.line == path_line as u32 + 1 && token.token_type == "path")
        .expect("file path token");
    assert_eq!(path.start, 4);
    assert_eq!(path.length, utf16_len("üñï.txt"));
    assert!(
        path.length < "üñï.txt".len() as u32,
        "the path must be measured in UTF-16 code units"
    );

    let staged = decoded
        .iter()
        .find(|token| token.token_type == "added")
        .expect("staged status token");
    assert_eq!(staged.modifiers, vec!["staged".to_string()]);

    // LSP requires sorted, non-overlapping tokens.
    for pair in decoded.windows(2) {
        let (previous, next) = (&pair[0], &pair[1]);
        assert!(
            previous.line < next.line
                || (previous.line == next.line && previous.start + previous.length <= next.start),
            "tokens overlap or are out of order: {previous:?} then {next:?}"
        );
    }

    server.send(json!({"jsonrpc":"2.0","id":99,"method":"shutdown","params":null}));
    server.response_with_id(99);
    server.send(json!({"jsonrpc":"2.0","method":"exit","params":null}));
    assert!(server.finish(Duration::from_secs(10)).success());
}

/// A1: the server-rendered hint line and each Head/Merge/Push header line carry
/// canonical semantic roles. A2: hunk headers stay `muted`, `+`/`-` lines stay
/// `added`/`removed`, and context lines stay untokenized.
#[test]
fn status_hint_and_header_lines_emit_canonical_roles() {
    let (fixture, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .commit("second", [("g.txt", TEN_LINES)])
        .modify_standard()
        .build();
    fixture.git(&["branch", "other", "HEAD~1"]);
    fixture.git(&["branch", "--set-upstream-to=other", "main"]);
    fixture.git(&["remote", "add", "fork", "."]);
    fixture.git(&["fetch", "fork"]);
    fixture.git(&["config", "branch.main.pushRemote", "fork"]);

    let mut view = StatusView::open_repo(repo).expect("status view");
    let tree = view.render(&Ctx {
        viewport: Viewport::default(),
        pending: &[],
    });
    let roles: std::collections::HashSet<&str> = magit_lsp::semantic_tokens::roles()
        .iter()
        .map(|role| role.name)
        .collect();

    // The hint line and each rendered header line are tiled end to end with
    // tokens whose roles exist in the canonical table.
    let hint = tree.lines[0].len();
    assert!(hint > 0, "the fixture render carries a hint line");
    assert_line_covered(&tree, 0, &roles);
    assert_eq!(line_roles(&tree, 0), vec!["muted"], "hint line role");
    for prefix in ["Head: ", "Merge: ", "Push: "] {
        let line = tree
            .lines
            .iter()
            .position(|line| line.starts_with(prefix))
            .unwrap_or_else(|| panic!("missing {prefix} line: {:?}", tree.lines));
        assert_line_covered(&tree, line, &roles);
        assert_eq!(
            line_roles(&tree, line),
            vec!["heading", "muted"],
            "{prefix} line roles"
        );
    }

    // A2: the existing hunk formatting is unchanged.
    let hunk = tree
        .lines
        .iter()
        .position(|line| line.starts_with("    @@"))
        .expect("hunk header");
    assert_line_covered(&tree, hunk, &roles);
    assert_eq!(line_roles(&tree, hunk), vec!["muted"], "hunk header role");
    let added = tree
        .lines
        .iter()
        .position(|line| line.starts_with("    +"))
        .expect("added line");
    assert_line_covered(&tree, added, &roles);
    assert_eq!(line_roles(&tree, added), vec!["added"], "added line role");
    let removed = tree
        .lines
        .iter()
        .position(|line| line.starts_with("    -"))
        .expect("removed line");
    assert_line_covered(&tree, removed, &roles);
    assert_eq!(
        line_roles(&tree, removed),
        vec!["removed"],
        "removed line role"
    );

    // A context line keeps no token at all.
    let context = tree
        .line_nodes
        .iter()
        .position(|line| line.kind == NodeKind::Line && line.marker == Some(' '))
        .expect("context line");
    assert!(
        tree.tokens.iter().all(|token| token.line != context),
        "context lines stay untokenized: {:?}",
        tree.lines[context]
    );
}

/// Assert one line is fully tiled by non-overlapping canonical-role tokens.
fn assert_line_covered(tree: &Tree, line: usize, roles: &std::collections::HashSet<&str>) {
    let mut tokens: Vec<&Token> = tree
        .tokens
        .iter()
        .filter(|token| token.line == line)
        .collect();
    tokens.sort_by_key(|token| token.start);
    let mut end = 0;
    for token in tokens {
        assert!(
            roles.contains(token.token_type.as_str()),
            "line {line} uses a non-canonical role {}: {:?}",
            token.token_type,
            tree.lines[line]
        );
        assert_eq!(
            token.start, end,
            "line {line} has a token gap or overlap: {:?}",
            tree.lines[line]
        );
        end = token.start + token.length;
    }
    assert_eq!(
        end,
        tree.lines[line].len(),
        "line {line} is not fully covered: {:?}",
        tree.lines[line]
    );
}

/// The distinct roles used on `line`, sorted.
fn line_roles(tree: &Tree, line: usize) -> Vec<&str> {
    let mut roles: Vec<&str> = tree
        .tokens
        .iter()
        .filter(|token| token.line == line)
        .map(|token| token.token_type.as_str())
        .collect();
    roles.sort_unstable();
    roles.dedup();
    roles
}

#[test]
fn status_view_publishes_line_tints_for_added_and_removed_lines() {
    magit_lsp_test_support::cargo_server_binary!();
    let (tmp, repo) = RepoFixture::new()
        .commit("tint fixture", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    let mut server = TestServer::spawn(&[(magit_lsp::logging::LEVEL_ENV, "warn")]);
    server.initialize(json!({}));

    server.send(json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "view/open",
        "params": {
            "kind": "status",
            "args": {"repo_path": tmp.path().to_string_lossy()},
            "viewport": {"cols": 80, "rows": 24},
        },
    }));
    let opened = server.response_with_id(2);
    let view_id = opened["result"]["id"]
        .as_str()
        .expect("view id")
        .to_string();
    let uri = opened["result"]["uri"]
        .as_str()
        .expect("view uri")
        .to_string();

    // Poll the server-owned render until the status acquisition installs its
    // contents (the same readiness pattern the token test above uses).
    let deadline = std::time::Instant::now() + Duration::from_secs(15);
    let mut resync_id = 4;
    loop {
        assert!(
            std::time::Instant::now() < deadline,
            "status view {view_id} did not publish acquired contents"
        );
        server.send(json!({
            "jsonrpc": "2.0",
            "id": resync_id,
            "method": "view/resync",
            "params": {"viewId": view_id},
        }));
        let resync = server.response_with_id(resync_id);
        let lines = resync["result"]["text"]
            .as_array()
            .unwrap_or_else(|| panic!("full status resync: {resync}"));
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

    // The acquired status opens with its sections closed; expand them so the
    // published tree carries the hunk lines.
    server.send(json!({"jsonrpc":"2.0","id":1000,"method":"view/invoke",
        "params":{"viewId":view_id,"command":"common.show-all"}}));
    let opened_all = server.response_with_id(1000);
    assert!(opened_all["error"].is_null(), "{opened_all}");

    server.send(json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "magit/lineTints",
        "params": {"textDocument": {"uri": uri}},
    }));
    let response = server.response_with_id(3);
    let tints = response["result"]
        .as_array()
        .unwrap_or_else(|| panic!("no tint entries: {response}"));

    // Expected lines come from the canonical status tree's diff markers, never
    // from the rendered text; the server render prepends the key-hint line, so
    // every hunk line sits one below the hint-less tree builder.
    let tree = status_view::build(&repo.status().expect("status"));
    let expected: Vec<(u64, &str)> = tree
        .line_nodes
        .iter()
        .enumerate()
        .filter_map(|(line, node)| match node.marker {
            Some('+') => Some((line as u64 + 1, "added")),
            Some('-') => Some((line as u64 + 1, "removed")),
            _ => None,
        })
        .collect();
    assert!(
        expected.iter().any(|(_, kind)| *kind == "added")
            && expected.iter().any(|(_, kind)| *kind == "removed"),
        "fixture must render both added and removed lines: {expected:?}"
    );
    let actual: Vec<(u64, &str)> = tints
        .iter()
        .map(|tint| {
            (
                tint["line"].as_u64().expect("tint line"),
                tint["kind"].as_str().expect("tint kind"),
            )
        })
        .collect();
    assert_eq!(
        actual, expected,
        "tints must cover exactly the added and removed lines, with no context or header line"
    );
}

#[test]
fn an_unknown_uri_returns_no_tokens() {
    magit_lsp_test_support::cargo_server_binary!();
    let mut server = TestServer::spawn(&[(magit_lsp::logging::LEVEL_ENV, "warn")]);
    server.initialize(json!({}));
    server.send(json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "textDocument/semanticTokens/full",
        "params": {"textDocument": {"uri": "file:///nope/status"}},
    }));
    let response = server.response_with_id(2);
    assert_eq!(response["result"], serde_json::Value::Null, "{response}");
    server.send(json!({"jsonrpc":"2.0","id":99,"method":"shutdown","params":null}));
    server.response_with_id(99);
    server.send(json!({"jsonrpc":"2.0","method":"exit","params":null}));
    assert!(server.finish(Duration::from_secs(10)).success());
}
