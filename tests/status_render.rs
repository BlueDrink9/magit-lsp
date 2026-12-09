//! Status rendering: text snapshots, node identity, tokens and tree-derived
//! folding/targets (R-1.1).

use magit_lsp_test_support as common;

use common::*;
use expect_test::expect;
use lsp_types::{Position, SymbolKind};
use magit_lsp::config::Profile;
use magit_lsp::git::{diff_invocation_count, FileEntry, GitRepo, Status};
use magit_lsp::patch::{DiffLine, Hunk};
use magit_lsp::protocol::{Cursor, Effect};
use magit_lsp::status_view::{self, StatusOpening, StatusView};
use magit_lsp::tree::{NodeKind, Token, Tree, Visibility, VisibilityState};
use magit_lsp::view::{Ctx, View, ViewKind, ViewMode, Viewport, VisibilityCommand};

fn hunk(id: &str, lines: Vec<(char, &str)>) -> Hunk {
    Hunk {
        old_start: 1,
        old_count: 3,
        new_start: 1,
        new_count: 3,
        lines: lines
            .into_iter()
            .map(|(marker, text)| DiffLine {
                marker,
                text: text.to_string(),
                old_no: None,
                new_no: None,
                no_newline: false,
            })
            .collect(),
        metadata: Default::default(),
        id: id.to_string(),
    }
}

/// The document from the old `src/document.rs` parser tests.
const OLD_PARSER_DOC: &str = "\
Head: main

Staged changes (0)

Unstaged changes (1)
  M f.txt
    @@ -1,3 +1,3 @@
     a
    -b
    +B
     c

Untracked files (1)
  ? new.txt

Stashes (0)

Unpushed (unborn branch)

Recent commits (no commits)
";

fn old_parser_status() -> Status {
    Status {
        repo_path: "/repo".to_string(),
        branch: "main".to_string(),
        head: None,
        upstream: None,
        baseline: None,
        ahead: None,
        behind: None,
        head_summary: None,
        merge: None,
        push: None,
        tag: None,
        staged: Vec::new(),
        unstaged: vec![FileEntry {
            path: "f.txt".to_string(),
            status: "M".to_string(),
            orig_path: None,
            hunks: vec![hunk(
                "old",
                vec![(' ', "a"), ('-', "b"), ('+', "B"), (' ', "c")],
            )],
            mutation_identity: None,
        }],
        untracked: vec![FileEntry {
            path: "new.txt".to_string(),
            status: "?".to_string(),
            orig_path: None,
            hunks: Vec::new(),
            mutation_identity: None,
        }],
        stashes: Vec::new(),
        unpushed: Vec::new(),
        pushed: Vec::new(),
        unpulled: Vec::new(),
        recent: Vec::new(),
    }
}

#[test]
fn file_identity_is_retained_in_the_server_tree_but_never_sent_or_copied() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", "base\0bytes")])
        .build();
    write(&tmp.path().join("f.txt"), "shown\0bytes");
    let status = repo.status_listing().unwrap();
    let tree = status_view::build(&status);
    let file = tree
        .nodes
        .iter()
        .find(|node| node.kind == NodeKind::File)
        .unwrap();
    let captured = file.mutation.clone().expect("server-owned identity");
    assert!(matches!(
        captured,
        magit_lsp::tree::MutationContent::File(_)
    ));
    assert!(file.copy.is_none());
    assert_eq!(
        tree.copy_value(Some(file.start_line), None).as_deref(),
        Some("f.txt")
    );
    let wire = serde_json::to_string(&tree).unwrap();
    assert!(!wire.contains("file-identity:"));
    assert!(!wire.contains("worktree"));
    write(&tmp.path().join("f.txt"), "later\0bytes");
    let fresh = status_view::build(&repo.status_listing().unwrap());
    let new_file = fresh
        .nodes
        .iter()
        .find(|node| node.kind == NodeKind::File)
        .unwrap();
    assert_ne!(new_file.mutation.as_ref(), Some(&captured));
    assert_eq!(
        tree.clone().node(&file.id).unwrap().mutation.as_ref(),
        Some(&captured)
    );
}

fn line_of(tree: &Tree, text: &str) -> usize {
    tree.lines
        .iter()
        .position(|line| line == text)
        .unwrap_or_else(|| panic!("missing line {text:?} in {:?}", tree.lines))
}

/// The ids of the tree's section nodes, in document order.
fn section_ids(tree: &Tree) -> Vec<&str> {
    tree.nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Section)
        .map(|node| node.id.as_str())
        .collect()
}

/// Render a fresh deferred opening seeded from the standard visibility
/// defaults, which is the state a newly opened status view publishes.
fn fresh_view(repo: GitRepo) -> StatusView {
    let mut view = StatusView::loading_with_branch(repo, "main");
    let fresh = view.acquire_fresh_state().expect("fresh state");
    assert!(view.install_fresh_state(fresh));
    view
}

/// Render a view at the default viewport with no pending drafts.
fn render_tree(view: &mut StatusView) -> Tree {
    view.render(&Ctx {
        viewport: Viewport::default(),
        pending: &[],
    })
}

/// Run a Git command that is expected to stop on a conflict.
fn failing_git(dir: &std::path::Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git command");
    assert!(
        !output.status.success(),
        "git {args:?} unexpectedly succeeded"
    );
}

/// Create `topic` and `main` commits that conflict on `f.txt`.
fn conflicting_history(dir: &std::path::Path) {
    git(dir, &["checkout", "-b", "topic"]);
    write(&dir.join("f.txt"), "topic\n");
    git(dir, &["commit", "-am", "topic"]);
    git(dir, &["checkout", "main"]);
    write(&dir.join("f.txt"), "main\n");
    git(dir, &["commit", "-am", "main"]);
}

/// Assert a paused section is the first section and follows the header.
fn assert_paused_before_files(tree: &Tree, id: &str) {
    let sections = section_ids(tree);
    assert_eq!(
        sections.first().copied(),
        Some(id),
        "{id} must be the first section: {sections:?}"
    );
    assert!(
        tree.node("header").expect("header").start_line < tree.node(id).expect(id).start_line,
        "{id} must follow the header"
    );
}

fn has_token(tree: &Tree, line: usize, start: usize, length: usize, token_type: &str) -> bool {
    tree.tokens.iter().any(|token| {
        token.line == line
            && token.start == start
            && token.length == length
            && token.token_type == token_type
    })
}

fn token_with_type<'a>(tree: &'a Tree, line: usize, token_type: &str) -> Option<&'a Token> {
    tree.tokens
        .iter()
        .find(|token| token.line == line && token.token_type == token_type)
}

/// Expected enriched `Head:` line for a fixture whose HEAD is `subject` on
/// `branch`: the abbreviated commit is resolved at runtime so the assertion
/// survives hash changes.
fn head_line(fixture: &RepoFixture, branch: &str, subject: &str) -> String {
    let short = fixture
        .git(&["rev-parse", "--short", "HEAD"])
        .trim()
        .to_string();
    format!("Head: {short} {branch} {subject}")
}

#[test]
fn snapshot_shows_staged_unstaged_untracked_and_a_rename() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .rename("f.txt", "renamed file.txt")
        .modify("renamed file.txt", standard_changes())
        .build();
    write(&tmp.path().join("new.txt"), "new\n");

    let tree = status_view::build(&repo.status().expect("status"));
    let text = tree.lines.join("\n");
    expect![[r#"
        Head: 694c754 main init

        Staged changes (1)
          R renamed file.txt

        Unstaged changes (1)
          M renamed file.txt
            @@ -1,10 +1,10 @@
             line1
             line2
            -line3
            +line3 CHANGED
             line4
             line5
            +NEW line
             line6
             line7
            -line8
             line9
             line10

        Untracked files (1)
          ? new.txt

        Stashes (0)

        Unpushed (no upstream)

        Recent commits (1)
          694c754 init"#]]
    .assert_eq(&text);
}

/// UI-STATUS-HEADER A1: distinct merge vs push destinations render distinct
/// Merge and Push lines carrying their own short-hash/ref/subject.
#[test]
fn header_shows_distinct_merge_and_push_destinations() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .commit("second", [("g.txt", TEN_LINES)])
        .build();
    tmp.git(&["branch", "other", "HEAD~1"]);
    tmp.git(&["branch", "--set-upstream-to=other", "main"]);
    tmp.git(&["remote", "add", "fork", "."]);
    tmp.git(&["fetch", "fork"]);
    tmp.git(&["config", "branch.main.pushRemote", "fork"]);
    let short = |rev: &str| tmp.git(&["rev-parse", "--short", rev]).trim().to_string();
    let head_short = short("HEAD");
    let merge_short = short("other");
    let push_short = short("fork/main");
    assert_ne!(merge_short, push_short);

    let tree = status_view::build(&repo.status().expect("status"));
    assert_eq!(
        tree.lines[0],
        format!("Head: {head_short} main second"),
        "head line: {:?}",
        tree.lines
    );
    let merge = tree
        .lines
        .iter()
        .find(|line| line.starts_with("Merge: "))
        .expect("merge line");
    assert_eq!(merge, &format!("Merge: {merge_short} other init"));
    let push = tree
        .lines
        .iter()
        .find(|line| line.starts_with("Push: "))
        .expect("push line");
    assert_eq!(push, &format!("Push: {push_short} fork/main second"));
}

