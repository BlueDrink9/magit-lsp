//! The server-owned view tree.
//!
//! A tree holds the rendered text plus everything a client needs to display
//! and act on it: a line → node map, semantic tokens, a symbol tree, link
//! ranges and the node hierarchy itself. Structure comes from this tree, never
//! from parsing the rendered text.

use crate::docstore::Encoding;
use lsp_types::{
    DocumentLink, DocumentSymbol, FoldingRange, FoldingRangeKind, Location, Position, Range,
    SymbolKind, Uri,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::str::FromStr;

/// Stable identity of a node, derived from what the node is, never its position.
pub type NodeId = String;

/// Whether a node's body is rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VisibilityState {
    Expanded,
    Collapsed,
}

/// Per-view visibility, keyed by stable node id so it survives a refresh.
///
/// Unknown nodes are expanded: the server only records a state when the user
/// changes it, so a refresh that adds a file shows it expanded.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Visibility {
    states: HashMap<NodeId, VisibilityState>,
}

impl Visibility {
    /// An empty map, where every node is expanded.
    pub fn new() -> Self {
        Self::default()
    }

    /// Whether `id`'s body is shown.
    pub fn is_expanded(&self, id: &str) -> bool {
        self.states.get(id) != Some(&VisibilityState::Collapsed)
    }

    /// Return an explicitly recorded state for `id`, if the user set one.
    pub fn explicit_state(&self, id: &str) -> Option<VisibilityState> {
        self.states.get(id).copied()
    }

    /// Record `state` for `id`.
    pub fn set(&mut self, id: impl Into<NodeId>, state: VisibilityState) {
        self.states.insert(id.into(), state);
    }

    /// Expand `id`.
    pub fn show(&mut self, id: impl Into<NodeId>) {
        self.set(id, VisibilityState::Expanded);
    }

    /// Collapse `id`.
    pub fn hide(&mut self, id: impl Into<NodeId>) {
        self.set(id, VisibilityState::Collapsed);
    }

    /// Flip `id` and return its new state.
    pub fn toggle(&mut self, id: &str) -> VisibilityState {
        let next = if self.is_expanded(id) {
            VisibilityState::Collapsed
        } else {
            VisibilityState::Expanded
        };
        self.set(id.to_string(), next);
        next
    }

    /// Forget every recorded state, expanding all nodes.
    pub fn show_all(&mut self) {
        self.states.clear();
    }
}

/// What a rendered line or tree node represents.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Header,
    Section,
    Message,
    File,
    Hunk,
    /// A line inside a hunk; the client knows this kind as `line`.
    Line,
    Blank,
    /// A selectable Git commit.
    Commit,
    /// A one-line document-prompt field whose text is a server-owned value.
    Field,
}

/// One element of a view tree. Lines are 0-based and inclusive.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Node {
    pub id: NodeId,
    pub kind: NodeKind,
    pub label: String,
    pub start_line: usize,
    pub end_line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(rename = "hunk_id", skip_serializing_if = "Option::is_none")]
    pub hunk_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marker: Option<char>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_index: Option<usize>,
    /// Line in the new (worktree) file this node visits, 1-based.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_line: Option<u32>,
    /// Raw source for hunk/line copies.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub copy: Option<String>,
    /// Server-only mutation content captured by this exact render.
    #[serde(skip)]
    pub mutation: Option<MutationContent>,
    /// Full commit object ID for structured commit selection.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    /// Ids of the child nodes, in document order.
    pub children: Vec<NodeId>,
}

/// Typed content used to offer and validate actions, never sent to clients.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MutationContent {
    /// Complete file endpoint identity, including rename source.
    File(crate::git::FileMutationIdentity),
    /// Displayed hunk and number of identical-content siblings in its file.
    Hunk {
        /// Exact displayed patch content, with its content-derived identity.
        hunk: crate::patch::Hunk,
        /// Number of content-identical siblings, not a hunk address/index.
        identical: usize,
    },
}

