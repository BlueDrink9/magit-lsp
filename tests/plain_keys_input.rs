use magit_lsp::docstore::{Change, Encoding};
use magit_lsp::presentation::keys::{
    classify, derive_edit, inclusive_lines, key_name, text_hash, Outcome, State,
};

fn change(start: (u32, u32), end: (u32, u32), text: &str) -> Change {
    Change {
        start: Some(start),
        end: Some(end),
        text: text.into(),
    }
}

#[test]
fn derives_ordered_encoded_edits_and_server_echo_hashes() {
    let edits = [change((0, 1), (0, 1), "x"), change((0, 2), (0, 2), "y")];
    let e = derive_edit("ab", 1, 2, &edits, Encoding::Utf8);
    assert_eq!(e.resulting_hash, text_hash("axyb"));
    let utf = derive_edit(
        "😀\r\nz",
        4,
        5,
        &[change((0, 2), (0, 2), "x")],
        Encoding::Utf16,
    );
    assert_eq!(utf.resulting_hash, text_hash("😀x\r\nz"));
    let crlf = derive_edit(
        "a\r\nb",
        1,
        2,
        &[change((0, 1), (0, 1), "!")],
        Encoding::Utf8,
    );
    assert_eq!(crlf.resulting_hash, text_hash("a!\r\nb"));
}

#[test]
fn classifies_supported_patterns_and_requires_related_pair() {
    let mut state = State::Ready;
    let ins = derive_edit("ab", 1, 2, &[change((0, 1), (0, 1), "x")], Encoding::Utf16);
    assert_eq!(
        classify(&mut state, ins, 0, 250),
        Outcome::Accept("x".into())
    );
    let del = derive_edit("abcd", 1, 2, &[change((0, 1), (0, 3), "")], Encoding::Utf16);
    assert_eq!(classify(&mut state, del, 10, 250), Outcome::Wait);
    let pair = derive_edit("ad", 2, 3, &[change((0, 1), (0, 1), "+")], Encoding::Utf16);
    assert_eq!(
        classify(&mut state, pair, 20, 250),
        Outcome::Accept("Plus".into())
    );
    let del = derive_edit("abc", 3, 4, &[change((0, 1), (0, 2), "")], Encoding::Utf16);
    assert_eq!(classify(&mut state, del, 10, 250), Outcome::Wait);
    assert!(matches!(
        classify(
            &mut state,
            derive_edit("zz", 4, 5, &[change((0, 1), (0, 1), "z")], Encoding::Utf16),
            20,
            250
        ),
        Outcome::Reject { repair: true }
    ));
    let del = derive_edit("abc", 5, 6, &[change((0, 1), (0, 2), "")], Encoding::Utf16);
    assert_eq!(classify(&mut state, del, 10, 250), Outcome::Wait);
    assert!(matches!(
        classify(
            &mut state,
            derive_edit("ac", 6, 7, &[change((0, 1), (0, 1), "z")], Encoding::Utf16),
            261,
            250
        ),
        Outcome::Reject { repair: true }
    ));
    // A ranged replacement is judged by its submitted payload, never by a
    // whole-document delta whose common prefix/suffix trims overlapping text.
    let overlap = derive_edit(" a", 1, 2, &[change((0, 0), (0, 1), "s ")], Encoding::Utf8);
    assert_eq!(overlap.inserted, "s ");
    let mut replaced = State::Ready;
    assert_eq!(
        classify(&mut replaced, overlap, 0, 250),
        Outcome::Reject { repair: true }
    );
    let single = derive_edit(" a", 2, 3, &[change((0, 0), (0, 1), "s")], Encoding::Utf8);
    assert_eq!(single.inserted, "s");
    assert_eq!(
        classify(&mut replaced, single, 0, 250),
        Outcome::Accept("s".into())
    );
}

