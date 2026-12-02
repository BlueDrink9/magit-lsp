//! Server-rendered structured diff for one revision range.
//!
//! Like [`crate::revision_view::RevisionView`], repository access happens when
//! the view is created or refreshed; rendering reads only the cached
//! [`crate::patch::FileDiff`] values.

use crate::git::GitRepo;
use crate::patch::{FileDiff, Hunk};
use crate::tree::{LineNode, Node, NodeKind, Tree};
use crate::view::{Ctx, Scope, View, ViewKind};
use crate::Result;

/// One range comparison: `from..to` or `from...to`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffRange {
    /// Left endpoint, as given by the caller.
    pub from: String,
    /// Right endpoint, as given by the caller.
    pub to: String,
    /// Compare against the merge base (`from...to`) instead of the endpoints.
    pub three_dot: bool,
}

impl DiffRange {
    /// The range in Git syntax, e.g. `HEAD~2..HEAD`.
    pub fn spec(&self) -> String {
        let separator = if self.three_dot { "..." } else { ".." };
        format!("{}{separator}{}", self.from, self.to)
    }
}

/// A read-only view of the per-file diffs between two endpoints.
pub struct DiffView {
    range: DiffRange,
    repo: GitRepo,
    files: Vec<FileDiff>,
}

impl DiffView {
    /// Create the view for `range`, loading its files once.
    pub fn new(repo: GitRepo, range: DiffRange) -> Result<Self> {
        let files = repo.range_diff(&range.from, &range.to, range.three_dot)?;
        Ok(Self { range, repo, files })
    }

    /// The range this view compares.
    pub fn range(&self) -> &DiffRange {
        &self.range
    }

    /// The cached per-file diffs.
    pub fn files(&self) -> &[FileDiff] {
        &self.files
    }
}

impl View for DiffView {
    fn kind(&self) -> ViewKind {
        ViewKind::Other("diff".to_string())
    }
    fn title(&self) -> String {
        format!("Diff {}", self.range.spec())
    }
    fn scope(&self) -> Scope {
        Scope::new("diff")
    }
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        Some(self)
    }
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
    fn render(&mut self, _ctx: &Ctx<'_>) -> Tree {
        render(&self.range, &self.files)
    }
    fn on_refresh(&mut self) -> Result<()> {
        // Ref names and the commits they point at can move, so a range is
        // re-read on refresh unlike a fixed object ID.
        self.files =
            self.repo
                .range_diff(&self.range.from, &self.range.to, self.range.three_dot)?;
        Ok(())
    }
}

fn render(range: &DiffRange, files: &[FileDiff]) -> Tree {
    let mut tree = empty_tree();
    push_line(
        &mut tree,
        "diff:header",
        NodeKind::Header,
        &format!("Diff {}", range.spec()),
    );
    render_files(&mut tree, "diff", files, 0);
    tree
}

/// Push `files` under `section` as blank-separated file and hunk nodes, with
/// blank ids numbered from `blank_base`.
pub(crate) fn render_files(tree: &mut Tree, section: &str, files: &[FileDiff], blank_base: usize) {
    for (index, file) in files.iter().enumerate() {
        blank(tree, section, index + blank_base);
        file_nodes(tree, section, file, index);
    }
}

fn file_nodes(tree: &mut Tree, section: &str, file: &FileDiff, file_index: usize) {
    let file_id = format!("{section}:file:{file_index}:{}", file.path);
    let line = tree.lines.len();
    tree.lines.push(format!("  {}", file.path));
    let mut entry = LineNode::new(&file_id, NodeKind::File);
    entry.section = Some(section.to_string());
    entry.path = Some(file.path.clone());
    tree.line_nodes.push(entry);

    let index = tree.nodes.len();
    let mut file_node = Node::new(&file_id, NodeKind::File, file.path.clone(), line);
    file_node.section = Some(section.to_string());
    file_node.path = Some(file.path.clone());
    tree.nodes.push(file_node);

    let mut children = Vec::new();
    for hunk in &file.hunks {
        children.push(hunk_nodes(tree, section, file, &file_id, hunk));
    }
    let end_line = tree.lines.len().saturating_sub(1);
    tree.nodes[index].end_line = end_line;
    tree.nodes[index].children = children;
}

fn hunk_nodes(
    tree: &mut Tree,
    section: &str,
    file: &FileDiff,
    file_id: &str,
    hunk: &Hunk,
) -> String {
    let hunk_id = format!("{file_id}/hunk:{}", hunk.id);
    let line = tree.lines.len();
    tree.lines.push(format!(
        "    @@ -{},{} +{},{} @@",
        hunk.old_start, hunk.old_count, hunk.new_start, hunk.new_count
    ));
    let mut entry = LineNode::new(&hunk_id, NodeKind::Hunk);
    entry.section = Some(section.to_string());
    entry.path = Some(file.path.clone());
    entry.hunk_id = Some(hunk.id.clone());
    entry.new_line = Some(hunk.new_start);
    tree.line_nodes.push(entry);

    let index = tree.nodes.len();
    let mut hunk_node = Node::new(&hunk_id, NodeKind::Hunk, "@@", line);
    hunk_node.section = Some(section.to_string());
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
            entry.section = Some(section.to_string());
            entry.path = Some(file.path.clone());
            entry.hunk_id = Some(hunk.id.clone());
            entry.marker = Some(diff_line.marker);
            entry.line_index = Some(offset);
            entry.new_line = Some(new_line);
            entry.text = Some(diff_line.text.clone());
            tree.line_nodes.push(entry);

            let mut node = Node::new(&id, NodeKind::Line, diff_line.text.clone(), line);
            node.section = Some(section.to_string());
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

/// An empty tree for a view to render into.
pub(crate) fn empty_tree() -> Tree {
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

/// Push one plain line with `id`, `kind` and `text`.
pub(crate) fn push_line(tree: &mut Tree, id: &str, kind: NodeKind, text: &str) {
    let line = tree.lines.len();
    tree.lines.push(text.to_string());
    tree.line_nodes.push(LineNode::new(id, kind));
    tree.nodes.push(Node::new(id, kind, text, line));
}

/// Push a blank separator owned by `section` at `index`.
pub(crate) fn blank(tree: &mut Tree, section: &str, index: usize) {
    let id = format!("{section}:blank:{index}");
    tree.lines.push(String::new());
    tree.line_nodes.push(LineNode::new(&id, NodeKind::Blank));
    tree.nodes
        .push(Node::new(&id, NodeKind::Blank, "", tree.lines.len() - 1));
}
