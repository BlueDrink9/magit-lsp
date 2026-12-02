use magit_lsp_test_support as common;

use magit_lsp::git::GitLogOptions;
use magit_lsp::log_view::{CommitSelection, LogView};
use magit_lsp::view::View;
use magit_lsp::{semantic_tokens, tree::Tree};

#[test]
fn log_backend_returns_structured_commit_rows() {
    let (_fixture, repo) = common::RepoFixture::new()
        .commit("first commit", [("first.txt", "first\n")])
        .commit("second commit", [("second.txt", "second\n")])
        .build();
    let page = repo
        .log(&GitLogOptions {
            page_size: 2,
            graph: true,
            decorate: true,
            ..Default::default()
        })
        .expect("log");
    assert!(!page.commits.is_empty());
    assert!(page.commits.iter().all(|commit| commit.oid.len() >= 40));
    assert!(page
        .rows
        .iter()
        .any(|row| matches!(row, magit_lsp::git::GitLogRow::Commit(_))));
}

#[test]
fn log_scope_selection_marks_and_nodes_are_consistent() {
    let (fixture, _) = common::RepoFixture::new()
        .commit("first commit", [("first.txt", "first\n")])
        .commit("second commit", [("second.txt", "second\n")])
        .commit("third commit", [("third.txt", "third\n")])
        .build();
    let path = fixture.path().to_path_buf();
    let mut ordinary = LogView::new(
        path.clone(),
        GitLogOptions {
            page_size: 3,
            graph: true,
            ..Default::default()
        },
        None,
    )
    .unwrap();
    assert_eq!(ordinary.scope().as_str(), "log");
    let ids: Vec<_> = ordinary.commits().map(str::to_owned).collect();
    assert_eq!(ids.len(), 3, "fixture supplies the commits the test marks");
    assert!(!ordinary.toggle_mark(&ids[0]));

    let mut selected = LogView::new(
        path,
        GitLogOptions {
            page_size: 3,
            graph: true,
            ..Default::default()
        },
        Some(CommitSelection {
            purpose: "choose".into(),
            multi: true,
            prompt: "Select".into(),
            allow_free_text: false,
        }),
    )
    .unwrap();
    assert_eq!(selected.scope().as_str(), "log.select");
    assert!(selected.toggle_mark(&ids[0]));
    assert!(selected.toggle_mark(&ids[1]));
    let tree = selected.render(&magit_lsp::view::Ctx {
        viewport: Default::default(),
        pending: &[],
    });
    assert!(tree
        .line_nodes
        .iter()
        .all(|line| tree.nodes.iter().any(|node| node.id == line.node)));
    assert_eq!(
        selected.selected_commits(None),
        vec![ids[0].clone(), ids[1].clone()]
    );
}

#[test]
fn revision_detail_returns_full_message_parents_and_file_diffs() {
    let (_fixture, repo) = common::RepoFixture::new()
        .commit("fixture base", [("base.txt", "base\n")])
        .commit(
            "revision subject\n\nrevision body line",
            [("base.txt", "base\nchanged\n"), ("new file.txt", "new\n")],
        )
        .build();
    let oid = repo.resolve_commit("HEAD").expect("resolve HEAD");
    let parent = repo.resolve_commit("HEAD^").expect("resolve parent");
    let detail = repo.revision_detail(&oid).expect("revision detail");
    assert_eq!(detail.oid, oid);
    assert_eq!(detail.parents, vec![parent]);
    assert_eq!(
        detail.message.trim_end_matches('\n'),
        "revision subject\n\nrevision body line",
        "the full message body, not the log subject"
    );
    assert!(!detail.author.is_empty());
    assert!(!detail.date.is_empty());
    let paths: Vec<&str> = detail.files.iter().map(|file| file.path.as_str()).collect();
    assert_eq!(paths, vec!["base.txt", "new file.txt"]);
}