#[test]
fn rejects_non_keys_and_maps_lines() {
    for text in ["\n", "\t", "paste"] {
        let mut s = State::Ready;
        let e = derive_edit("a", 1, 2, &[change((0, 1), (0, 1), text)], Encoding::Utf16);
        assert!(matches!(
            classify(&mut s, e, 0, 250),
            Outcome::Reject { repair: true }
        ));
    }
    let mut s = State::Ready;
    let empty = derive_edit("a", 1, 2, &[change((0, 1), (0, 1), "")], Encoding::Utf16);
    assert_eq!(
        classify(&mut s, empty, 0, 250),
        Outcome::Reject { repair: true }
    );
    let mut header = derive_edit("a", 1, 2, &[change((0, 0), (0, 0), "x")], Encoding::Utf16);
    header.header = true;
    assert_eq!(
        classify(&mut s, header, 0, 250),
        Outcome::Reject { repair: true }
    );
    let newline = derive_edit("a\nb", 1, 2, &[change((0, 1), (1, 0), "")], Encoding::Utf16);
    assert_eq!(classify(&mut s, newline, 0, 250), Outcome::Wait);
    assert_eq!(key_name(' '), Some("Space".into()));
    assert_eq!(key_name('+'), Some("Plus".into()));
    assert_eq!(inclusive_lines(2, 4, 0), (2, 3));
}

#[test]
fn paired_deletion_expires_at_timeout_boundary() {
    let mut state = State::Ready;
    let deletion = derive_edit("ab", 1, 2, &[change((0, 0), (0, 1), "")], Encoding::Utf16);
    assert_eq!(classify(&mut state, deletion, 0, 250), Outcome::Wait);
    let insertion = derive_edit("b", 2, 3, &[change((0, 0), (0, 0), "x")], Encoding::Utf16);
    assert_eq!(
        classify(&mut state, insertion, 250, 250),
        Outcome::Reject { repair: true }
    );
}

#[test]
fn t034_profiles_have_direct_outcomes() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/lsp_traces/plain_keys");
    for name in [
        "selection-replace-pair",
        "selection-replace-single",
        "batched-changes",
        "undo-after-repair",
        "rangeless-full-text",
        "paste-multichar",
    ] {
        let fixture = std::fs::read_to_string(root.join(format!("{name}.jsonl"))).unwrap();
        let mut state = State::Ready;
        let mut text = if name == "batched-changes" {
            String::new()
        } else {
            "abcd".to_owned()
        };
        let mut outcomes = Vec::new();
        let mut version = 1;
        for line in fixture.lines() {
            let json: serde_json::Value = serde_json::from_str(line).unwrap();
            let params = &json["params"];
            let after = params["textDocument"]["version"].as_i64().unwrap() as i32;
            let mut changes = Vec::new();
            for item in params["contentChanges"].as_array().unwrap() {
                let text_insert = item["text"].as_str().unwrap().to_owned();
                let range = &item["range"];
                let (start, end) = if range.is_object() {
                    let s = &range["start"];
                    let e = &range["end"];
                    (
                        Some((
                            s["line"].as_u64().unwrap() as u32,
                            s["character"].as_u64().unwrap() as u32,
                        )),
                        Some((
                            e["line"].as_u64().unwrap() as u32,
                            e["character"].as_u64().unwrap() as u32,
                        )),
                    )
                } else {
                    (None, None)
                };
                changes.push(Change {
                    start,
                    end,
                    text: text_insert,
                });
            }
            let edit = derive_edit(&text, version, after, &changes, Encoding::Utf16);
            outcomes.push(classify(&mut state, edit, version as u64, 250));
            // Replay the fixture's changes independently to supply the next pre-snapshot.
            for c in &changes {
                if let (Some(s), Some(e)) = (c.start, c.end) {
                    let a = offset_for_test(&text, s);
                    let b = offset_for_test(&text, e);
                    text.replace_range(a..b, &c.text)
                } else {
                    text.clone_from(&c.text)
                }
            }
            version = after;
        }
        let expected = match name {
            "selection-replace-single" => vec![Outcome::Accept("x".into())],
            "selection-replace-pair" => vec![Outcome::Wait, Outcome::Accept("x".into())],
            _ => vec![Outcome::Reject { repair: true }; outcomes.len()],
        };
        assert_eq!(outcomes, expected, "{name}");
    }
}