/// UI-STATUS-HEADER A2: absent tracking/push config renders no Merge/Push
/// values, an untagged HEAD renders no Tag, and a detached HEAD renders no
/// branch ref and no Merge/Push.
#[test]
fn header_omits_merge_and_push_without_tracking_config() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let short = tmp
        .git(&["rev-parse", "--short", "HEAD"])
        .trim()
        .to_string();
    let tree = status_view::build(&repo.status().expect("status"));
    assert_eq!(tree.lines[0], format!("Head: {short} main init"));
    assert!(
        tree.lines.iter().all(|line| !line.starts_with("Merge: ")),
        "no invented merge: {:?}",
        tree.lines
    );
    assert!(
        tree.lines.iter().all(|line| !line.starts_with("Push: ")),
        "no invented push: {:?}",
        tree.lines
    );
    assert!(
        tree.lines.iter().all(|line| !line.starts_with("Tag: ")),
        "no invented tag: {:?}",
        tree.lines
    );

    let (detached_tmp, detached_repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .detached()
        .build();
    let detached_short = detached_tmp
        .git(&["rev-parse", "--short", "HEAD"])
        .trim()
        .to_string();
    let detached = status_view::build(&detached_repo.status().expect("status"));
    assert_eq!(
        detached.lines[0],
        format!("Head: {detached_short} init"),
        "detached head carries no branch ref: {:?}",
        detached.lines
    );
    assert!(
        detached
            .lines
            .iter()
            .all(|line| !line.starts_with("Merge: ") && !line.starts_with("Push: ")),
        "detached head misleads with no tracking: {:?}",
        detached.lines
    );
    assert!(
        detached.lines.iter().all(|line| !line.starts_with("Tag: ")),
        "detached head carries no tag: {:?}",
        detached.lines
    );
}

/// T061 A2: a tag pointing at HEAD renders its `Tag:` line, peeling an
/// annotated tag to the commit it names.
#[test]
fn header_shows_tag_when_head_is_tagged() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    tmp.git(&["tag", "-a", "v1.0", "-m", "release"]);
    let short = tmp
        .git(&["rev-parse", "--short", "HEAD"])
        .trim()
        .to_string();
    let tree = status_view::build(&repo.status().expect("status"));
    let tag = tree
        .lines
        .iter()
        .find(|line| line.starts_with("Tag: "))
        .expect("tag line");
    assert_eq!(tag, &format!("Tag: {short} v1.0 init"));
}

/// The early loading render carries the discovered branch, and the deferred
/// install keeps the same `header` node while publishing closed section
/// headers; opening a section then reveals its files.
#[test]
fn loading_render_shows_head_and_full_status_preserves_the_header() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    let mut view = StatusView::loading_with_branch(repo, "main");
    let ctx = Ctx {
        viewport: Viewport::default(),
        pending: &[],
    };
    let early = view.render(&ctx);
    assert_eq!(
        early.lines[0],
        "? dispatch  ctrl+t text  n/p section  s stage  u unstage  S/U all"
    );
    assert_eq!(early.lines[1], "Head: main");
    assert_eq!(early.line_nodes[1].node, "header");
    let header = early.node("header").expect("early header node");
    assert_eq!(header.kind, NodeKind::Header);
    assert!(early
        .nodes
        .iter()
        .all(|node| node.kind != NodeKind::Section));
    assert!(early.lines.iter().all(|line| !line.contains("f.txt")));

    let fresh = view.acquire_fresh_state().unwrap();
    assert!(view.install_fresh_state(fresh));
    let full = view.render(&ctx);
    let installed_header = full.node("header").expect("installed header node");
    assert_eq!(installed_header.id, header.id);
    assert_eq!(installed_header.kind, NodeKind::Header);
    assert_eq!(installed_header.start_line, header.start_line);
    assert_eq!(full.lines[1], head_line(&tmp, "main", "init"));
    assert!(full.node("section:unstaged").is_some());
    // The deferred install publishes the closed render: the section header with
    // its count, and no file or hunk line below it yet.
    assert!(full.lines.iter().any(|line| line == "Unstaged changes (1)"));
    assert!(full.lines.iter().all(|line| !line.contains("f.txt")));
    assert!(full
        .nodes
        .iter()
        .all(|node| !matches!(node.kind, NodeKind::File | NodeKind::Hunk | NodeKind::Line)));
    // Opening the section renders its files.
    let section = full.node("section:unstaged").unwrap().start_line;
    assert!(view.set_visibility(
        &full,
        Some(section),
        VisibilityCommand::Show { recursive: false }
    ));
    let opened = view.render(&ctx);
    assert!(opened.lines.iter().any(|line| line.contains("f.txt")));
}

/// A1: the deferred acquisition publishes the closed render — `Head:` plus the
/// section headers with counts, the commit rows that need no fetch, and no file,
/// hunk or diff line at all.
#[test]
fn deferred_install_renders_only_head_and_closed_section_headers() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    write(&tmp.path().join("new.txt"), "new\n");
    let changed = tmp.path().join("f.txt");
    let mut view = StatusView::loading_with_branch(repo, "main");
    let fresh = view.acquire_fresh_state().unwrap();
    assert!(view.install_fresh_state(fresh));
    let before = diff_invocation_count(&changed);
    let tree = view.render(&Ctx {
        viewport: Viewport::default(),
        pending: &[],
    });
    assert_eq!(tree.lines[1], head_line(&tmp, "main", "init"));
    assert_eq!(
        tree.lines[2..],
        [
            "",
            "Staged changes (0)",
            "",
            "Unstaged changes (1)",
            "",
            "Untracked files (1)",
            "",
            "Stashes (0)",
            "",
            "Unpushed (no upstream)",
            "",
            "Recent commits (1)",
            "  694c754 init",
        ]
    );
    assert_eq!(
        tree.nodes
            .iter()
            .filter(|node| matches!(node.kind, NodeKind::File | NodeKind::Hunk | NodeKind::Line))
            .count(),
        0
    );
    assert!(tree.node("section:unstaged").is_some());
    assert!(tree.node("section:untracked").is_some());
    assert_eq!(
        diff_invocation_count(&changed),
        before,
        "the closed render must not diff any file"
    );
}

/// A1: the configured opening seeds the deferred view. `open` publishes the
/// expanded seed as file rows first and streams the hunks from an unbounded
/// batch; `collapsed` stays closed and arms none; `auto` keeps the closed render
/// plus its promise-bound fetch.
#[test]
fn configured_opening_seeds_expanded_closed_or_auto() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    write(&tmp.path().join("new.txt"), "new\n");
    let ctx = Ctx {
        viewport: Viewport::default(),
        pending: &[],
    };
    let oracle = StatusView::open_repo(repo.clone()).unwrap().render(&ctx);
    let head = head_line(&tmp, "main", "init");
    let closed_tail = [
        "",
        "Staged changes (0)",
        "",
        "Unstaged changes (1)",
        "",
        "Untracked files (1)",
        "",
        "Stashes (0)",
        "",
        "Unpushed (no upstream)",
        "",
        "Recent commits (1)",
        "  694c754 init",
    ];

    let mut expanded =
        StatusView::loading_with_branch_opening(repo.clone(), "main", StatusOpening::Open);
    let fresh = expanded.acquire_fresh_state().unwrap();
    assert!(expanded.install_fresh_state(fresh));
    let fetch = expanded
        .timed_fetch()
        .expect("the expanded opening must stream a background fetch");
    assert!(
        fetch.unbounded(),
        "the expanded opening's batch completes without the promise cutoff"
    );
    let changed = tmp.path().join("f.txt");
    let before = diff_invocation_count(&changed);
    let rows = expanded.render(&ctx);
    assert!(
        rows.lines.iter().any(|line| line.contains("M f.txt")),
        "the seeded-open render shows the file rows: {:?}",
        rows.lines
    );
    assert!(
        !rows.lines.iter().any(|line| line.contains("@@")),
        "the hunks belong to the batch, not the render: {:?}",
        rows.lines
    );
    assert_eq!(
        diff_invocation_count(&changed),
        before,
        "the seeded-open render must not fetch expanded files inline"
    );
    let hunks = StatusView::fetch_timed_hunks(&repo, fetch);
    assert!(expanded.install_timed_hunks(hunks));
    assert_eq!(expanded.render(&ctx).lines, oracle.lines);

    let mut collapsed =
        StatusView::loading_with_branch_opening(repo.clone(), "main", StatusOpening::Collapsed);
    let fresh = collapsed.acquire_fresh_state().unwrap();
    assert!(collapsed.install_fresh_state(fresh));
    assert!(
        collapsed.timed_fetch().is_none(),
        "the collapsed opening must not arm a background fetch"
    );
    let tree = collapsed.render(&ctx);
    assert_eq!(
        tree.lines[0],
        "? dispatch  ctrl+t text  n/p section  s stage  u unstage  S/U all"
    );
    assert_eq!(tree.lines[1], head);
    assert_eq!(tree.lines[2..], closed_tail);
    assert_eq!(
        tree.nodes
            .iter()
            .filter(|node| matches!(node.kind, NodeKind::File | NodeKind::Hunk | NodeKind::Line))
            .count(),
        0
    );

    let mut auto = StatusView::loading_with_branch(repo, "main");
    let fresh = auto.acquire_fresh_state().unwrap();
    assert!(auto.install_fresh_state(fresh));
    let fetch = auto
        .timed_fetch()
        .expect("auto keeps the closed render plus its background fetch");
    assert!(!fetch.unbounded(), "auto keeps the promise-bounded batch");
    let auto_lines = auto.render(&ctx).lines;
    assert_eq!(auto_lines[1], head);
    assert_eq!(auto_lines[2..], closed_tail);
}