/// The node that owns one rendered line; this is the client's cursor map.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LineNode {
    /// Id of the owning tree node.
    pub node: NodeId,
    pub kind: NodeKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(rename = "hunk_id", skip_serializing_if = "Option::is_none")]
    pub hunk_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marker: Option<char>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line_index: Option<usize>,
    /// Line in the new (worktree) file this node visits, 1-based.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_line: Option<u32>,
    /// Hunk line text without its marker, for clients that need to compare it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
}

impl Node {
    /// A node with `label` on one line and no metadata, copy text or children.
    pub fn new(
        id: impl Into<NodeId>,
        kind: NodeKind,
        label: impl Into<String>,
        start_line: usize,
    ) -> Self {
        Self {
            id: id.into(),
            kind,
            label: label.into(),
            start_line,
            end_line: start_line,
            section: None,
            path: None,
            hunk_id: None,
            status: None,
            marker: None,
            line_index: None,
            new_line: None,
            copy: None,
            mutation: None,
            commit: None,
            children: Vec::new(),
        }
    }
}

impl LineNode {
    /// A line node owning `id` with no section, path or hunk metadata.
    pub fn new(id: impl Into<NodeId>, kind: NodeKind) -> Self {
        Self {
            node: id.into(),
            kind,
            section: None,
            path: None,
            hunk_id: None,
            status: None,
            marker: None,
            line_index: None,
            new_line: None,
            text: None,
        }
    }
}

/// A semantic-token range, using the `magit.*` type names of TASKS.md §3.15.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Token {
    pub line: usize,
    pub start: usize,
    pub length: usize,
    pub token_type: String,
    pub modifiers: Vec<String>,
}

/// One node of the symbol tree (sections, files and hunks).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Symbol {
    pub name: String,
    /// Extra outline text: a section's file count or a file's status.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// `section`, `file` or `hunk`.
    pub kind: String,
    pub node: NodeId,
    pub start_line: usize,
    pub end_line: usize,
    pub children: Vec<Symbol>,
}

/// Where a clickable range leads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "kebab-case")]
pub enum LinkTarget {
    /// A worktree file path, relative to the repository root.
    File(String),
    /// A commit's full object ID; its revision view.
    Revision(String),
    /// A ref decoration label and the full object ID of the commit it names.
    Ref { name: String, oid: String },
}

/// A clickable range: a worktree file, a commit or a ref.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub line: usize,
    pub start: usize,
    pub length: usize,
    pub target: LinkTarget,
}

/// A rendered view: text plus its structure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tree {
    pub version: u64,
    pub lines: Vec<String>,
    pub nodes: Vec<Node>,
    pub line_nodes: Vec<LineNode>,
    pub tokens: Vec<Token>,
    pub symbols: Vec<Symbol>,
    pub links: Vec<Link>,
}

/// Which side of a diff a whole-line tint marks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LineTintKind {
    /// An added (`+`) diff line.
    Added,
    /// A removed (`-`) diff line.
    Removed,
}

/// A whole-line background hint for one rendered line, identity-based.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineTint {
    /// Zero-based index into `Tree::lines`.
    pub line: usize,
    /// The diff side the line belongs to.
    pub kind: LineTintKind,
}

impl Tree {
    /// Whole-line tints for the added and removed diff lines of this tree.
    ///
    /// A tint is derived from a diff token that covers its entire rendered
    /// line, prefix included, so partially spanning `added`/`removed` tokens
    /// (menu switch flags) never tint a line. Context, header and other lines
    /// carry no such token and therefore no tint.
    pub fn line_tints(&self) -> Vec<LineTint> {
        let mut tints: Vec<LineTint> = self
            .tokens
            .iter()
            .filter(|token| token.start == 0)
            .filter_map(|token| {
                let kind = match token.token_type.as_str() {
                    "added" => LineTintKind::Added,
                    "removed" => LineTintKind::Removed,
                    _ => return None,
                };
                let text = self.lines.get(token.line)?;
                (token.length == text.len()).then_some(LineTint {
                    line: token.line,
                    kind,
                })
            })
            .collect();
        tints.sort_by_key(|tint| tint.line);
        tints.dedup_by_key(|tint| tint.line);
        tints
    }

