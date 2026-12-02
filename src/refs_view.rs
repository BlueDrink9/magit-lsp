//! Server-rendered list of the repository's branches, remotes and tags.
//!
//! Like [`crate::revision_view::RevisionView`], repository access happens when
//! the view is created or refreshed; rendering reads only the cached
//! [`crate::git::RefEntry`] values. Each ref row is a commit node so the
//! existing `common.confirm` opens the revision view for that ref's commit.

use crate::git::{GitRepo, RefEntry};
use crate::tree::{LineNode, Node, NodeKind, Tree};
use crate::view::{Ctx, Scope, View, ViewKind};
use crate::Result;

/// A read-only view of the repository's refs.
pub struct RefsView {
    repo: GitRepo,
    refs: Vec<RefEntry>,
}

impl RefsView {
    /// Create the view, loading the repository's refs once.
    pub fn new(repo: GitRepo) -> Result<Self> {
        let refs = repo.ref_details()?;
        Ok(Self { repo, refs })
    }

    /// The cached refs this view renders.
    pub fn refs(&self) -> &[RefEntry] {
        &self.refs
    }
}

impl View for RefsView {
    fn kind(&self) -> ViewKind {
        ViewKind::Other("refs".to_string())
    }
    fn title(&self) -> String {
        "Refs".to_string()
    }
    fn scope(&self) -> Scope {
        Scope::new("refs")
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
    fn render(&mut self, _ctx: &Ctx<'_>) -> Tree {
        render(&self.refs)
    }
    fn on_refresh(&mut self) -> Result<()> {
        // Ref names and the commits they point at can move, so refs are
        // re-read on refresh unlike a fixed object ID.
        self.refs = self.repo.ref_details()?;
        Ok(())
    }
}

/// The ref namespace groups the view shows, in display order.
const GROUPS: &[(&str, &str)] = &[
    ("heads", "Branches"),
    ("remotes", "Remotes"),
    ("tags", "Tags"),
];

fn render(refs: &[RefEntry]) -> Tree {
    let mut tree = empty_tree();
    push_line(&mut tree, "refs:header", NodeKind::Header, "Refs");
    if refs.is_empty() {
        push_line(&mut tree, "refs:message", NodeKind::Message, "No refs");
        return tree;
    }
    for (namespace, title) in GROUPS {
        let prefix = format!("refs/{namespace}/");
        let entries: Vec<&RefEntry> = refs
            .iter()
            .filter(|entry| entry.full_name.starts_with(&prefix))
            .collect();
        if !entries.is_empty() {
            group_nodes(&mut tree, namespace, title, &entries);
        }
    }
    tree
}

fn group_nodes(tree: &mut Tree, namespace: &str, title: &str, entries: &[&RefEntry]) {
    let id = format!("refs:section:{namespace}");
    let line = tree.lines.len();
    tree.lines.push(format!("  {title}"));
    let mut entry = LineNode::new(&id, NodeKind::Section);
    entry.section = Some(namespace.to_string());
    tree.line_nodes.push(entry);

    let index = tree.nodes.len();
    let mut section = Node::new(&id, NodeKind::Section, title, line);
    section.section = Some(namespace.to_string());
    tree.nodes.push(section);

    let mut children = Vec::new();
    for (offset, info) in entries.iter().enumerate() {
        let row_id = format!("{id}:{offset}:{}", info.name);
        let line = tree.lines.len();
        tree.lines.push(format!("    {}", info.name));
        let mut entry = LineNode::new(&row_id, NodeKind::Commit);
        entry.section = Some(namespace.to_string());
        tree.line_nodes.push(entry);

        let mut node = Node::new(&row_id, NodeKind::Commit, info.name.clone(), line);
        node.section = Some(namespace.to_string());
        node.commit = Some(info.oid.clone());
        tree.nodes.push(node);
        children.push(row_id);
    }
    let end_line = tree.lines.len().saturating_sub(1);
    tree.nodes[index].end_line = end_line;
    tree.nodes[index].children = children;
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