#[test]
fn one_net_edit_per_notification_and_complex_marking() {
    // One didChange with two ordered ranges composes their text but is Complex.
    let batched = derive_edit(
        "ab",
        1,
        2,
        &[change((0, 1), (0, 1), "x"), change((0, 2), (0, 2), "y")],
        Encoding::Utf8,
    );
    assert_eq!(batched.version_before, 1);
    assert_eq!(batched.version_after, 2);
    assert_eq!(batched.pre_hash, text_hash("ab"));
    assert_eq!(batched.resulting_hash, text_hash("axyb"));
    assert!(batched.complex);
    assert_eq!(batched.pre_range, None);
    assert_eq!(batched.inserted, "xy");
    let mut state = State::Ready;
    assert_eq!(
        classify(&mut state, batched, 0, 250),
        Outcome::Reject { repair: true }
    );
    // A rangeless change resolves through its common prefix and suffix.
    let rangeless = derive_edit(
        "abcd",
        2,
        3,
        &[Change {
            start: None,
            end: None,
            text: "abxcd".into(),
        }],
        Encoding::Utf8,
    );
    assert!(!rangeless.complex);
    assert_eq!(rangeless.pre_range, None);
    assert_eq!(rangeless.inserted, "x");
    // It has no submitted position, so it is still refused.
    assert_eq!(
        classify(&mut state, rangeless, 0, 250),
        Outcome::Reject { repair: true }
    );
    // A single resolvable range keeps its submitted payload and position.
    let single = derive_edit(" a", 3, 4, &[change((0, 0), (0, 1), "s")], Encoding::Utf8);
    assert!(!single.complex);
    assert_eq!(single.pre_range, Some(((0, 0), (0, 1))));
    assert_eq!(single.inserted, "s");
}

#[test]
fn unrelated_insert_never_pairs_with_a_pending_deletion() {
    let mut state = State::Ready;
    let deletion = derive_edit("abc", 1, 2, &[change((0, 1), (0, 2), "")], Encoding::Utf16);
    assert_eq!(classify(&mut state, deletion, 100, 250), Outcome::Wait);
    // Version and start agree, but the snapshot text is not the deleted state.
    let unrelated = derive_edit("abd", 2, 3, &[change((0, 1), (0, 1), "x")], Encoding::Utf16);
    assert_eq!(unrelated.pre_range.map(|r| r.0), Some((0, 1)));
    assert_eq!(
        classify(&mut state, unrelated, 200, 250),
        Outcome::Reject { repair: true }
    );
    let deletion = derive_edit("abc", 3, 4, &[change((0, 1), (0, 2), "")], Encoding::Utf16);
    assert_eq!(classify(&mut state, deletion, 300, 250), Outcome::Wait);
    // A related-text insert at another start is not the same deletion.
    let elsewhere = derive_edit("ac", 4, 5, &[change((0, 0), (0, 0), "x")], Encoding::Utf16);
    assert_eq!(
        classify(&mut state, elsewhere, 320, 250),
        Outcome::Reject { repair: true }
    );
}

#[test]
fn batched_visual_substitute_pair_derives_one_key() {
    // A real Neovim batches a visual-substitute deletion and the typed key
    // into one didChange: delete the selected line text, then insert the key
    // at the deleted range's start (post-delete coordinates). It is the same
    // paired edit the two-notification path accepts.
    let pre = "a\nb\n  M f.txt\nc";
    let mut state = State::Ready;
    let edit = derive_edit(
        pre,
        6,
        7,
        &[change((2, 2), (2, 9), ""), change((2, 2), (2, 2), "s")],
        Encoding::Utf8,
    );
    assert!(!edit.complex);
    assert_eq!(edit.pre_range, Some(((2, 2), (2, 2))));
    assert_eq!(edit.inserted, "s");
    assert_eq!(edit.resulting_hash, text_hash("a\nb\n  s\nc"));
    assert_eq!(
        classify(&mut state, edit, 0, 250),
        Outcome::Accept("s".into())
    );
}

#[test]
fn batched_pair_at_another_position_stays_complex() {
    let mut state = State::Ready;
    // Same two changes, but the insert is not at the deletion's start.
    let mismatched = derive_edit(
        "abcd",
        1,
        2,
        &[change((0, 1), (0, 3), ""), change((0, 0), (0, 0), "x")],
        Encoding::Utf8,
    );
    assert!(mismatched.complex);
    assert_eq!(mismatched.pre_range, None);
    assert_eq!(
        classify(&mut state, mismatched, 0, 250),
        Outcome::Reject { repair: true }
    );
    // A batched pair must insert a key, never a line break.
    let newline = derive_edit(
        "abcd",
        3,
        4,
        &[change((0, 1), (0, 3), ""), change((0, 1), (0, 1), "\n")],
        Encoding::Utf8,
    );
    assert!(newline.complex);
    assert_eq!(
        classify(&mut state, newline, 0, 250),
        Outcome::Reject { repair: true }
    );
}