    /// Append the structured Plain key-policy status row before serialization.
    pub fn append_plain_key_policy(&mut self, enabled: bool, source: &str) {
        let id = "plain-keys-policy".to_owned();
        let label = format!("Keys: {} ({source})", if enabled { "on" } else { "off" });
        if let Some(node) = self.nodes.iter_mut().find(|node| node.id == id) {
            self.lines[node.start_line] = label.clone();
            node.label = label;
            return;
        }
        let line = self.lines.len();
        self.lines.push(label.clone());
        self.line_nodes.push(LineNode {
            node: id.clone(),
            kind: NodeKind::Header,
            section: None,
            path: None,
            hunk_id: None,
            status: None,
            marker: None,
            line_index: None,
            new_line: None,
            text: None,
        });
        self.nodes
            .push(Node::new(id, NodeKind::Header, label, line));
    }

    /// Append registry-derived pending draft rows with stable run identity and exact URI metadata.
    #[cfg(unix)]
    pub fn append_pending_drafts(&mut self, drafts: &[crate::editor::PendingDraft]) {
        for draft in drafts {
            let id = format!("pending-draft:{}", draft.run_id);
            let line = self.lines.len();
            self.lines.push(draft.uri.clone());
            self.line_nodes.push(LineNode {
                node: id.clone(),
                kind: NodeKind::Message,
                section: Some("pending-drafts".into()),
                path: Some(draft.uri.clone()),
                hunk_id: None,
                status: None,
                marker: None,
                line_index: None,
                new_line: None,
                text: None,
            });
            self.nodes.push(Node {
                id,
                kind: NodeKind::Message,
                label: draft.uri.clone(),
                start_line: line,
                end_line: line,
                section: Some("pending-drafts".into()),
                path: Some(draft.uri.clone()),
                hunk_id: None,
                status: None,
                marker: None,
                line_index: None,
                new_line: None,
                copy: None,
                mutation: None,
                commit: None,
                children: Vec::new(),
            });
        }
    }

    /// The immediate structural parent of a stable node identity.
    pub fn parent(&self, id: &str) -> Option<&Node> {
        self.nodes
            .iter()
            .find(|node| node.children.iter().any(|child| child == id))
    }

    /// Resolve a node to itself or its nearest collapsible ancestor by identity.
    /// Diff body lines target their hunk, while headers target themselves.
    pub fn collapsible_ancestor(&self, id: &str) -> Option<&Node> {
        let mut node = self.node(id)?;
        loop {
            if matches!(
                node.kind,
                NodeKind::Section | NodeKind::File | NodeKind::Hunk
            ) {
                return Some(node);
            }
            node = self.parent(&node.id)?;
        }
    }

    /// Resolve body lines to their containing navigable header.
    pub fn navigation_node(&self, line: usize) -> Option<&Node> {
        let node = self.node(&self.line_nodes.get(line)?.node)?;
        match node.kind {
            NodeKind::Line => self.parent(&node.id),
            NodeKind::Section | NodeKind::File | NodeKind::Hunk | NodeKind::Commit => Some(node),
            _ => None,
        }
    }

    /// Adjacent sibling in hierarchy order, without wrapping at boundaries.
    /// Root sections are siblings; body lines should first use `navigation_node`.
    pub fn sibling(&self, id: &str, forward: bool) -> Option<&Node> {
        let node = self.node(id)?;
        let siblings: Vec<&Node> = if let Some(parent) = self.parent(id) {
            parent
                .children
                .iter()
                .filter_map(|id| self.node(id))
                .collect()
        } else {
            self.nodes
                .iter()
                .filter(|candidate| {
                    candidate.kind == node.kind && self.parent(&candidate.id).is_none()
                })
                .collect()
        };
        let index = siblings.iter().position(|node| node.id == id)?;
        let next = if forward {
            index.checked_add(1)?
        } else {
            index.checked_sub(1)?
        };
        siblings.get(next).copied()
    }

