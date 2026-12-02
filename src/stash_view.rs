//! Server-rendered list of the repository's stash entries.
//!
//! Like [`crate::reflog_view::ReflogView`], repository access happens when the
//! view is created or refreshed; rendering reads only the cached
//! [`crate::git::StashEntry`] values. Each entry row is a commit node carrying
//! the stash commit, so the existing `common.confirm` opens the revision view
//! for it. The positional name (`stash@{n}`) is a display label, never an
//! identity.

use crate::git::{GitRepo, StashEntry};
use crate::tree::{LineNode, Node, NodeKind, Tree};
use crate::view::{Ctx, Scope, View, ViewKind};
use crate::Result;

/// A read-only view of the repository's stash list.
pub struct StashView {
    repo: GitRepo,
    entries: Vec<StashEntry>,
}

impl StashView {
    /// Create the view, loading the stash list once.
    pub fn new(repo: GitRepo) -> Result<Self> {
        let entries = repo.list_stashes()?;
        Ok(Self { repo, entries })
    }

    /// The cached stash entries this view renders.
    pub fn entries(&self) -> &[StashEntry] {
        &self.entries
    }
}

impl View for StashView {
    fn kind(&self) -> ViewKind {
        ViewKind::Other("stash".to_string())
    }
    fn title(&self) -> String {
        "Stashes".to_string()
    }
    fn scope(&self) -> Scope {
        // The stash list exposes no commands of its own, so it shares the refs
        // scope and its keymap; `common` supplies confirm, refresh and quit.
        Scope::new("refs")
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
    fn render(&mut self, _ctx: &Ctx<'_>) -> Tree {
        render(&self.entries)
    }
    fn on_refresh(&mut self) -> Result<()> {
        // Entries are prepended by a new stash and renumbered by a drop, so
        // re-read on refresh.
        self.entries = self.repo.list_stashes()?;
        Ok(())
    }
}

fn render(entries: &[StashEntry]) -> Tree {
    let mut tree = empty_tree();
    push_line(&mut tree, "stash:header", NodeKind::Header, "Stashes");
    if entries.is_empty() {
        push_line(&mut tree, "stash:message", NodeKind::Message, "No stashes");
        return tree;
    }
    for entry in entries {
        // Identity is the stash commit, never the `stash@{n}` position, so a
        // refresh that adds or drops entries keeps every surviving row stable.
        let id = format!("stash:entry:{}", entry.commit);
        let line = tree.lines.len();
        tree.lines
            .push(format!("  {}: {}", entry.name, entry.message));
        tree.line_nodes.push(LineNode::new(&id, NodeKind::Commit));

        let mut node = Node::new(&id, NodeKind::Commit, entry.name.clone(), line);
        node.commit = Some(entry.commit.clone());
        tree.nodes.push(node);
    }
    tree
}

fn empty_tree() -> Tree {
    Tree {
        version: 0,
        lines: Vec::new(),
        nodes: Vec::new(),
        line_nodes: Vec::new(),
        tokens: Vec::new(),
        symbols: Vec::new(),
        links: Vec::new(),
    }
}

fn push_line(tree: &mut Tree, id: &str, kind: NodeKind, text: &str) {
    let line = tree.lines.len();
    tree.lines.push(text.to_string());
    tree.line_nodes.push(LineNode::new(id, kind));
    tree.nodes.push(Node::new(id, kind, text, line));
}