/// A refresh supersedes the in-flight batch, so its late install is discarded;
/// the refreshed render stays rows-only until the renewed batch installs the
/// hunks.
#[test]
fn open_seed_drops_a_superseded_batch_and_rearms() {
    let (_tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    let ctx = Ctx {
        viewport: Viewport::default(),
        pending: &[],
    };
    let oracle = StatusView::open_repo(repo.clone()).unwrap().render(&ctx);
    let mut view =
        StatusView::loading_with_branch_opening(repo.clone(), "main", StatusOpening::Open);
    let fresh = view.acquire_fresh_state().unwrap();
    assert!(view.install_fresh_state(fresh));
    let stale = StatusView::fetch_timed_hunks(&repo, view.timed_fetch().unwrap());

    // A refresh bumps the generation and republishes the rows-only seed.
    view.on_refresh().unwrap();
    let rows = view.render(&ctx);
    assert!(
        !rows.lines.iter().any(|line| line.contains("@@")),
        "{:?}",
        rows.lines
    );
    assert!(
        !view.install_timed_hunks(stale),
        "an install from the superseded generation must be discarded"
    );
    let renewed = view
        .timed_fetch()
        .expect("the refreshed opening arms its own batch");
    assert!(renewed.unbounded());
    assert!(view.install_timed_hunks(StatusView::fetch_timed_hunks(&repo, renewed)));
    assert_eq!(view.render(&ctx).lines, oracle.lines);
}

/// A2: opening a section renders its files and fetches their hunks on demand
/// through the existing lazy path; a full open then matches the old
/// fully-expanded fixture byte for byte.
#[test]
fn opening_a_section_fetches_hunks_on_demand_and_matches_the_full_fixture() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    write(&tmp.path().join("new.txt"), "new\n");
    let status = repo.status().expect("status");
    let path = tmp.path().join("f.txt");
    let mut view = StatusView::loading_with_branch(repo, "main");
    let fresh = view.acquire_fresh_state().unwrap();
    assert!(view.install_fresh_state(fresh));
    let ctx = Ctx {
        viewport: Viewport::default(),
        pending: &[],
    };
    let closed = view.render(&ctx);
    assert!(!closed.lines.iter().any(|line| line.contains("f.txt")));
    let before = diff_invocation_count(&path);

    // Opening the section reveals the file row and loads its hunks on demand:
    // the hunk header appears but its body stays closed at this level.
    let section = closed.node("section:unstaged").unwrap().start_line;
    assert!(view.set_visibility(
        &closed,
        Some(section),
        VisibilityCommand::Show { recursive: false }
    ));
    let opened = view.render(&ctx);
    assert!(opened.lines.iter().any(|line| line == "  M f.txt"));
    assert!(opened.lines.iter().any(|line| line.starts_with("    @@ ")));
    assert!(!opened
        .lines
        .iter()
        .any(|line| line.contains("+line3 CHANGED")));
    assert!(opened.lines.iter().all(|line| !line.contains("new.txt")));
    assert_eq!(
        diff_invocation_count(&path),
        before + 1,
        "the open fetches the file's hunk exactly once"
    );

    // Raising the detail to the old default expands every body; the render is
    // then the pre-change fully-expanded fixture.
    assert!(view.set_visibility(&opened, None, VisibilityCommand::SetDetail(4)));
    let full = view.render(&ctx);
    let expected = status_view::build(&status);
    // The render prepends the key-hint line above the hint-less tree builder.
    assert_eq!(
        full.lines[0],
        "? dispatch  ctrl+t text  n/p section  s stage  u unstage  S/U all"
    );
    assert_eq!(full.lines[1..], expected.lines);
    assert_eq!(
        diff_invocation_count(&path),
        before + 1,
        "a later render reuses the loaded hunk"
    );
}

/// A3: a refresh keeps the server-owned fold state: a section the user opened
/// stays open and a section left closed stays closed.
#[test]
fn refresh_keeps_the_opened_and_closed_section_state() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    write(&tmp.path().join("new.txt"), "new\n");
    let mut view = StatusView::loading_with_branch(repo, "main");
    let fresh = view.acquire_fresh_state().unwrap();
    assert!(view.install_fresh_state(fresh));
    let ctx = Ctx {
        viewport: Viewport::default(),
        pending: &[],
    };
    let closed = view.render(&ctx);
    let section = closed.node("section:unstaged").unwrap().start_line;
    assert!(view.set_visibility(
        &closed,
        Some(section),
        VisibilityCommand::Show { recursive: false }
    ));
    let opened = view.render(&ctx);
    assert!(opened.lines.iter().any(|line| line == "  M f.txt"));
    assert!(opened.lines.iter().all(|line| !line.contains("new.txt")));

    view.on_refresh().unwrap();
    let refreshed = view.render(&ctx);
    assert!(
        refreshed.lines.iter().any(|line| line == "  M f.txt"),
        "the user-opened section stays open across a refresh: {:?}",
        refreshed.lines
    );
    assert!(
        refreshed.lines.iter().all(|line| !line.contains("new.txt")),
        "the untouched section stays closed across a refresh: {:?}",
        refreshed.lines
    );

    // Closing it again is folded state too and survives the next refresh.
    let section = refreshed.node("section:unstaged").unwrap().start_line;
    assert!(view.set_visibility(
        &refreshed,
        Some(section),
        VisibilityCommand::Hide { recursive: false }
    ));
    let hidden = view.render(&ctx);
    assert!(hidden.lines.iter().all(|line| !line.contains("f.txt")));
    view.on_refresh().unwrap();
    let hidden_again = view.render(&ctx);
    assert!(
        hidden_again
            .lines
            .iter()
            .all(|line| !line.contains("f.txt")),
        "the closed section stays closed across a refresh: {:?}",
        hidden_again.lines
    );
}

/// The clean-tree message the Lua suite used to assert: even an empty tree
/// renders a non-blank buffer ending in the clean message.
#[test]
fn a_clean_tree_renders_a_non_blank_working_tree_clean_message() {
    let (tmp, repo) = init_repo();
    let tree = status_view::build(&repo.status().expect("status"));
    let short = tmp
        .git(&["rev-parse", "--short", "HEAD"])
        .trim()
        .to_string();
    assert_eq!(tree.lines[0], head_line(&tmp, "main", "init"));
    assert_eq!(
        tree.lines[1..],
        vec![
            "",
            "Staged changes (0)",
            "",
            "Unstaged changes (0)",
            "",
            "Untracked files (0)",
            "",
            "Working tree clean",
            "",
            "Stashes (0)",
            "",
            "Unpushed (no upstream)",
            "",
            "Recent commits (1)",
            &format!("  {short} init"),
        ]
    );
}

#[test]
fn node_ids_survive_a_hunk_shifting_lines() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", lines(40).to_string())])
        .build();
    let changed = lines(40).with(35, "line35 CHANGED").to_string();
    write(&tmp.path().join("f.txt"), &changed);

    let before = status_view::build(&repo.status().expect("status"));
    let hunk = before
        .nodes
        .iter()
        .find(|node| node.kind == NodeKind::Hunk)
        .expect("hunk before");
    let hunk_node_id = hunk.id.clone();
    let hunk_line_before = hunk.start_line;

    // A new line far above the hunk shifts it but does not change its content.
    write(&tmp.path().join("f.txt"), &format!("line0\n{changed}"));

    let after = status_view::build(&repo.status().expect("status"));
    let moved = after
        .node(&hunk_node_id)
        .expect("the same node id survives the refresh");
    assert_ne!(moved.start_line, hunk_line_before, "the hunk moved lines");
    assert_eq!(moved.kind, NodeKind::Hunk);
}

#[test]
fn tokens_cover_sections_files_hunks_and_diff_lines() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .commit("second", [("h.txt", TEN_LINES)])
        .staged_file("g.txt", "a\nb\n")
        .modify_standard()
        .build();
    tmp.git(&["branch", "other", "HEAD~1"]);
    tmp.git(&["branch", "--set-upstream-to=other", "main"]);
    tmp.git(&["remote", "add", "fork", "."]);
    tmp.git(&["fetch", "fork"]);
    tmp.git(&["config", "branch.main.pushRemote", "fork"]);
    let tree = status_view::build(&repo.status().expect("status"));

    // Each header line tiles a `heading` label with a `muted` remainder, so
    // Neovim colours the head/header bits through the shared legend.
    assert_eq!(
        tree.lines[0],
        head_line(&tmp, "main", "second"),
        "head line text is unchanged: {:?}",
        tree.lines
    );
    for (prefix, label) in [("Head: ", "Head"), ("Merge: ", "Merge"), ("Push: ", "Push")] {
        let line = tree
            .lines
            .iter()
            .position(|line| line.starts_with(prefix))
            .unwrap_or_else(|| panic!("missing {prefix} line: {:?}", tree.lines));
        assert!(has_token(&tree, line, 0, label.len(), "heading"));
        assert!(has_token(
            &tree,
            line,
            label.len(),
            tree.lines[line].len() - label.len(),
            "muted"
        ));
    }
    // The early loading render's branch-only `Head:` line shares the same
    // tokenization path.
    let (_loading_tmp, loading_repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let mut loading = StatusView::loading_with_branch(loading_repo, "main");
    let loading_tree = loading.render(&Ctx {
        viewport: Viewport::default(),
        pending: &[],
    });
    let loading_head = line_of(&loading_tree, "Head: main");
    assert!(has_token(
        &loading_tree,
        loading_head,
        0,
        "Head".len(),
        "heading"
    ));
    assert!(has_token(
        &loading_tree,
        loading_head,
        "Head".len(),
        "Head: main".len() - "Head".len(),
        "muted"
    ));

    let section_line = line_of(&tree, "Unstaged changes (1)");
    assert!(has_token(
        &tree,
        section_line,
        0,
        "Unstaged changes".len(),
        "heading"
    ));
    assert!(has_token(
        &tree,
        section_line,
        "Unstaged changes".len() + 1,
        "(1)".len(),
        "muted"
    ));

    let file_line = line_of(&tree, "  M f.txt");
    assert!(has_token(&tree, file_line, 2, 1, "changed"));
    assert!(has_token(&tree, file_line, 4, "f.txt".len(), "path"));

    let hunk_line = tree
        .lines
        .iter()
        .position(|line| line.starts_with("    @@"))
        .expect("hunk header");
    assert!(has_token(
        &tree,
        hunk_line,
        0,
        tree.lines[hunk_line].len(),
        "muted"
    ));

    let added = line_of(&tree, "    +line3 CHANGED");
    let removed = line_of(&tree, "    -line3");
    assert!(has_token(&tree, added, 0, tree.lines[added].len(), "added"));
    assert!(has_token(
        &tree,
        removed,
        0,
        tree.lines[removed].len(),
        "removed"
    ));

    let staged_file = line_of(&tree, "  A g.txt");
    let staged_token =
        token_with_type(&tree, staged_file, "added").expect("staged file status token");
    assert_eq!(staged_token.modifiers, vec!["staged".to_string()]);
    let staged_path = token_with_type(&tree, staged_file, "path").expect("staged path token");
    assert_eq!(staged_path.modifiers, vec!["staged".to_string()]);
}

