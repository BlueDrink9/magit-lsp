//! Server-rendered structured detail for one revision.
//!
//! Like [`crate::log_view::LogView`]'s page, repository access happens when the
//! view is created or refreshed; rendering reads only the cached
//! [`crate::git::RevisionData`].

use crate::git::{GitRepo, RevisionData};
use crate::patch::FileDiff;
use crate::revision_data::RevisionDataCache;
use crate::tree::{LineNode, Node, NodeKind, Tree};
use crate::view::{Ctx, Scope, View, ViewKind};
use crate::Result;

/// A read-only view of one commit's message body and per-file diffs.
pub struct RevisionView {
    oid: String,
    cache: RevisionDataCache,
}

impl RevisionView {
    /// Create the view for `oid`, loading its detail once.
    pub fn new(repo: GitRepo, oid: &str) -> Result<Self> {
        let mut cache = RevisionDataCache::new(repo);
        cache.load(oid)?;
        Ok(Self {
            oid: oid.to_string(),
            cache,
        })
    }

    /// The full object ID whose detail this view renders.
    pub fn oid(&self) -> &str {
        &self.oid
    }

    /// The cached detail, if it has been loaded.
    pub fn data(&self) -> Option<&RevisionData> {
        self.cache.data()
    }

    /// The authoritative tree for the cached revision.
    fn revision_tree(&self) -> Tree {
        match self.cache.data() {
            Some(data) => render(data),
            None => message_tree("Revision detail is unavailable"),
        }
    }
}

impl View for RevisionView {
    fn kind(&self) -> ViewKind {
        ViewKind::Other("revision".to_string())
    }
    fn title(&self) -> String {
        format!("Revision {}", short(&self.oid))
    }
    fn scope(&self) -> Scope {
        Scope::new("revision")
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
    fn render(&mut self, _ctx: &Ctx<'_>) -> Tree {
        self.revision_tree()
    }
    fn on_refresh(&mut self) -> Result<()> {
        // The cache re-reads only when the revision changes; a fixed object ID
        // always names the same commit, so this is normally a no-op.
        let oid = self.oid.clone();
        self.cache.load(&oid)?;
        Ok(())
    }
}

fn short(oid: &str) -> &str {
    &oid[..oid.len().min(8)]
}

fn message_tree(text: &str) -> Tree {
    let mut tree = empty_tree();
    push_line(&mut tree, "revision:message", NodeKind::Message, text);
    tree
}

fn render(data: &RevisionData) -> Tree {
    let mut tree = empty_tree();
    let heading = format!("Revision {}", short(&data.oid));
    push_line(&mut tree, "revision:header", NodeKind::Header, &heading);
    push_line(
        &mut tree,
        "revision:author",
        NodeKind::Message,
        &format!("Author  {}", data.author),
    );
    push_line(
        &mut tree,
        "revision:date",
        NodeKind::Message,
        &format!("Date    {}", data.date),
    );

    blank(&mut tree, 0);
    for (index, line) in data.message.trim_end_matches('\n').lines().enumerate() {
        push_line(
            &mut tree,
            &format!("revision:message:{index}"),
            NodeKind::Message,
            line,
        );
    }

    for (index, file) in data.files.iter().enumerate() {
        blank(&mut tree, index + 1);
        file_nodes(&mut tree, file, index);
    }
    tree
}

fn file_nodes(tree: &mut Tree, file: &FileDiff, file_index: usize) {
    let file_id = format!("revision:file:{file_index}:{}", file.path);
    let line = tree.lines.len();
    tree.lines.push(format!("  {}", file.path));
    let mut entry = LineNode::new(&file_id, NodeKind::File);
    entry.section = Some("revision".to_string());
    entry.path = Some(file.path.clone());
    tree.line_nodes.push(entry);

    let index = tree.nodes.len();
    let mut file_node = Node::new(&file_id, NodeKind::File, file.path.clone(), line);
    file_node.section = Some("revision".to_string());
    file_node.path = Some(file.path.clone());
    tree.nodes.push(file_node);

    let mut children = Vec::new();
    for hunk in &file.hunks {
        children.push(hunk_nodes(tree, file, &file_id, hunk));
    }
    let end_line = tree.lines.len().saturating_sub(1);
    tree.nodes[index].end_line = end_line;
    tree.nodes[index].children = children;
}

fn hunk_nodes(
    tree: &mut Tree,
    file: &FileDiff,
    file_id: &str,
    hunk: &crate::patch::Hunk,
) -> String {
    let hunk_id = format!("{file_id}/hunk:{}", hunk.id);
    let line = tree.lines.len();
    tree.lines.push(format!(
        "    @@ -{},{} +{},{} @@",
        hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count
    ));
    let mut entry = LineNode::new(&hunk_id, NodeKind::Hunk);
    entry.section = Some("revision".to_string());
    entry.path = Some(file.path.clone());
    entry.hunk_id = Some(hunk.id.clone());
    entry.new_line = Some(hunk.new_start);
    tree.line_nodes.push(entry);

    let index = tree.nodes.len();
    let mut hunk_node = Node::new(&hunk_id, NodeKind::Hunk, "@@", line);
    hunk_node.section = Some("revision".to_string());
    hunk_node.path = Some(file.path.clone());
    hunk_node.hunk_id = Some(hunk.id.clone());
    hunk_node.new_line = Some(hunk.new_start);
    tree.nodes.push(hunk_node);

    let mut last_new = hunk.new_start;
    let children: Vec<String> = hunk
        .lines
        .iter()
        .enumerate()
        .map(|(offset, diff_line)| {
            let line = tree.lines.len();
            tree.lines
                .push(format!("      {}{}", diff_line.marker, diff_line.text));
            let id = format!("{hunk_id}/line:{offset}");

            let new_line = match diff_line.marker {
                '+' | ' ' => diff_line.new_no.unwrap_or(last_new),
                _ => last_new,
            };
            if matches!(diff_line.marker, '+' | ' ') {
                last_new = new_line;
            }

            let mut entry = LineNode::new(&id, NodeKind::Line);
            entry.section = Some("revision".to_string());
            entry.path = Some(file.path.clone());
            entry.hunk_id = Some(hunk.id.clone());
            entry.marker = Some(diff_line.marker);
            entry.line_index = Some(offset);
            entry.new_line = Some(new_line);
            entry.text = Some(diff_line.text.clone());
            tree.line_nodes.push(entry);

            let mut node = Node::new(&id, NodeKind::Line, diff_line.text.clone(), line);
            node.section = Some("revision".to_string());
            node.path = Some(file.path.clone());
            node.hunk_id = Some(hunk.id.clone());
            node.marker = Some(diff_line.marker);
            node.line_index = Some(offset);
            node.new_line = Some(new_line);
            tree.nodes.push(node);
            id
        })
        .collect();

    let end_line = tree.lines.len().saturating_sub(1);
    tree.nodes[index].end_line = end_line;
    tree.nodes[index].children = children;
    hunk_id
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

fn blank(tree: &mut Tree, index: usize) {
    let id = format!("revision:blank:{index}");
    tree.lines.push(String::new());
    tree.line_nodes.push(LineNode::new(&id, NodeKind::Blank));
    tree.nodes
        .push(Node::new(&id, NodeKind::Blank, "", tree.lines.len() - 1));
}
