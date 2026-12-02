//! Server-rendered structured detail for one revision.
//!
//! Like [`crate::log_view::LogView`]'s page, repository access happens when the
//! view is created or refreshed; rendering reads only the cached
//! [`crate::git::RevisionData`].

use crate::diff_view::{blank, empty_tree, push_line, render_files};
use crate::git::{GitRepo, RevisionData};
use crate::revision_data::RevisionDataCache;
use crate::tree::{NodeKind, Tree};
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

    blank(&mut tree, "revision", 0);
    for (index, line) in data.message.trim_end_matches('\n').lines().enumerate() {
        push_line(
            &mut tree,
            &format!("revision:message:{index}"),
            NodeKind::Message,
            line,
        );
    }

    render_files(&mut tree, "revision", &data.files, 1);
    tree
}