#[test]
fn symbols_nest_section_file_and_hunk() {
    let tree = status_view::build(&old_parser_status());
    let unstaged = tree
        .symbols
        .iter()
        .find(|symbol| symbol.name == "Unstaged changes")
        .expect("unstaged section symbol");
    assert_eq!(unstaged.kind, "section");

    let file = unstaged
        .children
        .iter()
        .find(|symbol| symbol.name == "f.txt")
        .expect("file symbol");
    assert_eq!(file.kind, "file");

    let hunk = file.children.first().expect("hunk symbol");
    assert_eq!(hunk.kind, "hunk");
    assert_eq!(hunk.name, "@@");

    let staged = tree
        .symbols
        .iter()
        .find(|symbol| symbol.name == "Staged changes")
        .expect("staged section symbol");
    assert!(staged.children.is_empty());
}

#[test]
fn line_map_resolves_every_rendered_line() {
    let tree = status_view::build(&old_parser_status());
    assert_eq!(tree.line_nodes.len(), tree.lines.len());

    for (index, line_node) in tree.line_nodes.iter().enumerate() {
        assert!(
            tree.node(&line_node.node).is_some(),
            "line {index} ({:?}) points at unknown node {}",
            tree.lines[index],
            line_node.node
        );
    }

    let removed = line_of(&tree, "    -b");
    let entry = &tree.line_nodes[removed];
    assert_eq!(entry.kind, NodeKind::Line);
    assert_eq!(entry.marker, Some('-'));
    assert_eq!(entry.text.as_deref(), Some("b"));
    assert_eq!(entry.hunk_id.as_deref(), Some("old"));
}

#[test]
fn document_symbols_nest_sections_files_and_hunks() {
    let tree = status_view::build(&old_parser_status());
    assert_eq!(
        tree.lines,
        OLD_PARSER_DOC
            .lines()
            .map(str::to_string)
            .collect::<Vec<_>>()
    );

    let symbols = tree.document_symbols();
    let names: Vec<&str> = symbols.iter().map(|symbol| symbol.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "Staged changes",
            "Unstaged changes",
            "Untracked files",
            "Stashes",
            "Unpushed (unborn branch)",
            "Recent commits (no commits)"
        ]
    );
    assert!(symbols
        .iter()
        .all(|symbol| symbol.kind == SymbolKind::NAMESPACE));

    let staged = &symbols[0];
    assert_eq!(staged.detail.as_deref(), Some("0"));
    assert!(
        staged.children.is_none(),
        "an empty section has no children"
    );

    let unstaged = &symbols[1];
    assert_eq!(unstaged.detail.as_deref(), Some("1"));
    assert_eq!(unstaged.range.start, Position::new(4, 0));
    assert_eq!(unstaged.range.end, Position::new(10, 6));
    assert_eq!(unstaged.selection_range.start, Position::new(4, 0));
    assert_eq!(unstaged.selection_range.end, Position::new(4, 16));

    let children = unstaged.children.as_ref().expect("unstaged files");
    let file = &children[0];
    assert_eq!(file.name, "f.txt");
    assert_eq!(file.kind, SymbolKind::FILE);
    assert_eq!(file.detail.as_deref(), Some("M"));
    assert_eq!(file.selection_range.start, Position::new(5, 4));
    assert_eq!(file.selection_range.end, Position::new(5, 9));

    let hunk = &file.children.as_ref().expect("hunks")[0];
    assert_eq!(hunk.name, "@@");
    assert_eq!(hunk.kind, SymbolKind::METHOD);
    assert_eq!(hunk.range.start, Position::new(6, 0));
    assert_eq!(hunk.range.end, Position::new(10, 6));
}

#[test]
fn limited_sections_emit_a_structured_exact_overflow_row_at_the_boundary() {
    let status = old_parser_status();
    let full = status_view::build(&status);
    let section = full
        .nodes
        .iter()
        .find(|node| node.id == "section:unstaged")
        .unwrap();
    let body_lines = section.end_line - section.start_line;
    let render = |limit| {
        status_view::build_with_limit(&status, &Visibility::new(), Some(limit), |_, file| {
            file.hunks.clone()
        })
    };

    let below = render(body_lines - 1);
    let collapsed = below.node("section:unstaged").unwrap();
    let overflow_id = "section:unstaged:overflow";
    assert_eq!(
        below.lines[collapsed.start_line + 1],
        format!("{body_lines} more lines: expand")
    );
    assert_eq!(collapsed.children, vec![overflow_id.to_string()]);
    assert_eq!(below.node(overflow_id).unwrap().kind, NodeKind::Message);
    assert_eq!(below.line_nodes.len(), below.lines.len());
    assert!(below
        .line_nodes
        .iter()
        .all(|entry| below.node(&entry.node).is_some()));
    assert!(below
        .tokens
        .iter()
        .all(|token| token.line < below.lines.len()));
    assert!(below.links.iter().all(|link| link.line < below.lines.len()));

    let at = render(body_lines);
    assert!(at.node("unstaged/f.txt").is_some());
    assert!(at.node(overflow_id).is_none());
    let above = render(body_lines + 1);
    assert!(above.node("unstaged/f.txt").is_some());

    let mut explicitly_expanded = Visibility::new();
    explicitly_expanded.set("section:unstaged", VisibilityState::Expanded);
    let expanded =
        status_view::build_with_limit(&status, &explicitly_expanded, Some(1), |_, file| {
            file.hunks.clone()
        });
    assert!(expanded.node("unstaged/f.txt").is_some());
    let mut explicitly_collapsed = Visibility::new();
    explicitly_collapsed.set("section:unstaged", VisibilityState::Collapsed);
    let collapsed =
        status_view::build_with_limit(&status, &explicitly_collapsed, Some(1), |_, file| {
            file.hunks.clone()
        });
    assert!(collapsed.node("section:unstaged:overflow").is_none());
    assert!(collapsed.node("unstaged/f.txt").is_none());

    // Ordinary/rich rendering remains byte-for-byte the original full tree.
    assert_eq!(full, status_view::build(&status));
}

#[test]
fn one_oversized_file_is_summarized_without_partial_hunk_structure() {
    let mut status = old_parser_status();
    let lines = vec![('+', "large added line"); 1200];
    status.unstaged[0].hunks = vec![hunk("large", lines)];
    let full = status_view::build(&status);
    let expected_hidden = {
        let section = full.node("section:unstaged").unwrap();
        section.end_line - section.start_line
    };
    let tree = status_view::build_with_limit(&status, &Visibility::new(), Some(100), |_, file| {
        file.hunks.clone()
    });
    let row = tree.node("section:unstaged:overflow").unwrap();
    assert_eq!(
        tree.lines[row.start_line],
        format!("{expected_hidden} more lines: expand")
    );
    assert!(tree.node("unstaged/f.txt").is_none());
    assert!(tree.nodes.iter().all(|node| node.kind != NodeKind::Hunk));
    assert_eq!(tree.line_nodes.len(), tree.lines.len());
    assert!(tree
        .symbols
        .iter()
        .any(|symbol| symbol.node == "section:unstaged" && symbol.children.is_empty()));
    assert!(tree
        .tokens
        .iter()
        .all(|token| token.line < tree.lines.len()));
    assert!(tree.links.iter().all(|link| link.line < tree.lines.len()));
}

#[test]
fn document_symbols_use_utf16_columns_for_a_unicode_path() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .rename("f.txt", "é😀.txt")
        .modify("é😀.txt", standard_changes())
        .build();
    write(&tmp.path().join("new.txt"), "new\n");

    let tree = status_view::build(&repo.status().expect("status"));
    let symbols = tree.document_symbols();
    let staged_file = symbols[0].children.as_ref().expect("staged")[0].clone();
    assert_eq!(staged_file.name, "é😀.txt");
    assert_eq!(staged_file.kind, SymbolKind::FILE);
    assert_eq!(staged_file.detail.as_deref(), Some("R"));

    // "é" is two UTF-8 bytes but one UTF-16 code unit; "😀" is four bytes
    // and two code units. The prefix "  R " is ASCII, so the path starts at 4.
    assert_eq!(staged_file.selection_range.start.character, 4);
    assert_eq!(staged_file.selection_range.end.character, 11);

    let unstaged_file = symbols[1].children.as_ref().expect("unstaged")[0].clone();
    let hunk = &unstaged_file.children.as_ref().expect("hunks")[0];
    assert_eq!(hunk.kind, SymbolKind::METHOD);
    assert_eq!(
        symbols[2].children.as_ref().expect("untracked")[0].name,
        "new.txt"
    );
}