    /// Find a node by its stable id.
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|node| node.id == id)
    }

    /// The tree's symbols as hierarchical `DocumentSymbol`s.
    ///
    /// A section is a `NAMESPACE`, a file is a `FILE` and a hunk is a `METHOD`:
    /// hunks are the smallest navigable unit inside a file, like a method body.
    pub fn document_symbols(&self) -> Vec<DocumentSymbol> {
        self.document_symbols_with_encoding(Encoding::Utf16)
    }

    /// The tree's symbols encoded in the negotiated position unit.
    pub fn document_symbols_with_encoding(&self, encoding: Encoding) -> Vec<DocumentSymbol> {
        self.symbols
            .iter()
            .map(|symbol| self.document_symbol(symbol, encoding))
            .collect()
    }

    #[allow(deprecated)]
    fn document_symbol(&self, symbol: &Symbol, encoding: Encoding) -> DocumentSymbol {
        DocumentSymbol {
            name: symbol.name.clone(),
            detail: symbol.detail.clone(),
            kind: symbol_kind(&symbol.kind),
            tags: None,
            deprecated: None,
            range: self.line_range(symbol.start_line, symbol.end_line, encoding),
            selection_range: self.selection_range(symbol, encoding),
            children: if symbol.children.is_empty() {
                None
            } else {
                Some(
                    symbol
                        .children
                        .iter()
                        .map(|child| self.document_symbol(child, encoding))
                        .collect(),
                )
            },
        }
    }

    /// The file-path links of the rendered document, as `DocumentLink`s.
    pub fn document_links(&self, repo_root: &str) -> Vec<DocumentLink> {
        self.document_links_with_encoding(repo_root, Encoding::Utf16)
    }

    /// The tree's links encoded in the negotiated position unit.
    ///
    /// A file link targets its worktree file. A commit or ref link targets the
    /// revision view named by the commit's full object ID; the ref's own OID is
    /// the commit it decorates, never the eight-character display prefix.
    pub fn document_links_with_encoding(
        &self,
        repo_root: &str,
        encoding: Encoding,
    ) -> Vec<DocumentLink> {
        self.links
            .iter()
            .filter_map(|link| {
                let (target, tooltip) = self.link_destination(repo_root, &link.target)?;
                Some(DocumentLink {
                    range: self.link_range(link, encoding),
                    target: Some(target),
                    tooltip: Some(tooltip),
                    data: None,
                })
            })
            .collect()
    }

    /// The URI and tooltip a [`LinkTarget`] resolves to.
    fn link_destination(&self, repo_root: &str, target: &LinkTarget) -> Option<(Uri, String)> {
        match target {
            LinkTarget::File(path) => Some((
                crate::file_uri::uri_for_repo_path(Path::new(repo_root), path)?,
                path.clone(),
            )),
            LinkTarget::Revision(oid) => {
                Some((revision_uri(oid)?, format!("Revision {}", short_oid(oid))))
            }
            LinkTarget::Ref { name, oid } => {
                Some((revision_uri(oid)?, format!("{name} → {}", short_oid(oid))))
            }
        }
    }

    /// The link whose range contains `position`, with that range.
    pub fn point_link(
        &self,
        position: Position,
        encoding: Encoding,
    ) -> Option<(LinkTarget, Range)> {
        self.links.iter().find_map(|link| {
            let range = self.link_range(link, encoding);
            (range.start.line == position.line
                && position.character >= range.start.character
                && position.character < range.end.character)
                .then(|| (link.target.clone(), range))
        })
    }

    /// Where the real file for `position` is, as a `definition` location.
    ///
    /// File lines visit line 1; hunk and diff lines visit the new-side line
    /// they belong to. Deleted files have no worktree file, so they return no
    /// location; untracked files exist and are visited normally.
    pub fn definition(&self, repo_root: &str, position: Position) -> Option<Location> {
        let line = self.line_nodes.get(position.line as usize)?;
        let path = line.path.as_deref()?;
        if line.status.as_deref() == Some("D") {
            return None;
        }
        let new_line = match line.kind {
            NodeKind::File => 0,
            NodeKind::Hunk | NodeKind::Line => line.new_line.unwrap_or(1).saturating_sub(1),
            _ => return None,
        };
        Some(Location {
            uri: crate::file_uri::uri_for_repo_path(Path::new(repo_root), path)?,
            range: Range::new(Position::new(new_line, 0), Position::new(new_line, 0)),
        })
    }

    /// Resolve a definition position after validating its negotiated character boundary.
    pub fn definition_with_encoding(
        &self,
        repo_root: &str,
        position: Position,
        encoding: Encoding,
    ) -> Option<Location> {
        let text = self.lines.get(position.line as usize)?;
        if !valid_column(text, position.character, encoding) {
            return None;
        }
        self.definition(repo_root, position)
    }

    /// Fold ranges for each section and file block (0-based, LSP convention).
    pub fn folding_ranges(&self) -> Vec<FoldingRange> {
        let sections: Vec<&Node> = self
            .nodes
            .iter()
            .filter(|node| node.kind == NodeKind::Section)
            .collect();
        let files: Vec<&Node> = self
            .nodes
            .iter()
            .filter(|node| node.kind == NodeKind::File)
            .collect();
        let mut ranges = Vec::new();

        for (index, section) in sections.iter().enumerate() {
            let start = section.start_line;
            let next = sections
                .get(index + 1)
                .map(|next| next.start_line)
                .unwrap_or(self.lines.len());
            if let Some(end) = last_nonblank(&self.lines, start, next) {
                if end > start {
                    ranges.push(fold(start, end));
                }
            }
        }

        for (index, file) in files.iter().enumerate() {
            let start = file.start_line;
            let next_file = files.get(index + 1).map(|next| next.start_line);
            let next_section = sections
                .iter()
                .find(|section| section.start_line > start)
                .map(|section| section.start_line);
            let next = match (next_file, next_section) {
                (Some(a), Some(b)) => a.min(b),
                (Some(a), None) => a,
                (None, Some(b)) => b,
                (None, None) => self.lines.len(),
            };
            if let Some(end) = last_nonblank(&self.lines, start, next) {
                if end > start {
                    ranges.push(fold(start, end));
                }
            }
        }

        ranges
    }

    /// The text `common.copy-value` yields for a line or selection.
    ///
    /// Resolution uses the node behind each line and the copy text recorded
    /// when the tree was built; rendered line shapes are never parsed.
    pub fn copy_value(
        &self,
        line: Option<usize>,
        selection: Option<(usize, usize)>,
    ) -> Option<String> {
        if let Some((a, b)) = selection {
            let (start, end) = if a <= b { (a, b) } else { (b, a) };
            let parts: Vec<String> = (start..=end)
                .filter_map(|line| self.selected_line(line))
                .collect();
            return (!parts.is_empty()).then(|| parts.join("\n"));
        }
        self.copy_node(line?)
    }

    /// The copy text of the node owning `line`.
    fn copy_node(&self, line: usize) -> Option<String> {
        let node = self.node(self.line_nodes.get(line)?.node.as_str())?;
        match node.kind {
            NodeKind::Commit => node.commit.clone(),
            NodeKind::File => node.path.clone(),
            NodeKind::Hunk => node.copy.clone(),
            NodeKind::Line => node.copy.clone(),
            NodeKind::Section => Some(node.label.clone()),
            // Commit nodes (R-5.1) will copy their hash from here.
            _ => None,
        }
    }

    /// Raw source content for one selected structured line.
    fn selected_line(&self, line: usize) -> Option<String> {
        let node = self.node(self.line_nodes.get(line)?.node.as_str())?;
        match node.kind {
            NodeKind::Line => node.copy.clone(),
            _ => None,
        }
    }

    /// A full-line LSP range from the first to the last line of a symbol.
    fn line_range(&self, start_line: usize, end_line: usize, encoding: Encoding) -> Range {
        let last = self.lines.len().saturating_sub(1);
        let end = end_line.min(last);
        let start = start_line.min(end);
        Range::new(
            Position::new(start as u32, 0),
            Position::new(end as u32, self.line_len(end, encoding)),
        )
    }

    /// The range to reveal when a symbol is picked: its name or path.
    fn selection_range(&self, symbol: &Symbol, encoding: Encoding) -> Range {
        let line = symbol.start_line;
        if symbol.kind == "file" {
            if let Some(link) = self.links.iter().find(|link| {
                link.line == line && link.target == LinkTarget::File(symbol.name.clone())
            }) {
                return self.link_range(link, encoding);
            }
        }
        if symbol.kind == "section" {
            let start = Position::new(line as u32, 0);
            let end = Position::new(
                line as u32,
                self.line_len(line, encoding)
                    .min(column_len(&symbol.name, encoding)),
            );
            return Range::new(start, end);
        }
        self.line_range(line, line, encoding)
    }

    /// A link's byte offsets as an LSP range.
    fn link_range(&self, link: &Link, encoding: Encoding) -> Range {
        let text = self.lines.get(link.line).map(String::as_str).unwrap_or("");
        let start = encoded_col(text, link.start, encoding);
        let end = encoded_col(text, link.start.saturating_add(link.length), encoding);
        Range::new(
            Position::new(link.line as u32, start),
            Position::new(link.line as u32, end),
        )
    }

    /// Length of line `line` in UTF-16 code units.
    fn line_len(&self, line: usize, encoding: Encoding) -> u32 {
        self.lines
            .get(line)
            .map(|text| column_len(text, encoding))
            .unwrap_or(0)
    }
}

