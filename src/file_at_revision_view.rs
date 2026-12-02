//! Server-rendered read-only content of one path at a fixed revision.
//!
//! Like [`crate::revision_view::RevisionView`], repository access happens when
//! the view is created or refreshed; rendering reads only the cached content.
//! The bytes come from the Git object named by the revision, never the
//! worktree, and the document exposes no draft or editing affordance.

use crate::git::GitRepo;
use crate::tree::{LineNode, Node, NodeKind, Tree};
use crate::view::{Ctx, Scope, View, ViewKind};
use crate::Result;

/// A read-only view of one path's content at a revision.
pub struct FileAtRevisionView {
    revision: String,
    path: String,
    repo: GitRepo,
    content: Option<String>,
    error: Option<String>,
}

impl FileAtRevisionView {
    /// Create the view, reading `path` from `revision` once.
    ///
    /// A revision or path that cannot be read is kept as a readable message the
    /// view renders, so opening reveals the problem instead of raising a
    /// protocol error.
    pub fn new(repo: GitRepo, revision: &str, path: &str) -> Self {
        let mut view = Self {
            revision: revision.to_string(),
            path: path.to_string(),
            repo,
            content: None,
            error: None,
        };
        view.load();
        view
    }

    /// The revision this view reads from.
    pub fn revision(&self) -> &str {
        &self.revision
    }

    /// The path whose content this view shows.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The committed content, when it could be read.
    pub fn content(&self) -> Option<&str> {
        self.content.as_deref()
    }

    /// The readable message shown when the content could not be read.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// Re-read the blob, converting any failure into the rendered message.
    fn load(&mut self) {
        match self.repo.file_at_revision(&self.revision, &self.path) {
            Ok(content) => {
                self.content = Some(content);
                self.error = None;
            }
            Err(error) => {
                self.content = None;
                self.error = Some(error.to_string());
            }
        }
    }
}

impl View for FileAtRevisionView {
    fn kind(&self) -> ViewKind {
        ViewKind::Other("file-at-revision".to_string())
    }
    fn title(&self) -> String {
        format!("{} at {}", self.path, short(&self.revision))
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
        render(
            &self.revision,
            &self.path,
            self.content.as_deref(),
            self.error.as_deref(),
        )
    }
    fn on_refresh(&mut self) -> Result<()> {
        // A branch or tag can move, so re-read on refresh even though a fixed
        // object ID always names the same blob.
        self.load();
        Ok(())
    }
}

fn short(value: &str) -> &str {
    match value.char_indices().nth(8) {
        Some((index, _)) => &value[..index],
        None => value,
    }
}

fn render(revision: &str, path: &str, content: Option<&str>, error: Option<&str>) -> Tree {
    let mut tree = empty_tree();
    push_line(
        &mut tree,
        "file-at-revision:header",
        NodeKind::Header,
        &format!("{path} at {}", short(revision)),
    );
    match content {
        Some(content) => {
            for (index, line) in content.lines().enumerate() {
                push_line(
                    &mut tree,
                    &format!("file-at-revision:line:{index}"),
                    NodeKind::Message,
                    line,
                );
            }
        }
        None => push_line(
            &mut tree,
            "file-at-revision:message",
            NodeKind::Message,
            error.unwrap_or("File content is unavailable"),
        ),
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