#[test]
fn folding_matches_the_old_parser() {
    let tree = status_view::build(&old_parser_status());
    let ranges: Vec<(u32, u32)> = tree
        .folding_ranges()
        .into_iter()
        .map(|range| (range.start_line, range.end_line))
        .collect();
    assert_eq!(ranges, vec![(4, 10), (12, 13), (5, 10)]);
}

/// A1: a status with stashes places the in-progress rebase before the file
/// sections and the stash after them, with the stash entries rendered under the
/// stash header.
#[test]
fn status_render_places_rebase_before_file_sections_and_stash_after_them() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    write(&tmp.path().join("stashed.txt"), "stashed\n");
    tmp.git(&["add", "stashed.txt"]);
    tmp.git(&["stash", "push", "-m", "first stash"]);
    let commit = tmp.git(&["rev-parse", "stash@{0}"]).trim().to_string();

    // A conflicted rebase renders after the stash section.
    tmp.git(&["checkout", "-b", "topic"]);
    write(&tmp.path().join("f.txt"), "topic\n");
    tmp.git(&["commit", "-am", "topic"]);
    tmp.git(&["checkout", "main"]);
    write(&tmp.path().join("f.txt"), "main\n");
    tmp.git(&["commit", "-am", "main"]);
    tmp.git(&["checkout", "topic"]);
    let rebase = std::process::Command::new("git")
        .args(["rebase", "main"])
        .current_dir(tmp.path())
        .output()
        .expect("git rebase");
    assert!(!rebase.status.success(), "the rebase must conflict");

    // Worktree content in every file section around the conflict.
    write(&tmp.path().join("staged.txt"), "staged\n");
    tmp.git(&["add", "staged.txt"]);
    write(&tmp.path().join("new.txt"), "new\n");

    let mut view = StatusView::open(tmp.path().to_str().unwrap()).unwrap();
    let tree = view.render(&Ctx {
        viewport: Viewport::default(),
        pending: &[],
    });
    let sections: Vec<&str> = tree
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Section)
        .map(|node| node.id.as_str())
        .collect();
    assert_eq!(
        sections,
        [
            "section:rebase",
            "section:staged",
            "section:unstaged",
            "section:untracked",
            "section:stash",
            "section:unpushed",
            "section:recent",
        ]
    );

    let entry = tree
        .node(&format!("stash/{commit}"))
        .expect("stash entry keyed by its commit");
    assert_eq!(entry.section.as_deref(), Some("stash"));
    assert_eq!(
        tree.parent(&entry.id).map(|node| node.id.as_str()),
        Some("section:stash"),
        "the stash entry renders under the stash header"
    );
    assert!(
        tree.lines[entry.start_line].contains("stash@{0}")
            && tree.lines[entry.start_line].contains("first stash"),
        "the entry line shows its position and message: {:?}",
        tree.lines[entry.start_line]
    );
}

