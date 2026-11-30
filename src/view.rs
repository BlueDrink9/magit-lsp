//! View model shared by the session layer and the protocol.
//!
//! A view is one screen the server renders: a status, a log, a menu. The
//! session owns instances; the protocol sends a [`ViewDescriptor`] so a client
//! can create the matching buffer.

use crate::log_view::CommitSelection;
use crate::menu::Menu;
use crate::protocol::Cursor;
use crate::tree::Tree;
use crate::Result;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// The type of a view, e.g. `status`, `log` or `menu.commit`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ViewKind {
    Status,
    /// The server-rendered Git commit history.
    Log,
    /// Editable todo for a paused interactive rebase.
    RebaseTodo,
    /// The read-only log of finished Git invocations.
    ProcessLog,
    /// A prompt shown as server-owned document text instead of a native widget.
    Prompt,
    /// A menu (Magit transient), stored by its wire name, e.g. `menu.commit`.
    Menu(String),
    /// A known-but-unimplemented or future kind, kept verbatim on the wire.
    Other(String),
}

impl ViewKind {
    /// The wire name of this kind.
    pub fn as_str(&self) -> &str {
        match self {
            ViewKind::Status => "status",
            ViewKind::Log => "log",
            ViewKind::RebaseTodo => "rebase-todo",
            ViewKind::ProcessLog => "process-log",
            ViewKind::Prompt => "prompt",
            ViewKind::Menu(name) => name,
            ViewKind::Other(name) => name,
        }
    }

    /// The full wire name, e.g. `menu.commit`.
    pub fn wire_name(&self) -> String {
        self.as_str().to_string()
    }
}

impl fmt::Display for ViewKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.wire_name())
    }
}

impl Serialize for ViewKind {
    fn serialize<S: Serializer>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.wire_name())
    }
}

impl<'de> Deserialize<'de> for ViewKind {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        Ok(match name.as_str() {
            "status" => ViewKind::Status,
            "log" => ViewKind::Log,
            "rebase-todo" => ViewKind::RebaseTodo,
            "process-log" => ViewKind::ProcessLog,
            "prompt" => ViewKind::Prompt,
            other if other.starts_with("menu.") => ViewKind::Menu(other.to_string()),
            _ => ViewKind::Other(name),
        })
    }
}

/// Where the server suggests the client put a view.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum Placement {
    #[default]
    Main,
    Side,
    Bottom,
    Float,
}

/// Whether the client may edit the view or only display it.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum ViewMode {
    #[default]
    Interactive,
    Text,
}

/// A named group of key bindings, e.g. `common` or `status`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(transparent)]
pub struct Scope(String);

impl Scope {
    /// Create a scope name.
    pub fn new(name: impl Into<String>) -> Self {
        Self(name.into())
    }

    /// The scope name as sent on the wire.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Scope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// The client's text area, needed to lay out multi-column views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Viewport {
    pub cols: u32,
    pub rows: u32,
}

impl Default for Viewport {
    fn default() -> Self {
        Self { cols: 80, rows: 24 }
    }
}

/// Everything a client needs to create the buffer for a view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewDescriptor {
    pub id: String,
    /// The wire name; schemars models it as an arbitrary string because `ViewKind`
    /// has custom serde.
    #[schemars(with = "String")]
    pub kind: ViewKind,
    pub uri: String,
    pub title: String,
    pub placement: Placement,
    pub mode: ViewMode,
    pub scope: Scope,
    pub capture: bool,
    /// keep-for: TASKS §3.2 records viewport in the descriptor; clients may use it when creating the view.
    pub viewport: Viewport,
}

/// Render context passed to a view.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ctx<'a> {
    pub viewport: Viewport,
    /// The menu steps typed so far; empty for every other view.
    pub pending: &'a [String],
}

/// Cursor context for the status key-hint line.
///
/// Cursor lines are client coordinates into the last published render, which
/// shows the hint line when hints are enabled; the status view adjusts for
/// that offset when resolving the scope. `None` is the explicit no-cursor
/// fallback (e.g. Plain with no edit range): the hint never guesses a scope.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StatusHint {
    /// The client's cursor, if the client has one.
    pub cursor: Option<Cursor>,
    /// Whether the view is in text mode; only the exit key is shown then.
    pub text_mode: bool,
    /// Whether the hint line renders at all.
    pub enabled: bool,
}