/// The URI identifying the revision view for the full commit `oid`.
///
/// The object ID is the identity, so the same commit names the same view
/// regardless of which rendered prefix an editor displays.
fn revision_uri(oid: &str) -> Option<Uri> {
    Uri::from_str(&format!("magit://revision/{oid}")).ok()
}

/// The eight-character commit prefix used in rendered text.
fn short_oid(oid: &str) -> &str {
    &oid[..oid.len().min(8)]
}

/// The LSP symbol kind for a tree symbol kind.
fn symbol_kind(kind: &str) -> SymbolKind {
    match kind {
        "section" => SymbolKind::NAMESPACE,
        "file" => SymbolKind::FILE,
        "hunk" => SymbolKind::METHOD,
        _ => SymbolKind::OBJECT,
    }
}

/// Length of `text` in UTF-16 code units, the unit LSP columns use.
fn utf16_len(text: &str) -> u32 {
    text.encode_utf16().count() as u32
}

fn column_len(text: &str, encoding: Encoding) -> u32 {
    match encoding {
        Encoding::Utf8 => text.len() as u32,
        Encoding::Utf16 => utf16_len(text),
        Encoding::Utf32 => text.chars().count() as u32,
    }
}

fn encoded_col(text: &str, byte: usize, encoding: Encoding) -> u32 {
    let byte = byte.min(text.len());
    let byte = (0..=byte)
        .rev()
        .find(|index| text.is_char_boundary(*index))
        .unwrap_or(0);
    column_len(&text[..byte], encoding)
}

fn valid_column(text: &str, column: u32, encoding: Encoding) -> bool {
    let text = text.strip_suffix('\r').unwrap_or(text);
    if column == 0 {
        return true;
    }
    let mut count = 0u32;
    for ch in text.chars() {
        count += match encoding {
            Encoding::Utf8 => ch.len_utf8() as u32,
            Encoding::Utf16 => ch.len_utf16() as u32,
            Encoding::Utf32 => 1,
        };
        if count == column {
            return true;
        }
        if count > column {
            return false;
        }
    }
    count == column
}

/// The last non-blank line in `start..end`, if any.
pub(crate) fn last_nonblank(lines: &[String], start: usize, end: usize) -> Option<usize> {
    (start..end.min(lines.len()))
        .rev()
        .find(|&index| !lines[index].trim().is_empty())
}

fn fold(start: usize, end: usize) -> FoldingRange {
    FoldingRange {
        start_line: start as u32,
        end_line: end as u32,
        start_character: None,
        end_character: None,
        kind: Some(FoldingRangeKind::Region),
        collapsed_text: None,
    }
}