/// A fixture with one clean submodule, plus the parent tempdir that holds the
/// origin repository it was cloned from.
fn fixture_with_module() -> (tempfile::TempDir, RepoFixture, GitRepo) {
    let origin_parent = tempfile::TempDir::new().expect("origin parent");
    let (fixture, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let origin = origin_parent.path().join("origin");
    std::fs::create_dir_all(&origin).expect("create origin");
    git(&origin, &["init", "-q"]);
    write(&origin.join("lib.txt"), "one\n");
    git(&origin, &["add", "lib.txt"]);
    git(&origin, &["commit", "-qm", "origin"]);
    fixture.git(&[
        "-c",
        "protocol.file.allow=always",
        "submodule",
        "add",
        "-q",
        origin.to_str().expect("origin path"),
        "vendor/lib",
    ]);
    fixture.git(&["commit", "-qm", "add submodule"]);
    (origin_parent, fixture, repo)
}

/// A1: every paused operation and the bisect state render before the file
/// sections, directly after the header.
#[test]
fn every_paused_operation_and_bisect_render_before_the_file_sections() {
    // Rebase, cherry-pick and revert share one conflicting history.
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    conflicting_history(tmp.path());
    let main_commit = tmp.git(&["rev-parse", "main"]).trim().to_owned();
    let topic_commit = tmp.git(&["rev-parse", "topic"]).trim().to_owned();

    tmp.git(&["checkout", "topic"]);
    failing_git(tmp.path(), &["rebase", "main"]);
    let tree = render_tree(&mut fresh_view(repo.clone()));
    assert_paused_before_files(&tree, "section:rebase");
    assert!(
        !tree.node("section:rebase").unwrap().children.is_empty(),
        "a fresh view keeps the rebase actions expanded"
    );
    tmp.git(&["rebase", "--abort"]);

    tmp.git(&["checkout", "main"]);
    failing_git(tmp.path(), &["cherry-pick", &topic_commit]);
    let tree = render_tree(&mut fresh_view(repo.clone()));
    assert_paused_before_files(&tree, "section:cherry-pick");
    tmp.git(&["cherry-pick", "--abort"]);

    write(&tmp.path().join("f.txt"), "later\n");
    tmp.git(&["commit", "-am", "later"]);
    failing_git(tmp.path(), &["revert", "--no-edit", &main_commit]);
    let tree = render_tree(&mut fresh_view(repo.clone()));
    assert_paused_before_files(&tree, "section:revert");
    tmp.git(&["revert", "--abort"]);

    // Merge and am get their own histories so the earlier operations leave no
    // state behind.
    let (merge_tmp, merge_repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    conflicting_history(merge_tmp.path());
    failing_git(merge_tmp.path(), &["merge", "topic"]);
    let tree = render_tree(&mut fresh_view(merge_repo));
    assert_paused_before_files(&tree, "section:merge");
    merge_tmp.git(&["merge", "--abort"]);

    let (am_tmp, am_repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    conflicting_history(am_tmp.path());
    let patch = std::process::Command::new("git")
        .args(["format-patch", "--stdout", "main..topic"])
        .current_dir(am_tmp.path())
        .output()
        .expect("format-patch");
    assert!(patch.status.success());
    std::fs::write(am_tmp.path().join("patch"), patch.stdout).unwrap();
    am_tmp.git(&["checkout", "main"]);
    failing_git(am_tmp.path(), &["am", "--3way", "patch"]);
    let tree = render_tree(&mut fresh_view(am_repo));
    assert_paused_before_files(&tree, "section:am");
    am_tmp.git(&["am", "--abort"]);

    // Bisect is a persistent workflow beside the paused owner.
    let (bisect_tmp, bisect_repo) = RepoFixture::new()
        .commit("one", [("f.txt", "one\n")])
        .commit("two", [("f.txt", "two\n")])
        .commit("three", [("f.txt", "three\n")])
        .build();
    let root = bisect_tmp
        .git(&["rev-list", "--max-parents=0", "HEAD"])
        .trim()
        .to_owned();
    bisect_tmp.git(&["bisect", "start"]);
    bisect_tmp.git(&["bisect", "bad", "HEAD"]);
    bisect_tmp.git(&["bisect", "good", &root]);
    let tree = render_tree(&mut fresh_view(bisect_repo));
    assert_paused_before_files(&tree, "section:bisect");
    bisect_tmp.git(&["bisect", "reset"]);
}

/// A1/A2: a fresh view places the modules section between the change sections
/// and the stash and opens it expanded.
#[test]
fn modules_section_renders_between_changes_and_stash_and_starts_expanded() {
    let (_origin, _tmp, repo) = fixture_with_module();
    let mut view = fresh_view(repo);
    let tree = render_tree(&mut view);
    let sections = section_ids(&tree);
    let position = |id: &str| {
        sections
            .iter()
            .position(|section| *section == id)
            .unwrap_or_else(|| panic!("missing {id} in {sections:?}"))
    };
    assert!(position("section:untracked") < position("section:modules"));
    assert!(position("section:modules") < position("section:stash"));
    assert!(
        tree.node("modules/vendor/lib").is_some(),
        "a fresh view opens the module rows: {:?}",
        tree.lines
    );
}

/// A3: show-less folds and show-all reveals every section, including the
/// modules section, whose id must take part in level cycling.
#[test]
fn show_less_folds_and_show_all_reveals_modules() {
    let (_origin, _tmp, repo) = fixture_with_module();
    let mut view = fresh_view(repo);
    let tree = render_tree(&mut view);
    assert!(tree.node("modules/vendor/lib").is_some());

    assert!(view.set_visibility(&tree, None, VisibilityCommand::HideAll));
    let folded = render_tree(&mut view);
    assert!(
        folded.node("modules/vendor/lib").is_none(),
        "show-less must fold the modules section: {:?}",
        folded.lines
    );

    assert!(view.set_visibility(&folded, None, VisibilityCommand::ShowAll));
    let shown = render_tree(&mut view);
    assert!(
        shown.node("modules/vendor/lib").is_some(),
        "show-all must reveal the modules section"
    );
}

/// A1/A2: the commit sections render unpushed, pushed, unpulled then recent,
/// and a fresh view opens pushed and unpulled collapsed.
#[test]
fn commit_sections_keep_order_and_fresh_view_folds_pushed_and_unpulled() {
    let (tmp, repo) = RepoFixture::new().commit("c0", [("f.txt", "0\n")]).build();
    for index in 1..=3 {
        write(&tmp.path().join("f.txt"), &format!("{index}\n"));
        tmp.git(&["commit", "-am", &format!("c{index}")]);
    }
    let fork_base = tmp.git(&["rev-parse", "HEAD"]).trim().to_owned();
    tmp.git(&["branch", "fork", &fork_base]);
    tmp.git(&["checkout", "-b", "up"]);
    write(&tmp.path().join("f.txt"), "up\n");
    tmp.git(&["commit", "-am", "up"]);
    tmp.git(&["checkout", "fork"]);
    write(&tmp.path().join("f.txt"), "fork\n");
    tmp.git(&["commit", "-am", "fork"]);
    let fork_tip = tmp.git(&["rev-parse", "HEAD"]).trim().to_owned();
    tmp.git(&["checkout", "main"]);
    write(&tmp.path().join("f.txt"), "main\n");
    tmp.git(&["commit", "-am", "main"]);
    tmp.git(&["branch", "--set-upstream-to=up", "main"]);
    tmp.git(&["remote", "add", "fork", "."]);
    tmp.git(&["fetch", "fork"]);
    tmp.git(&["update-ref", "refs/remotes/fork/main", &fork_tip]);
    tmp.git(&["config", "branch.main.pushRemote", "fork"]);

    let status = repo.status().expect("status");
    assert!(
        !status.unpushed.is_empty() && !status.pushed.is_empty() && !status.unpulled.is_empty(),
        "fixture must populate every commit section"
    );
    let mut view = fresh_view(repo);
    let tree = render_tree(&mut view);
    let sections = section_ids(&tree);
    let position = |id: &str| {
        sections
            .iter()
            .position(|section| *section == id)
            .unwrap_or_else(|| panic!("missing {id} in {sections:?}"))
    };
    assert!(position("section:unpushed") < position("section:pushed"));
    assert!(position("section:pushed") < position("section:unpulled"));
    assert!(position("section:unpulled") < position("section:recent"));
    for id in ["section:pushed", "section:unpulled"] {
        assert!(
            tree.node(id).expect(id).children.is_empty(),
            "a fresh view starts {id} closed"
        );
    }
}

/// A3: an empty stash list renders the stash header folded with count 0.
#[test]
fn empty_stash_list_renders_a_folded_zero_count_stash_header() {
    let (_tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();
    let mut view = StatusView::loading_with_branch(repo, "main");
    let fresh = view.acquire_fresh_state().unwrap();
    assert!(view.install_fresh_state(fresh));
    let tree = view.render(&Ctx {
        viewport: Viewport::default(),
        pending: &[],
    });
    assert!(
        tree.lines.iter().any(|line| line == "Stashes (0)"),
        "empty stash list keeps its header: {:?}",
        tree.lines
    );
    assert!(
        tree.nodes.iter().all(|node| !node.id.starts_with("stash/")),
        "the folded stash section shows no entries"
    );
    let sections: Vec<&str> = tree
        .nodes
        .iter()
        .filter(|node| node.kind == NodeKind::Section)
        .map(|node| node.id.as_str())
        .collect();
    assert_eq!(
        sections,
        [
            "section:staged",
            "section:unstaged",
            "section:untracked",
            "section:stash",
            "section:unpushed",
            "section:recent",
        ]
    );
}

/// A1: an upstream that lacks commits renders an `Unpushed to <upstream>`
/// section listing exactly those commits, newest first, keyed by object ID.
#[test]
fn unpushed_section_lists_commits_the_upstream_lacks() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .commit("second", [("g.txt", TEN_LINES)])
        .commit("third", [("h.txt", TEN_LINES)])
        .build();
    tmp.git(&["branch", "other", "HEAD~2"]);
    tmp.git(&["branch", "--set-upstream-to=other", "main"]);

    let status = repo.status().expect("status");
    assert_eq!(status.upstream.as_deref(), Some("other"));
    assert_eq!(
        status.baseline.as_deref(),
        Some("other"),
        "no push target falls back to the upstream"
    );
    let tree = status_view::build(&status);

    let heading = line_of(&tree, "Unpushed to other (2)");
    assert_eq!(tree.line_nodes[heading].kind, NodeKind::Section);
    assert_eq!(tree.line_nodes[heading].node, "section:unpushed");
    assert!(
        has_token(&tree, heading, 0, "Unpushed to other".len(), "heading"),
        "the section title takes the heading token"
    );
    assert!(
        has_token(
            &tree,
            heading,
            "Unpushed to other".len() + 1,
            "(2)".len(),
            "muted"
        ),
        "the count suffix is muted"
    );

    let short = |rev: &str| tmp.git(&["rev-parse", "--short", rev]).trim().to_string();
    assert_eq!(
        tree.lines[heading + 1],
        format!("  {} third", short("HEAD"))
    );
    assert_eq!(
        tree.lines[heading + 2],
        format!("  {} second", short("HEAD~1"))
    );
    let oid = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();
    assert_eq!(
        tree.line_nodes[heading + 1].node,
        format!("unpushed/{oid}"),
        "the row identity is the commit, not its position"
    );
}

/// T059 A1: a configured push target is the unpushed baseline even when it
/// differs from the upstream.
#[test]
fn unpushed_section_compares_against_the_push_target() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .commit("second", [("g.txt", TEN_LINES)])
        .commit("third", [("h.txt", TEN_LINES)])
        .build();
    tmp.git(&["branch", "other", "HEAD~2"]);
    tmp.git(&["branch", "--set-upstream-to=other", "main"]);
    tmp.git(&["remote", "add", "fork", "."]);
    tmp.git(&["fetch", "fork"]);
    tmp.git(&["update-ref", "refs/remotes/fork/main", "HEAD~1"]);
    tmp.git(&["config", "branch.main.pushRemote", "fork"]);

    let status = repo.status().expect("status");
    assert_eq!(status.upstream.as_deref(), Some("other"));
    assert_eq!(
        status.baseline.as_deref(),
        Some("fork/main"),
        "the push target overrides the upstream baseline"
    );
    let tree = status_view::build(&status);

    let heading = line_of(&tree, "Unpushed to fork/main (1)");
    assert_eq!(tree.line_nodes[heading].node, "section:unpushed");
    let short = |rev: &str| tmp.git(&["rev-parse", "--short", rev]).trim().to_string();
    assert_eq!(
        tree.lines[heading + 1],
        format!("  {} third", short("HEAD"))
    );
    let rows: Vec<&str> = tree
        .nodes
        .iter()
        .filter(|node| node.id.starts_with("unpushed/"))
        .map(|node| node.id.as_str())
        .collect();
    let oid = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();
    assert_eq!(
        rows,
        vec![format!("unpushed/{oid}")],
        "only the commit the push target lacks is unpushed: {:?}",
        tree.lines
    );
}

/// A2: the recent section lists HEAD's newest commits below the header.
#[test]
fn recent_section_lists_a_short_commit_history() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .commit("second", [("g.txt", TEN_LINES)])
        .build();
    let tree = status_view::build(&repo.status().expect("status"));
    let heading = line_of(&tree, "Recent commits (2)");
    assert_eq!(tree.line_nodes[heading].node, "section:recent");

    let short = |rev: &str| tmp.git(&["rev-parse", "--short", rev]).trim().to_string();
    assert_eq!(
        tree.lines[heading + 1],
        format!("  {} second", short("HEAD"))
    );
    assert_eq!(
        tree.lines[heading + 2],
        format!("  {} init", short("HEAD~1"))
    );
}

/// A2: Recent and Unpushed commit rows carry the structured commit identity
/// (`NodeKind::Commit` plus the full oid), not only display text, so navigation
/// is keyed by the commit rather than the row position.
#[test]
fn status_commit_rows_carry_their_commit_identity() {
    let (tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .commit("second", [("g.txt", TEN_LINES)])
        .build();
    tmp.git(&["branch", "base", "HEAD~1"]);
    tmp.git(&["branch", "--set-upstream-to=base", "main"]);

    let tree = status_view::build(&repo.status().expect("status"));
    let oid = |rev: &str| tmp.git(&["rev-parse", rev]).trim().to_string();
    let identities = |section: &str| -> Vec<String> {
        tree.line_nodes
            .iter()
            .filter(|line| {
                line.kind == NodeKind::Commit && line.section.as_deref() == Some(section)
            })
            .map(|line| {
                tree.node(&line.node)
                    .expect("commit row node")
                    .commit
                    .clone()
                    .unwrap_or_else(|| panic!("{section} commit row has no commit identity"))
            })
            .collect()
    };
    assert_eq!(
        identities("recent"),
        vec![oid("HEAD"), oid("HEAD~1")],
        "the recent rows name their own commits"
    );
    assert_eq!(
        identities("unpushed"),
        vec![oid("HEAD")],
        "the unpushed row names its commit"
    );
}

/// A1: Enter (`common.visit`) on a status commit row opens the revision view
/// for that row's oid, on the Recent list and the Unpushed section alike.
#[test]
fn enter_on_a_status_commit_row_opens_its_revision_view() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .commit("second", [("g.txt", TEN_LINES)])
        .build();
    tmp.git(&["branch", "base", "HEAD~1"]);
    tmp.git(&["branch", "--set-upstream-to=base", "main"]);

    let (mut test, _initial) = TestSession::open_status(&tmp, Profile::Vim);
    test.ack();
    let oid = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();
    let short = &oid[..oid.len().min(8)];

    for section in ["recent", "unpushed"] {
        test.focus("v1");
        let line = test
            .tree()
            .line_nodes
            .iter()
            .position(|line| {
                line.kind == NodeKind::Commit && line.section.as_deref() == Some(section)
            })
            .unwrap_or_else(|| panic!("no {section} commit row"));
        let outcome = test.invoke_at("common.visit", Cursor { line, column: 0 });
        assert!(
            outcome.effects.iter().any(|effect| matches!(
                effect,
                Effect::PushView { descriptor }
                    if descriptor.kind == ViewKind::Other("revision".to_string())
            )),
            "the {section} row opens a revision view: {:?}",
            outcome.effects
        );
        let (render, _) = outcome.opened.first().expect("an opened revision view");
        let text = render.text.as_ref().expect("the revision view text");
        assert_eq!(
            text[0],
            format!("Revision {short}"),
            "the {section} row oid"
        );
    }
}

/// A3: no-upstream, detached and unborn repositories render labeled fallbacks
/// with no invented ref and no commit rows.
#[test]
fn commit_sections_label_repositories_without_a_comparison() {
    let no_upstream =
        |repo: &magit_lsp::git::GitRepo| status_view::build(&repo.status().expect("status"));

    let (_tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .build();
    let status = repo.status().expect("status");
    assert!(
        status.baseline.is_none(),
        "no push target and no upstream leaves no baseline"
    );
    let tree = status_view::build(&status);
    let fallback = line_of(&tree, "Unpushed (no upstream)");
    assert!(
        has_token(&tree, fallback, 0, "Unpushed".len(), "heading"),
        "the fallback title takes the heading token"
    );
    assert!(
        has_token(
            &tree,
            fallback,
            "Unpushed".len() + 1,
            "(no upstream)".len(),
            "muted"
        ),
        "the fallback label is muted"
    );
    assert!(tree
        .lines
        .iter()
        .all(|line| !line.starts_with("Unpushed to ")));
    assert!(
        tree.lines.iter().all(|line| !line.starts_with("Pushed")),
        "no baseline means no pushed section and no invented ref: {:?}",
        tree.lines
    );
    assert!(tree
        .nodes
        .iter()
        .all(|node| !node.id.starts_with("pushed/")));

    let (_tmp, repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .detached()
        .build();
    let tree = no_upstream(&repo);
    assert!(
        tree.lines
            .iter()
            .any(|line| line == "Unpushed (detached HEAD)"),
        "detached fallback: {:?}",
        tree.lines
    );
    assert!(tree
        .nodes
        .iter()
        .all(|node| !node.id.starts_with("unpushed/")));
    assert!(tree.lines.iter().all(|line| !line.starts_with("Pushed")));
    assert!(tree
        .nodes
        .iter()
        .all(|node| !node.id.starts_with("pushed/")));

    let (_tmp, repo) = init_unborn_repo();
    let tree = no_upstream(&repo);
    assert!(
        tree.lines
            .iter()
            .any(|line| line == "Unpushed (unborn branch)"),
        "unborn fallback: {:?}",
        tree.lines
    );
    assert!(tree
        .lines
        .iter()
        .any(|line| line == "Recent commits (no commits)"));
    assert!(tree
        .nodes
        .iter()
        .all(|node| !node.id.starts_with("unpushed/") && !node.id.starts_with("recent/")));
    assert!(tree.lines.iter().all(|line| !line.starts_with("Pushed")));
    assert!(tree
        .nodes
        .iter()
        .all(|node| !node.id.starts_with("pushed/")));
}

/// T060 A1: the unpushed section renders the newest twenty commits directly and
/// puts the older ones behind a lazy `More` group that expands on demand.
#[test]
fn unpushed_section_shows_the_newest_twenty_with_a_lazy_more_group() {
    let mut fixture = RepoFixture::new();
    for index in 0..22 {
        fixture = fixture.commit(&format!("c{index}"), [(format!("f{index}.txt"), TEN_LINES)]);
    }
    let (tmp, repo) = fixture.build();
    tmp.git(&["branch", "other", "HEAD~21"]);
    tmp.git(&["branch", "--set-upstream-to=other", "main"]);

    let mut view = StatusView::loading_with_branch(repo, "main");
    let fresh = view.acquire_fresh_state().unwrap();
    assert!(view.install_fresh_state(fresh));
    let ctx = Ctx {
        viewport: Viewport::default(),
        pending: &[],
    };
    let closed = view.render(&ctx);
    let short = |rev: &str| tmp.git(&["rev-parse", "--short", rev]).trim().to_string();

    let heading = line_of(&closed, "Unpushed to other (21)");
    assert_eq!(closed.line_nodes[heading].node, "section:unpushed");
    assert_eq!(
        closed.lines[heading + 1],
        format!("  {} c21", short("HEAD")),
        "the newest commit opens with the section"
    );
    assert_eq!(
        closed.lines[heading + 20],
        format!("  {} c2", short("HEAD~19")),
        "the twentieth newest commit is the last direct row"
    );
    let oldest = format!("  {} c1", short("HEAD~20"));
    assert!(
        closed.lines.iter().all(|line| line != &oldest),
        "the oldest commit stays behind the More group: {:?}",
        closed.lines
    );
    let more = line_of(&closed, "More (1)");
    assert_eq!(closed.line_nodes[more].node, "section:unpushed:more");
    assert!(
        closed
            .node("section:unpushed:more")
            .unwrap()
            .children
            .is_empty(),
        "the More group starts closed"
    );

    assert!(view.set_visibility(
        &closed,
        Some(more),
        VisibilityCommand::Show { recursive: false }
    ));
    let open = view.render(&ctx);
    assert!(
        open.lines.iter().any(|line| line == &oldest),
        "expanding the More group reveals the older commit: {:?}",
        open.lines
    );
    assert_eq!(
        open.node("section:unpushed:more").unwrap().children.len(),
        1
    );
}

/// T060 A2: the pushed section renders closed in a new view and only loads its
/// capped rows when expanded.
#[test]
fn pushed_section_starts_closed_and_loads_a_limited_list_lazily() {
    let mut fixture = RepoFixture::new();
    for index in 0..22 {
        fixture = fixture.commit(&format!("c{index}"), [(format!("f{index}.txt"), TEN_LINES)]);
    }
    let (tmp, repo) = fixture.build();
    tmp.git(&["branch", "base", "HEAD~21"]);
    tmp.git(&["branch", "--set-upstream-to=base", "main"]);
    tmp.git(&["remote", "add", "fork", "."]);
    tmp.git(&["fetch", "fork"]);
    tmp.git(&["update-ref", "refs/remotes/fork/main", "HEAD"]);
    tmp.git(&["config", "branch.main.pushRemote", "fork"]);

    let status = repo.status().expect("status");
    assert_eq!(status.baseline.as_deref(), Some("fork/main"));
    assert_eq!(
        status.pushed.len(),
        20,
        "the pushed read enforces the section limit"
    );

    let mut view = StatusView::loading_with_branch(repo, "main");
    let fresh = view.acquire_fresh_state().unwrap();
    assert!(view.install_fresh_state(fresh));
    let ctx = Ctx {
        viewport: Viewport::default(),
        pending: &[],
    };
    let closed = view.render(&ctx);
    let heading = line_of(&closed, "Pushed to fork/main (20)");
    assert_eq!(closed.line_nodes[heading].node, "section:pushed");
    assert!(
        closed.node("section:pushed").unwrap().children.is_empty(),
        "a new view renders the pushed section closed"
    );
    assert!(
        closed
            .nodes
            .iter()
            .all(|node| !node.id.starts_with("pushed/")),
        "a closed pushed section has no rows"
    );

    assert!(view.set_visibility(
        &closed,
        Some(heading),
        VisibilityCommand::Show { recursive: false }
    ));
    let open = view.render(&ctx);
    let rows = open
        .nodes
        .iter()
        .filter(|node| node.id.starts_with("pushed/"))
        .count();
    assert_eq!(rows, 20, "the section limit caps the rendered rows");
    let head_oid = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();
    assert!(
        open.node(&format!("pushed/{head_oid}")).is_some(),
        "expanding the pushed section renders its rows"
    );
    let oldest_oid = tmp.git(&["rev-parse", "HEAD~20"]).trim().to_string();
    assert!(
        open.node(&format!("pushed/{oldest_oid}")).is_none(),
        "the commit beyond the limit is not rendered"
    );
}

/// T061 A1: the unpulled section renders closed in a new view, loads its
/// capped rows when expanded, and stays empty when the baseline equals the
/// upstream.
#[test]
fn unpulled_section_starts_closed_and_loads_a_limited_list_lazily() {
    let mut fixture = RepoFixture::new();
    for index in 0..22 {
        fixture = fixture.commit(&format!("c{index}"), [(format!("f{index}.txt"), TEN_LINES)]);
    }
    let (tmp, repo) = fixture.build();
    // The upstream carries every commit; the push destination lags behind it.
    tmp.git(&["branch", "up", "HEAD"]);
    tmp.git(&["branch", "--set-upstream-to=up", "main"]);
    tmp.git(&["remote", "add", "fork", "."]);
    tmp.git(&["fetch", "fork"]);
    tmp.git(&["update-ref", "refs/remotes/fork/main", "HEAD~21"]);
    tmp.git(&["config", "branch.main.pushRemote", "fork"]);

    let status = repo.status().expect("status");
    assert_eq!(status.baseline.as_deref(), Some("fork/main"));
    assert_eq!(
        status.unpulled.len(),
        20,
        "the unpulled read enforces the section limit"
    );

    let mut view = StatusView::loading_with_branch(repo, "main");
    let fresh = view.acquire_fresh_state().unwrap();
    assert!(view.install_fresh_state(fresh));
    let ctx = Ctx {
        viewport: Viewport::default(),
        pending: &[],
    };
    let closed = view.render(&ctx);
    let heading = line_of(&closed, "Unpulled from up (20)");
    assert_eq!(closed.line_nodes[heading].node, "section:unpulled");
    assert!(
        closed.node("section:unpulled").unwrap().children.is_empty(),
        "a new view renders the unpulled section closed"
    );
    assert!(
        closed
            .nodes
            .iter()
            .all(|node| !node.id.starts_with("unpulled/")),
        "a closed unpulled section has no rows"
    );

    assert!(view.set_visibility(
        &closed,
        Some(heading),
        VisibilityCommand::Show { recursive: false }
    ));
    let open = view.render(&ctx);
    let rows = open
        .nodes
        .iter()
        .filter(|node| node.id.starts_with("unpulled/"))
        .count();
    assert_eq!(rows, 20, "the section limit caps the rendered rows");
    let head_oid = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();
    assert!(
        open.node(&format!("unpulled/{head_oid}")).is_some(),
        "expanding the unpulled section renders its rows"
    );
    let oldest_oid = tmp.git(&["rev-parse", "HEAD~20"]).trim().to_string();
    assert!(
        open.node(&format!("unpulled/{oldest_oid}")).is_none(),
        "the commit beyond the limit is not rendered"
    );

    // With no separate push destination the baseline is the upstream, so the
    // section stays empty even when the upstream is ahead of HEAD.
    let (plain_tmp, plain_repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .commit("second", [("g.txt", TEN_LINES)])
        .build();
    plain_tmp.git(&["branch", "base", "HEAD"]);
    plain_tmp.git(&["branch", "--set-upstream-to=base", "main"]);
    plain_tmp.git(&["reset", "--hard", "HEAD~1"]);
    let plain = plain_repo.status().expect("status");
    assert_eq!(plain.baseline.as_deref(), Some("base"));
    assert!(
        plain.unpulled.is_empty(),
        "equal baseline and upstream render no unpulled commits"
    );
    let tree = status_view::build(&plain);
    assert!(
        tree.lines
            .iter()
            .all(|line| !line.starts_with("Unpulled from ")),
        "no phantom unpulled section: {:?}",
        tree.lines
    );
}

/// T060 A3: fold choices for the unpushed More group and the pushed section
/// survive a refresh.
#[test]
fn unpushed_and_pushed_fold_choices_survive_a_refresh() {
    // Unpushed: expanding the More group is a user choice that a refresh keeps.
    let mut fixture = RepoFixture::new();
    for index in 0..22 {
        fixture = fixture.commit(&format!("c{index}"), [(format!("f{index}.txt"), TEN_LINES)]);
    }
    let (tmp, repo) = fixture.build();
    tmp.git(&["branch", "other", "HEAD~21"]);
    tmp.git(&["branch", "--set-upstream-to=other", "main"]);

    let mut view = StatusView::loading_with_branch(repo, "main");
    let fresh = view.acquire_fresh_state().unwrap();
    assert!(view.install_fresh_state(fresh));
    let ctx = Ctx {
        viewport: Viewport::default(),
        pending: &[],
    };
    let closed = view.render(&ctx);
    let more = line_of(&closed, "More (1)");
    assert!(view.set_visibility(
        &closed,
        Some(more),
        VisibilityCommand::Show { recursive: false }
    ));
    view.on_refresh().unwrap();
    let refreshed = view.render(&ctx);
    let oldest_oid = tmp.git(&["rev-parse", "HEAD~20"]).trim().to_string();
    assert!(
        refreshed.node(&format!("unpushed/{oldest_oid}")).is_some(),
        "the expanded More group survives a refresh: {:?}",
        refreshed.lines
    );

    // Pushed: expanding the section is likewise kept across a refresh.
    let mut fixture = RepoFixture::new();
    for index in 0..4 {
        fixture = fixture.commit(&format!("p{index}"), [(format!("g{index}.txt"), TEN_LINES)]);
    }
    let (tmp, repo) = fixture.build();
    tmp.git(&["branch", "base", "HEAD~3"]);
    tmp.git(&["branch", "--set-upstream-to=base", "main"]);
    tmp.git(&["remote", "add", "fork", "."]);
    tmp.git(&["fetch", "fork"]);
    tmp.git(&["update-ref", "refs/remotes/fork/main", "HEAD"]);
    tmp.git(&["config", "branch.main.pushRemote", "fork"]);

    let mut view = StatusView::loading_with_branch(repo, "main");
    let fresh = view.acquire_fresh_state().unwrap();
    assert!(view.install_fresh_state(fresh));
    let closed = view.render(&ctx);
    let heading = line_of(&closed, "Pushed to fork/main (3)");
    assert!(
        closed
            .nodes
            .iter()
            .all(|node| !node.id.starts_with("pushed/")),
        "the pushed rows start closed: {:?}",
        closed.lines
    );
    assert!(view.set_visibility(
        &closed,
        Some(heading),
        VisibilityCommand::Show { recursive: false }
    ));
    view.on_refresh().unwrap();
    let refreshed = view.render(&ctx);
    let head_oid = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();
    assert!(
        refreshed.node(&format!("pushed/{head_oid}")).is_some(),
        "the expanded pushed section survives a refresh: {:?}",
        refreshed.lines
    );

    // Unpulled: expanding the closed section is likewise kept across a refresh.
    let mut fixture = RepoFixture::new();
    for index in 0..4 {
        fixture = fixture.commit(&format!("u{index}"), [(format!("h{index}.txt"), TEN_LINES)]);
    }
    let (tmp, repo) = fixture.build();
    tmp.git(&["branch", "up", "HEAD"]);
    tmp.git(&["branch", "--set-upstream-to=up", "main"]);
    tmp.git(&["remote", "add", "fork", "."]);
    tmp.git(&["fetch", "fork"]);
    tmp.git(&["update-ref", "refs/remotes/fork/main", "HEAD~3"]);
    tmp.git(&["config", "branch.main.pushRemote", "fork"]);

    let mut view = StatusView::loading_with_branch(repo, "main");
    let fresh = view.acquire_fresh_state().unwrap();
    assert!(view.install_fresh_state(fresh));
    let closed = view.render(&ctx);
    let heading = line_of(&closed, "Unpulled from up (3)");
    assert!(
        closed
            .nodes
            .iter()
            .all(|node| !node.id.starts_with("unpulled/")),
        "the unpulled rows start closed: {:?}",
        closed.lines
    );
    assert!(view.set_visibility(
        &closed,
        Some(heading),
        VisibilityCommand::Show { recursive: false }
    ));
    view.on_refresh().unwrap();
    let refreshed = view.render(&ctx);
    let head_oid = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();
    assert!(
        refreshed.node(&format!("unpulled/{head_oid}")).is_some(),
        "the expanded unpulled section survives a refresh: {:?}",
        refreshed.lines
    );
}
/// key-hint line above the header: `?`, the text-mode toggle and section
/// movement plus stage/unstage at file scope; hunk scope shows the hunk
/// stage/unstage keys; text mode shows only the exit key; a narrow viewport
/// drops stage/unstage first and never exceeds its width; the disabled
/// option renders no hint line at all.
#[test]
fn status_render_opens_with_a_context_sensitive_key_hint_line() {
    let (tmp, _repo) = RepoFixture::new()
        .commit("init", [("f.txt", TEN_LINES)])
        .modify_standard()
        .build();

    // File scope (also the no-cursor Plain fallback): the first open render
    // carries the full hint line above the header.
    let (mut test, initial) = TestSession::open_status(&tmp, Profile::Vim);
    let hint = initial.text.clone().expect("initial full text")[0].clone();
    for key in ["?", "ctrl+t", "n/p", "s stage", "u unstage"] {
        assert!(hint.contains(key), "file-scope hint shows {key}: {hint:?}");
    }
    assert_eq!(test.tree().lines[0], hint);

    // Hunk scope: an invoke at hunk content shows the hunk keys.
    let hunk = test
        .tree()
        .line_nodes
        .iter()
        .position(|line| line.kind == NodeKind::Hunk)
        .expect("a hunk line");
    test.invoke_at(
        "common.refresh",
        Cursor {
            line: hunk,
            column: 0,
        },
    );
    let hint = test.tree().lines[0].clone();
    assert!(
        hint.contains("stage hunk") && hint.contains("unstage hunk"),
        "hunk-scope hint shows hunk keys: {hint:?}"
    );

    // Text mode shows only the exit key: toggling sends metadata without
    // content (see text_mode), so a resize re-render publishes the exit hint.
    test.set_mode(ViewMode::Text);
    test.resize(Viewport::default());
    assert_eq!(test.tree().lines[0], "ctrl+t exit text mode");
    test.set_mode(ViewMode::Interactive);

    // A narrow viewport drops stage/unstage first and never exceeds width.
    test.resize(Viewport { cols: 40, rows: 24 });
    let hint = test.tree().lines[0].clone();
    assert!(
        hint.chars().count() <= 40,
        "hint fits the viewport: {hint:?}"
    );
    assert!(
        !hint.contains("stage"),
        "narrow hint drops stage/unstage: {hint:?}"
    );
    assert!(hint.contains('?'), "narrow hint keeps dispatch: {hint:?}");

    // The disabled option renders no hint line (no blank placeholder).
    test.session.set_status_key_hints(false);
    test.refresh();
    assert!(
        test.tree().lines[0].starts_with("Head: "),
        "disabled hints render no line: {:?}",
        test.tree().lines[0]
    );
}
