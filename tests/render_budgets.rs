//! Render budgets (T095): structural size limits and informational full-render
//! timings across graded status fixtures. See
//! `docs/evidence/render-budgets.md` for the measurements and the limit
//! inventory. Timings are reported, never asserted.

use std::time::Instant;

use magit_lsp::config::Config;
use magit_lsp::git::{FileEntry, Status};
use magit_lsp::patch::Hunk;
use magit_lsp::status_view::build_with_limit;
use magit_lsp::tree::{NodeKind, Tree, Visibility, VisibilityState};
use magit_lsp_test_support::RepoFixture;

/// A status whose only rows are `count` untracked files, so the untracked
/// section body is exactly `count` rendered lines.
fn untracked_status(count: usize) -> Status {
    Status {
        repo_path: "/render-budgets".to_string(),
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
        unstaged: Vec::new(),
        untracked: (0..count)
            .map(|index| FileEntry {
                path: format!("untracked-{index:05}.txt"),
                status: "?".to_string(),
                orig_path: None,
                hunks: Vec::new(),
                mutation_identity: None,
            })
            .collect(),
        stashes: Vec::new(),
        unpushed: Vec::new(),
        pushed: Vec::new(),
        unpulled: Vec::new(),
        recent: Vec::new(),
    }
}

/// No file body needs hunks: the fixture only exercises row counts.
fn no_hunks(_section: &str, _file: &FileEntry) -> Vec<Hunk> {
    Vec::new()
}

/// Render `status` with the given per-section line limit.
fn render(status: &Status, limit: Option<usize>) -> Tree {
    build_with_limit(status, &Visibility::new(), limit, no_hunks)
}

/// Count the rendered rows owned by `section` (`<section>/<identity>` nodes).
fn rows(tree: &Tree, section: &str) -> usize {
    let prefix = format!("{section}/");
    tree.nodes
        .iter()
        .filter(|node| node.id.starts_with(&prefix))
        .count()
}

/// The single overflow row a summarized section renders.
fn overflow_lines(tree: &Tree) -> Vec<&str> {
    tree.lines
        .iter()
        .map(String::as_str)
        .filter(|line| line.ends_with("more lines: expand"))
        .collect()
}

/// A1: the default section cap renders a body at exactly 400 lines and replaces
/// anything larger with one overflow row naming the full body size.
#[test]
fn section_line_cap_truncates_bodies_at_the_default_limit() {
    let cap = Config::default().plain.max_section_lines as usize;
    assert_eq!(cap, 400, "documented default section cap");

    let at_cap = render(&untracked_status(cap), Some(cap));
    assert_eq!(
        rows(&at_cap, "untracked"),
        cap,
        "a body exactly at the cap renders every row"
    );
    assert!(
        overflow_lines(&at_cap).is_empty(),
        "a body at the cap is not summarized"
    );

    for count in [cap + 1, cap * 2, cap * 4] {
        let tree = render(&untracked_status(count), Some(cap));
        assert_eq!(
            rows(&tree, "untracked"),
            0,
            "{count} rows exceed the {cap}-line cap, so no file row renders"
        );
        assert_eq!(
            overflow_lines(&tree),
            vec![format!("{count} more lines: expand")],
            "one overflow row names the full {count}-line body"
        );
        assert_eq!(
            tree.node("section:untracked")
                .expect("untracked section")
                .children,
            vec!["section:untracked:overflow".to_string()],
            "the summarized section owns only its overflow row"
        );
    }
}

/// A1: the pushed and unpulled reads stop at 20 commits and the recent read at
/// 10, and the rendered sections show exactly those rows.
#[test]
fn commit_reads_stop_at_their_documented_limits() {
    let (tmp, repo) = RepoFixture::new()
        .commit("base", [("base.txt", "base\n")])
        .build();
    // Diverge two refs of 22 commits each so both cross-section reads overflow
    // their 20-commit caps: upstream (`pushed`'s far side) and push destination
    // (`unpulled`'s far side).
    tmp.git(&["checkout", "-b", "upstream"]);
    for index in 0..22 {
        tmp.git(&[
            "commit",
            "--allow-empty",
            "-m",
            &format!("upstream {index}"),
        ]);
    }
    tmp.git(&["checkout", "main"]);
    for index in 0..22 {
        tmp.git(&["commit", "--allow-empty", "-m", &format!("main {index}")]);
    }
    let push_tip = tmp.git(&["rev-parse", "HEAD"]).trim().to_string();
    tmp.git(&["branch", "--set-upstream-to=upstream", "main"]);
    tmp.git(&["remote", "add", "fork", "."]);
    tmp.git(&["fetch", "fork"]);
    tmp.git(&["update-ref", "refs/remotes/fork/main", &push_tip]);
    tmp.git(&["config", "branch.main.pushRemote", "fork"]);

    let status = repo.status().expect("status");
    assert_eq!(status.pushed.len(), 20, "pushed read stops at its cap");
    assert_eq!(status.unpulled.len(), 20, "unpulled read stops at its cap");
    assert_eq!(status.recent.len(), 10, "recent read stops at its cap");

    let mut visibility = Visibility::new();
    for section in ["pushed", "unpulled"] {
        visibility.set(format!("section:{section}"), VisibilityState::Expanded);
    }
    let tree = build_with_limit(&status, &visibility, None, no_hunks);
    assert_eq!(rows(&tree, "pushed"), 20, "pushed section renders its cap");
    assert_eq!(
        rows(&tree, "unpulled"),
        20,
        "unpulled section renders its cap"
    );
    assert_eq!(rows(&tree, "recent"), 10, "recent section renders its cap");
    assert!(
        tree.nodes
            .iter()
            .all(|node| node.kind != NodeKind::Section || !node.id.contains(":more")),
        "the capped reads leave no lazy More group to render"
    );
}

/// A2: report full-tree render timings for graded fixture sizes at the default
/// section cap. Informational only: no wall-clock value is asserted.
#[test]
fn full_render_timings_across_graded_fixture_sizes() {
    let cap = Config::default().plain.max_section_lines as usize;
    for count in [cap, cap * 2, cap * 4] {
        let status = untracked_status(count);
        let mut samples = Vec::new();
        for _ in 0..5 {
            let started = Instant::now();
            let tree = render(&status, Some(cap));
            samples.push(started.elapsed());
            let expected = if count > cap { 1 } else { count };
            assert_eq!(
                rows(&tree, "untracked") + overflow_lines(&tree).len(),
                expected,
                "render ran the documented cap path for {count} rows"
            );
        }
        samples.sort();
        eprintln!(
            "render-budgets untracked_rows={count} cap={cap} samples={samples:?} median={:?}",
            samples[samples.len() / 2]
        );
    }
}
