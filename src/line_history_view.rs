//! Server-rendered list of commits that touched a file's line range.
//!
//! Like [`crate::reflog_view::ReflogView`], repository access happens when the
//! view is created or refreshed; rendering reads only the cached
//! [`crate::git::LineHistoryEntry`] values. Each row is a commit node carrying
//! the entry's commit, so the existing `common.confirm` opens the revision view
//! for it. The path and line range are display coordinates, never an identity.

use crate::git::{GitRepo, LineHistoryEntry};
use crate::tree::{LineNode, Node, NodeKind, Tree};
use crate::view::{Ctx, Scope, View, ViewKind};
use crate::Result;

/// A read-only view of the commits that touched a file's line range.
pub struct LineHistoryView {
    repo: GitRepo,
    path: String,
    start: u64,
    end: u64,
    entries: Vec<LineHistoryEntry>,
}

impl LineHistoryView {
    /// Create the view, loading the range's history once.
    pub fn new(repo: GitRepo, path: &str, start: u64, end: u64) -> Result<Self> {
        let entries = repo.line_history(path, start, end)?;
        Ok(Self {
            repo,
            path: path.to_string(),
            start,
            end,
            entries,
        })
    }

    /// The cached history entries this view renders.
    pub fn entries(&self) -> &[LineHistoryEntry] {
        &self.entries
    }
}

impl View for LineHistoryView {
    fn kind(&self) -> ViewKind {
        ViewKind::Other("line-history".to_string())
    }
    fn title(&self) -> String {
        format!("Line history {}", self.path)
    }
    fn scope(&self) -> Scope {
        // The line-history view exposes no commands of its own, so it shares the
        // refs scope and its keymap; `common` supplies confirm, refresh and quit.
        Scope::new("refs")
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
    fn render(&mut self, _ctx: &Ctx<'_>) -> Tree {
        render(&self.path, self.start, self.end, &self.entries)
    }
    fn on_refresh(&mut self) -> Result<()> {
        // The commits touching a range can change when history is rewritten, so
        // re-read on refresh rather than trusting the cached list.
        self.entries = self.repo.line_history(&self.path, self.start, self.end)?;
        Ok(())
    }
}

fn render(path: &str, start: u64, end: u64, entries: &[LineHistoryEntry]) -> Tree {
    let mut tree = empty_tree();
    push_line(
        &mut tree,
        "line-history:header",
        NodeKind::Header,
        &format!("Line history {path}:{start}-{end}"),
    );
    if entries.is_empty() {
        push_line(
            &mut tree,
            "line-history:message",
            NodeKind::Message,
            "No history for this line range",
        );
        return tree;
    }
    for (index, entry) in entries.iter().enumerate() {
        let id = format!("line-history:entry:{index}:{}", entry.oid);
        let line = tree.lines.len();
        tree.lines
            .push(format!("  {} {}", short(&entry.oid), entry.subject));
        tree.line_nodes.push(LineNode::new(&id, NodeKind::Commit));

        let mut node = Node::new(&id, NodeKind::Commit, entry.subject.clone(), line);
        node.commit = Some(entry.oid.clone());
        tree.nodes.push(node);
    }
    tree
}

fn short(oid: &str) -> &str {
    &oid[..oid.len().min(8)]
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