#[test]
fn revision_diff_round_trips_through_patch_structures() {
    let (_fixture, repo) = common::RepoFixture::new()
        .commit("base", [("f.txt", "alpha\nbeta\n")])
        .commit("update", [("f.txt", "alpha\ngamma\n")])
        .build();
    let oid = repo.resolve_commit("HEAD").expect("resolve HEAD");
    let detail = repo.revision_detail(&oid).expect("revision detail");
    assert_eq!(detail.files.len(), 1);
    let file = &detail.files[0];
    assert_eq!(file.path, "f.txt");
    assert_eq!(file.hunks.len(), 1);
    let hunk = &file.hunks[0];
    let lines: Vec<(char, &str)> = hunk
        .lines
        .iter()
        .map(|line| (line.marker, line.text.as_str()))
        .collect();
    assert_eq!(
        lines,
        vec![(' ', "alpha"), ('-', "beta"), ('+', "gamma")],
        "hunk lines come from the fixture change, not raw diff text"
    );
    assert!(!hunk.id.is_empty(), "patch identity is computed");
    let reparsed = magit_lsp::patch::parse_unified_diff(&magit_lsp::patch::full_hunk_patch(hunk));
    assert_eq!(reparsed.len(), 1);
    assert_eq!(reparsed[0].lines, hunk.lines);
    assert_eq!(reparsed[0].id, hunk.id);
}

#[test]
fn revision_data_cache_serves_each_loaded_revision() {
    let (_fixture, repo) = common::RepoFixture::new()
        .commit("base", [("a.txt", "a\n")])
        .commit("tip", [("b.txt", "b\n")])
        .build();
    let base = repo.resolve_commit("HEAD^").expect("resolve base");
    let tip = repo.resolve_commit("HEAD").expect("resolve tip");
    let mut cache = magit_lsp::revision_data::RevisionDataCache::new(repo);
    assert!(cache.data().is_none());
    assert_eq!(cache.load(&tip).expect("load tip").oid, tip);
    assert_eq!(cache.load(&tip).expect("cached tip").message.trim(), "tip");
    assert_eq!(cache.load(&base).expect("load base").oid, base);
}

#[test]
fn log_view_history_comes_from_the_fixture_not_the_checkout() {
    let (fixture, _) = common::RepoFixture::new()
        .commit("fixture base", [("base.txt", "base\n")])
        .commit("fixture tip", [("tip.txt", "tip\n")])
        .build();
    let expected: Vec<String> = fixture
        .git(&["rev-list", "HEAD"])
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(expected.len(), 2, "fixture has exactly its own history");

    let view = LogView::new(
        fixture.path().to_path_buf(),
        GitLogOptions {
            page_size: 10,
            ..Default::default()
        },
        None,
    )
    .unwrap();
    let actual: Vec<String> = view.commits().map(str::to_owned).collect();
    assert_eq!(actual, expected);
}

#[test]
fn log_token_ranges_are_byte_correct_and_encode_unicode_metadata() {
    let (fixture, _) = common::RepoFixture::new()
        .commit("subject 😀 repeated Élodie", [("file", "content")])
        .build();
    fixture.git(&[
        "commit",
        "--amend",
        "-q",
        "--no-edit",
        "--author",
        "Élodie <elodie@example.com>",
    ]);
    fixture.git(&["tag", "référence"]);

    for multi in [false, true] {
        let mut view = LogView::new(
            fixture.path().to_path_buf(),
            GitLogOptions {
                page_size: 1,
                graph: true,
                decorate: true,
                ..Default::default()
            },
            multi.then(|| CommitSelection {
                purpose: "choose".into(),
                multi: true,
                prompt: "Select".into(),
                allow_free_text: false,
            }),
        )
        .unwrap();
        if multi {
            let oid = view.commits().next().unwrap().to_owned();
            assert!(view.toggle_mark(&oid));
        }
        let tree = view.render(&magit_lsp::view::Ctx {
            viewport: Default::default(),
            pending: &[],
        });
        assert_log_tokens(&tree);
    }
}

