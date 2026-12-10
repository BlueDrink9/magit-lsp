//! Server-rendered list of a reflog, HEAD unless the view was opened for an
//! explicit ref.
//!
//! Like [`crate::refs_view::RefsView`], repository access happens when the view
//! is created or refreshed; rendering reads only the cached
//! [`crate::git::ReflogEntry`] values. Each entry row is a commit node carrying
//! the entry's commit, so the existing `common.confirm` opens the revision view
//! for it. The selector (`HEAD@{n}`) is a display label, never an identity.

use crate::git::{GitRepo, ReflogEntry};
use crate::tree::{LineNode, Node, NodeKind, Tree};
use crate::view::{Ctx, Scope, View, ViewKind};
use crate::Result;

/// A read-only view of a reflog.
pub struct ReflogView {
    repo: GitRepo,
    entries: Vec<ReflogEntry>,
    reference: Option<String>,
}

impl ReflogView {
    /// Create the view for HEAD, loading the reflog once.
    pub fn new(repo: GitRepo) -> Result<Self> {
        Self::load(repo, None)
    }

    /// Create the view for an explicit `reference`, loading its reflog once.
    pub fn new_for_ref(repo: GitRepo, reference: &str) -> Result<Self> {
        Self::load(repo, Some(reference.to_string()))
    }

    fn load(repo: GitRepo, reference: Option<String>) -> Result<Self> {
        let entries = read_entries(&repo, reference.as_deref())?;
        Ok(Self {
            repo,
            entries,
            reference,
        })
    }

    /// The cached reflog entries this view renders.
    pub fn entries(&self) -> &[ReflogEntry] {
        &self.entries
    }
}

/// Read the reflog for `reference`, or HEAD when it is `None`.
fn read_entries(repo: &GitRepo, reference: Option<&str>) -> Result<Vec<ReflogEntry>> {
    match reference {
        Some(reference) => repo.reflog_entries_for_ref(reference),
        None => repo.reflog_entries(),
    }
}

impl View for ReflogView {
    fn kind(&self) -> ViewKind {
        ViewKind::Other("reflog".to_string())
    }
    fn title(&self) -> String {
        "Reflog".to_string()
    }
    fn scope(&self) -> Scope {
        // The reflog exposes no commands of its own, so it shares the refs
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
        // New entries are prepended whenever the ref moves, so re-read on
        // refresh, keeping the ref this view follows.
        self.entries = read_entries(&self.repo, self.reference.as_deref())?;
        Ok(())
    }
}

fn render(entries: &[ReflogEntry]) -> Tree {
    let mut tree = empty_tree();
    push_line(&mut tree, "reflog:header", NodeKind::Header, "Reflog");
    if entries.is_empty() {
        push_line(
            &mut tree,
            "reflog:message",
            NodeKind::Message,
            "No reflog entries",
        );
        return tree;
    }
    for (index, entry) in entries.iter().enumerate() {
        let id = format!("reflog:entry:{index}:{}", entry.oid);
        let line = tree.lines.len();
        tree.lines.push(format!(
            "  {} {} {}",
            entry.selector,
            short(&entry.oid),
            entry.subject
        ));
        tree.line_nodes.push(LineNode::new(&id, NodeKind::Commit));

        let mut node = Node::new(&id, NodeKind::Commit, entry.selector.clone(), line);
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