impl Default for StatusHint {
    /// Hints on, no cursor, interactive mode: the file-scope fallback.
    fn default() -> Self {
        Self {
            cursor: None,
            text_mode: false,
            enabled: true,
        }
    }
}

/// A visibility change requested by one of the `common.*` fold commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisibilityCommand {
    /// Show or hide the node under the cursor.
    Toggle { recursive: bool },
    /// Expand the node under the cursor.
    Show { recursive: bool },
    /// Collapse the node under the cursor.
    Hide { recursive: bool },
    /// Expand every node.
    ShowAll,
    /// Collapse every section.
    HideAll,
    /// Show one more level of detail.
    MoreDetail,
    /// Show one less level of detail.
    LessDetail,
    /// Set the status view to an absolute detail level (1–4).
    SetDetail(u8),
}

/// One server-owned screen.
pub trait View: Send {
    /// The view kind this implementation renders.
    fn kind(&self) -> ViewKind;

    /// Whether this view has acquired the state required for interactive actions.
    fn is_ready(&self) -> bool {
        true
    }

    /// Human-readable title for the client's buffer or window.
    fn title(&self) -> String;

    /// Interactive unless the view is a read-only text document.
    fn mode(&self) -> ViewMode {
        ViewMode::Interactive
    }

    /// Key-binding scope for this view.
    fn scope(&self) -> Scope;

    /// Whether the client must forward every key while this view is focused.
    fn capture(&self) -> bool {
        false
    }

    /// Push status key-hint context; only the status view acts on it.
    fn set_status_hint(&mut self, _hint: StatusHint) {}

    /// Render the current state. Must not touch the repository; refresh first.
    fn render(&mut self, ctx: &Ctx<'_>) -> Tree;

    /// Shared downcast seam for server-owned view state.
    ///
    /// Most views expose nothing to the session beyond this trait. A view the
    /// session drives directly returns `Some(self)` so it can read that state.
    fn as_any(&self) -> Option<&dyn std::any::Any> {
        None
    }

    /// Downcast seam for server-owned view state.
    ///
    /// Most views expose nothing to the session beyond this trait. A view the
    /// session drives directly returns `Some(self)` so it can reach that state.
    fn as_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        None
    }

    /// Set an optional maximum rendered section size for views that support it.
    fn set_section_line_limit(&mut self, _limit: Option<usize>) -> bool {
        false
    }

    /// The structured menu model, for clients that prefer native widgets.
    fn menu(&self) -> Option<Menu> {
        None
    }

    /// The menu model for server-side key handling and argument changes.
    fn menu_mut(&mut self) -> Option<&mut Menu> {
        None
    }

    /// Selection settings attached to this view, if any.
    fn commit_selection(&self) -> Option<&CommitSelection> {
        None
    }

    /// Selected commit IDs in view order, optionally using the cursor commit.
    fn selected_commits(&self, _cursor_oid: Option<&str>) -> Vec<String> {
        Vec::new()
    }

    /// Toggle a mark for a commit identified by its full object ID.
    fn toggle_commit_mark(&mut self, _oid: &str) -> bool {
        false
    }

    /// Apply a visibility command to the node at `line` of `tree`.
    ///
    /// Returns `false` when the view has no visibility model.
    fn set_visibility(
        &mut self,
        _tree: &Tree,
        _line: Option<usize>,
        _command: VisibilityCommand,
    ) -> bool {
        false
    }

    /// Re-read whatever backs this view before the next render.
    fn on_refresh(&mut self) -> Result<()> {
        Ok(())
    }

    /// Extend a lazy view by one page, when the kind supports it.
    /// keep-for: TASKS §3.2 view contract; LogView implements page extension (TASKS §7 R-5.1).
    fn load_more(&mut self) -> Result<()> {
        Ok(())
    }
}