#[test]
fn log_header_carries_a_heading_token_for_plain_and_purpose_headers() {
    let (fixture, _) = common::RepoFixture::new()
        .commit("header fixture", [("file", "content\n")])
        .build();
    let cases = [
        (None, "Log".to_string()),
        (
            Some(CommitSelection {
                purpose: "choose".into(),
                multi: false,
                prompt: "Select".into(),
                allow_free_text: false,
            }),
            "Log — choose".to_string(),
        ),
    ];
    for (selection, expected) in cases {
        let mut view = LogView::new(
            fixture.path().to_path_buf(),
            GitLogOptions {
                page_size: 10,
                ..Default::default()
            },
            selection,
        )
        .unwrap();
        let tree = view.render(&magit_lsp::view::Ctx {
            viewport: Default::default(),
            pending: &[],
        });
        assert_eq!(tree.lines[0], expected);
        let heading = tree
            .tokens
            .iter()
            .find(|token| token.line == 0 && token.token_type == "heading")
            .unwrap_or_else(|| panic!("log header heading span for {expected:?}"));
        assert_eq!(
            (heading.start, heading.length),
            (0, expected.len()),
            "heading span must cover the title: {expected:?}"
        );
        assert_eq!(
            &tree.lines[0][heading.start..heading.start + heading.length],
            expected
        );
    }
}

#[test]
fn marked_log_rows_carry_selected_modifier_and_unmarked_rows_do_not() {
    let (fixture, _) = common::RepoFixture::new()
        .commit("first marked candidate", [("a.txt", "a\n")])
        .commit("second unmarked candidate", [("b.txt", "b\n")])
        .build();
    let mut view = LogView::new(
        fixture.path().to_path_buf(),
        GitLogOptions {
            page_size: 10,
            graph: true,
            decorate: true,
            ..Default::default()
        },
        Some(CommitSelection {
            purpose: "choose".into(),
            multi: true,
            prompt: "Select".into(),
            allow_free_text: false,
        }),
    )
    .unwrap();
    let ids: Vec<String> = view.commits().map(str::to_owned).collect();
    assert_eq!(
        ids.len(),
        2,
        "fixture supplies a marked and an unmarked row"
    );
    assert!(view.toggle_mark(&ids[0]), "mark the first commit row");
    let tree = view.render(&magit_lsp::view::Ctx {
        viewport: Default::default(),
        pending: &[],
    });

    let is_selected = |token: &magit_lsp::tree::Token| {
        token
            .modifiers
            .iter()
            .any(|modifier| modifier == "selected")
    };
    for (oid, marked) in [(&ids[0], true), (&ids[1], false)] {
        let line = tree
            .lines
            .iter()
            .position(|line| line.contains(&oid[..8]))
            .unwrap_or_else(|| panic!("rendered line for {}", &oid[..8]));
        let row: Vec<_> = tree
            .tokens
            .iter()
            .filter(|token| token.line == line)
            .collect();
        assert!(!row.is_empty(), "commit row carries spans");
        if marked {
            assert!(
                row.iter().all(|token| is_selected(token)),
                "every span of a marked row is selected: {row:?}"
            );
            // The hash span itself keeps its exact rendered offset.
            let hash_start = tree.lines[line].find(&oid[..8]).unwrap();
            let hash = row
                .iter()
                .find(|token| token.token_type == "identifier")
                .expect("has identifier span");
            assert_eq!((hash.start, hash.length), (hash_start, 8));
        } else {
            assert!(
                row.iter().all(|token| !is_selected(token)),
                "an unmarked row is not selected: {row:?}"
            );
        }
    }

    // The selected modifier must survive encoding at the same positions.
    let decoded = decode_tokens(&tree);
    let marked_line = tree
        .lines
        .iter()
        .position(|line| line.contains(&ids[0][..8]))
        .unwrap();
    let hash = tree
        .tokens
        .iter()
        .find(|token| token.line == marked_line && token.token_type == "identifier")
        .expect("marked hash span");
    let text = &tree.lines[marked_line];
    let start = text[..hash.start].encode_utf16().count() as u32;
    let length = text[hash.start..hash.start + hash.length]
        .encode_utf16()
        .count() as u32;
    let identifier = semantic_tokens::roles()
        .iter()
        .position(|role| role.name == "identifier")
        .unwrap() as u32;
    let selected_bit = 1 << 1;
    assert!(
        decoded.iter().any(|token| token.line == marked_line as u32
            && token.start == start
            && token.length == length
            && token.token_type == identifier
            && token.modifiers & selected_bit != 0),
        "encoded response drops the selected modifier at {start}:{length}: {decoded:?}"
    );
}

