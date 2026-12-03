//! Server-rendered `git cherry` list between an upstream and a head ref.
//!
//! Like [`crate::refs_view::RefsView`], repository access happens when the view
//! is created or refreshed; rendering reads only the cached
//! [`crate::git::CherryEntry`] values. Each entry row is a commit node carrying
//! the full object ID, so `common.confirm` opens the revision view by identity.
//! The `+`/`-` marker is a display label: `+` means the patch is missing
//! upstream, `-` means an equivalent patch is already there.

use crate::git::{CherryEntry, GitRepo};
use crate::tree::{LineNode, Node, NodeKind, Tree};
use crate::view::{Ctx, Scope, View, ViewKind};
use crate::Result;

/// A read-only view of the commits `git cherry` reports.
pub struct CherryView {
    repo: GitRepo,
    upstream: Option<String>,
    head: Option<String>,
    entries: Vec<CherryEntry>,
}

impl CherryView {
    /// Create the view, loading `git cherry` once.
    ///
    /// `upstream` and `head` are optional refs; Git uses the current branch's
    /// upstream and `HEAD` when either is absent.
    pub fn new(repo: GitRepo, upstream: Option<String>, head: Option<String>) -> Result<Self> {
        let entries = repo.cherry(upstream.as_deref(), head.as_deref())?;
        Ok(Self {
            repo,
            upstream,
            head,
            entries,
        })
    }

    /// The cached cherry entries this view renders.
    pub fn entries(&self) -> &[CherryEntry] {
        &self.entries
    }
}

impl View for CherryView {
    fn kind(&self) -> ViewKind {
        ViewKind::Other("cherries".to_string())
    }
    fn title(&self) -> String {
        "Cherries".to_string()
    }
    fn scope(&self) -> Scope {
        // The cherry view exposes no commands of its own, so it shares the refs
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
        // The refs being compared can move, so re-read on refresh.
        self.entries = self
            .repo
            .cherry(self.upstream.as_deref(), self.head.as_deref())?;
        Ok(())
    }
}

fn render(entries: &[CherryEntry]) -> Tree {
    let mut tree = empty_tree();
    push_line(&mut tree, "cherries:header", NodeKind::Header, "Cherries");
    if entries.is_empty() {
        push_line(
            &mut tree,
            "cherries:message",
            NodeKind::Message,
            "No commits",
        );
        return tree;
    }
    for (index, entry) in entries.iter().enumerate() {
        let id = format!("cherries:entry:{index}:{}", entry.oid);
        let line = tree.lines.len();
        let marker = if entry.patch_equivalent { "-" } else { "+" };
        tree.lines.push(format!(
            "  {marker} {} {}",
            short(&entry.oid),
            entry.subject
        ));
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