#[test]
fn names_printable_keys_and_maps_line_endings() {
    assert_eq!(key_name(' '), Some("Space".into()));
    assert_eq!(key_name('+'), Some("Plus".into()));
    for c in ['a', 'Z', '1', '-', '?', 'é', '😀'] {
        assert_eq!(key_name(c), Some(c.to_string()));
    }
    assert_eq!(key_name('\n'), None);
    assert_eq!(key_name('\t'), None);
    assert_eq!(inclusive_lines(2, 4, 0), (2, 3));
    assert_eq!(inclusive_lines(2, 4, 3), (2, 4));
    assert_eq!(inclusive_lines(3, 3, 0), (3, 3));
    let mut state = State::Ready;
    let space = derive_edit("ab", 1, 2, &[change((0, 1), (0, 1), " ")], Encoding::Utf8);
    assert_eq!(
        classify(&mut state, space, 0, 250),
        Outcome::Accept("Space".into())
    );
    let plus = derive_edit("ab", 2, 3, &[change((0, 1), (0, 1), "+")], Encoding::Utf8);
    assert_eq!(
        classify(&mut state, plus, 0, 250),
        Outcome::Accept("Plus".into())
    );
}

#[test]
fn multibyte_crlf_newline_and_col_zero_deletions() {
    // UTF-16 counts an astral character as two code units.
    let mut state = State::Ready;
    let deletion = derive_edit("😀a", 1, 2, &[change((0, 2), (0, 3), "")], Encoding::Utf16);
    assert_eq!(classify(&mut state, deletion, 0, 250), Outcome::Wait);
    let insertion = derive_edit("😀", 2, 3, &[change((0, 2), (0, 2), "x")], Encoding::Utf16);
    assert_eq!(
        classify(&mut state, insertion, 10, 250),
        Outcome::Accept("x".into())
    );
    // UTF-32 counts scalar values.
    let mut state = State::Ready;
    let deletion = derive_edit("😀a", 1, 2, &[change((0, 1), (0, 2), "")], Encoding::Utf32);
    assert_eq!(classify(&mut state, deletion, 0, 250), Outcome::Wait);
    let insertion = derive_edit("😀", 2, 3, &[change((0, 1), (0, 1), "x")], Encoding::Utf32);
    assert_eq!(
        classify(&mut state, insertion, 10, 250),
        Outcome::Accept("x".into())
    );
    // CRLF text keeps columns inside the line.
    let mut state = State::Ready;
    let insertion = derive_edit(
        "a\r\nb",
        1,
        2,
        &[change((1, 0), (1, 0), "x")],
        Encoding::Utf8,
    );
    assert_eq!(
        classify(&mut state, insertion, 0, 250),
        Outcome::Accept("x".into())
    );
    // A newline-only range is not a key insertion.
    let newline = derive_edit("a", 1, 2, &[change((0, 1), (0, 1), "\n")], Encoding::Utf8);
    assert_eq!(
        classify(&mut state, newline, 0, 250),
        Outcome::Reject { repair: true }
    );
    // A deletion ending at column 0 ends on the previous line and pairs.
    let mut state = State::Ready;
    let deletion = derive_edit("a\nb", 1, 2, &[change((0, 1), (1, 0), "")], Encoding::Utf8);
    assert_eq!(deletion.pre_range, Some(((0, 1), (1, 0))));
    assert_eq!(inclusive_lines(0, 1, 0), (0, 0));
    assert_eq!(classify(&mut state, deletion, 0, 250), Outcome::Wait);
    let insertion = derive_edit("ab", 2, 3, &[change((0, 1), (0, 1), "x")], Encoding::Utf8);
    assert_eq!(
        classify(&mut state, insertion, 10, 250),
        Outcome::Accept("x".into())
    );
}

fn offset_for_test(text: &str, pos: (u32, u32)) -> usize {
    text.split_inclusive('\n')
        .take(pos.0 as usize)
        .map(str::len)
        .sum::<usize>()
        + pos.1 as usize
}