/// One decoded semantic token, in absolute positions.
struct DecodedLogToken {
    line: u32,
    start: u32,
    length: u32,
    token_type: u32,
    modifiers: u32,
}

impl std::fmt::Debug for DecodedLogToken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecodedLogToken")
            .field("line", &self.line)
            .field("start", &self.start)
            .field("length", &self.length)
            .field("token_type", &self.token_type)
            .field("modifiers", &self.modifiers)
            .finish()
    }
}

/// Expand the flat delta-encoded semantic data back to absolute positions.
fn decode_tokens(tree: &Tree) -> Vec<DecodedLogToken> {
    let mut line: u32 = 0;
    let mut start: u32 = 0;
    semantic_tokens::encode_lines(&tree.lines, &tree.tokens)
        .into_iter()
        .map(|token| {
            line += token.delta_line;
            start = if token.delta_line == 0 {
                start + token.delta_start
            } else {
                token.delta_start
            };
            DecodedLogToken {
                line,
                start,
                length: token.length,
                token_type: token.token_type,
                modifiers: token.token_modifiers_bitset,
            }
        })
        .collect()
}

fn assert_log_tokens(tree: &Tree) {
    let line = tree
        .lines
        .iter()
        .position(|line| line.contains("subject 😀 repeated Élodie"))
        .unwrap();
    let text = &tree.lines[line];
    let ref_token = tree
        .tokens
        .iter()
        .find(|token| token.line == line && token.token_type == "ref")
        .unwrap();
    let ref_start = text.find("référence").unwrap();
    assert!(text[..ref_start].ends_with(" "));
    let expected = [
        (
            "identifier",
            tree.tokens
                .iter()
                .find(|token| token.line == line && token.token_type == "identifier")
                .unwrap()
                .start,
            8,
        ),
        ("ref", ref_token.start, ref_token.length),
        (
            "muted",
            text.find("Élodie <elodie@example.com>").unwrap(),
            "Élodie <elodie@example.com>".len(),
        ),
    ];
    for (kind, start, length) in expected {
        assert!(
            tree.tokens.iter().any(|token| token.line == line
                && token.token_type == kind
                && token.start == start
                && token.length == length),
            "missing exact {kind} range: {:?}",
            tree.tokens
        );
        let selected = text.get(start..start + length).unwrap();
        match kind {
            "identifier" => assert_eq!(selected.len(), 8),
            "ref" => assert!(selected.starts_with(" (") && selected.contains("référence")),
            _ => assert_eq!(selected, "Élodie <elodie@example.com>"),
        }
    }
    let muted_fields: Vec<_> = tree
        .tokens
        .iter()
        .filter(|token| token.line == line && token.token_type == "muted")
        .map(|token| text.get(token.start..token.start + token.length).unwrap())
        .collect();
    assert!(muted_fields.contains(&"Élodie <elodie@example.com>"));
    assert!(muted_fields.contains(&text.rsplit("  ").next().unwrap()));

    // Map copies to a canonical role type while exercising the encoder's real
    // offset conversion.
    let encoder_tokens: Vec<_> = tree
        .tokens
        .iter()
        .filter(|token| token.line == line)
        .cloned()
        .map(|mut token| {
            token.token_type = "path".into();
            token
        })
        .collect();
    let encoded = semantic_tokens::encode_lines(&tree.lines, &encoder_tokens);
    let mut start16 = 0;
    let mut decoded = Vec::new();
    for token in encoded {
        start16 = if token.delta_line == 0 {
            start16 + token.delta_start
        } else {
            token.delta_start
        };
        decoded.push((token.token_type as usize, start16, token.length));
    }
    for token in &encoder_tokens {
        let expected_start = text[..token.start].encode_utf16().count() as u32;
        let expected_len = text[token.start..token.start + token.length]
            .encode_utf16()
            .count() as u32;
        let index = semantic_tokens::roles()
            .iter()
            .position(|role| role.name == token.token_type)
            .unwrap();
        assert!(
            decoded.contains(&(index, expected_start, expected_len)),
            "encoded token differs for {}",
            token.token_type
        );
    }
}
