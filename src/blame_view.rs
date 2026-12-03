//! Server-rendered annotation of a file's lines by the commits that last
//! changed them.
//!
//! Repository access happens when the view is created or refreshed; rendering
//! reads only the cached [`crate::git::BlameLine`] values. Each row is a commit
//! node carrying the blamed commit, so the existing `common.confirm` opens the
//! revision view for it. The path and revision are display coordinates, never
//! an identity.

use crate::git::{BlameLine, GitRepo};
use crate::tree::{LineNode, Node, NodeKind, Tree};
use crate::view::{Ctx, Scope, View, ViewKind};
use crate::Result;

/// A read-only view of the commits blamed for a file's lines.
pub struct BlameView {
    repo: GitRepo,
    path: String,
    revision: Option<String>,
    entries: Vec<BlameLine>,
}

impl BlameView {
    /// Create the view, loading the file's annotations once.
    pub fn new(repo: GitRepo, path: &str, revision: Option<&str>) -> Result<Self> {
        let entries = repo.blame(path, revision)?;
        Ok(Self {
            repo,
            path: path.to_string(),
            revision: revision.map(str::to_string),
            entries,
        })
    }

    /// The cached annotations this view renders.
    pub fn entries(&self) -> &[BlameLine] {
        &self.entries
    }
}

impl View for BlameView {
    fn kind(&self) -> ViewKind {
        ViewKind::Other("blame".to_string())
    }
    fn title(&self) -> String {
        format!("Blame {}", self.path)
    }
    fn scope(&self) -> Scope {
        // The blame view exposes no commands of its own, so it shares the refs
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
        render(&self.path, self.revision.as_deref(), &self.entries)
    }
    fn on_refresh(&mut self) -> Result<()> {
        // A blame annotation changes when the file or its history changes, so
        // re-read on refresh rather than trusting the cached list.
        self.entries = self.repo.blame(&self.path, self.revision.as_deref())?;
        Ok(())
    }
}

fn render(path: &str, revision: Option<&str>, entries: &[BlameLine]) -> Tree {
    let mut tree = empty_tree();
    let target = match revision {
        Some(revision) => format!("{path} at {revision}"),
        None => path.to_string(),
    };
    push_line(
        &mut tree,
        "blame:header",
        NodeKind::Header,
        &format!("Blame {target}"),
    );
    if entries.is_empty() {
        push_line(
            &mut tree,
            "blame:message",
            NodeKind::Message,
            "No blame for this file",
        );
        return tree;
    }
    for (index, entry) in entries.iter().enumerate() {
        let id = format!("blame:line:{index}:{}", entry.oid);
        let line = tree.lines.len();
        tree.lines.push(format!(
            "  {} {} {}  {}  {}",
            short(&entry.oid),
            entry.author,
            entry.date,
            entry.summary,
            entry.content
        ));
        tree.line_nodes.push(LineNode::new(&id, NodeKind::Commit));

        let mut node = Node::new(&id, NodeKind::Commit, entry.summary.clone(), line);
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
