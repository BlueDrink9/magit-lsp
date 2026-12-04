//! Wire data definitions for the `view/*` LSP contract.
//!
//! Every type here is plain data: only `std`, `serde`, `serde_json`,
//! `schemars` and `lsp-types` may appear. Server behavior (rendering,
//! keymaps, menus) stays in the `magit-lsp` crate, which re-exports these
//! types at their existing paths.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::Value;
use std::collections::BTreeMap;
use std::fmt;

// Keymap leaves (re-exported from `magit_lsp::keymap`).

/// The editor mode a binding is active in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum EditorMode {
    Normal,
    Visual,
}

impl EditorMode {
    /// The wire name used in `view/keymap`.
    pub fn as_str(self) -> &'static str {
        match self {
            EditorMode::Normal => "normal",
            EditorMode::Visual => "visual",
        }
    }

    /// Parse a mode name from configuration.
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "normal" => Ok(EditorMode::Normal),
            "visual" => Ok(EditorMode::Visual),
            other => Err(format!("unknown editor mode: {other}")),
        }
    }
}

/// One resolved binding: a command, its keys and where it applies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Binding {
    /// Registry command id, e.g. `status.stage`.
    pub command: String,
    /// Alternative key chords, canonical strings.
    pub keys: Vec<String>,
    /// Editor modes the binding is active in.
    pub modes: Vec<EditorMode>,
    /// Short label for menus and help.
    pub label: String,
    /// `implemented`, `planned` or `unavailable`.
    pub status: String,
}

// Menu leaves (re-exported from `magit_lsp::menu`).

/// How an option's value is collected. Prompts arrive in R-3.1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Reader {
    Text,
    Choice,
    /// keep-for: TASKS §3.11 reader schema (Phase-2/R-2.7); metadata retained, not a specialized executor.
    Path,
    Ref,
    Commit,
    Date,
    Number,
    /// A configured remote name.
    Remote,
}

/// Whether a menu item can run yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum MenuStatus {
    Implemented,
    /// Listed but not built yet; the roadmap item it will arrive with.
    Planned {
        #[serde(rename = "roadmapId")]
        roadmap_id: String,
    },
    /// Listed but managed elsewhere for this client; invoking it reports why.
    Disabled,
}

/// One switch, option or action of a menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Item {
    /// A boolean flag; its key is `-` plus a letter.
    Switch {
        key: String,
        flag: String,
        label: String,
        on: bool,
        status: MenuStatus,
    },
    /// A flag with a value; its key is `=` plus a letter.
    Option {
        key: String,
        flag: String,
        label: String,
        value: Option<String>,
        reader: Reader,
        status: MenuStatus,
    },
    /// A single-key operation.
    Action {
        key: String,
        command: String,
        label: String,
        status: MenuStatus,
    },
}

impl Item {
    /// The canonical menu key, e.g. `-a`, `=A` or `c`.
    pub fn key(&self) -> &str {
        match self {
            Item::Switch { key, .. } | Item::Option { key, .. } | Item::Action { key, .. } => key,
        }
    }

    /// The visible label.
    pub fn label(&self) -> &str {
        match self {
            Item::Switch { label, .. }
            | Item::Option { label, .. }
            | Item::Action { label, .. } => label,
        }
    }

    /// The item's current status.
    pub fn status(&self) -> &MenuStatus {
        match self {
            Item::Switch { status, .. }
            | Item::Option { status, .. }
            | Item::Action { status, .. } => status,
        }
    }

    /// Whether the item is an action.
    pub fn is_action(&self) -> bool {
        matches!(self, Item::Action { .. })
    }

    /// Whether the item is an option.
    pub fn is_option(&self) -> bool {
        matches!(self, Item::Option { .. })
    }
}

/// A titled group of items.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Group {
    pub title: String,
    #[serde(serialize_with = "serialize_items")]
    pub items: Vec<Item>,
}

/// One menu item as serialized: the item's own fields plus `activationSteps`.
/// This is both the actual serializer model and the output schema model.
#[derive(Serialize, schemars::JsonSchema)]
struct SerializedItem<'a> {
    #[serde(flatten)]
    item: &'a Item,
    #[serde(rename = "activationSteps")]
    activation_steps: Vec<String>,
}

fn serialize_items<S: serde::Serializer>(items: &[Item], serializer: S) -> Result<S::Ok, S::Error> {
    items
        .iter()
        .map(|item| SerializedItem {
            item,
            activation_steps: menu_key_steps(item.key()),
        })
        .collect::<Vec<_>>()
        .serialize(serializer)
}

/// Input schema model for [`Group`]: items are the plain `Vec<Item>` a client sends.
#[derive(schemars::JsonSchema)]
#[schemars(rename = "Group", inline, description = "A titled group of items.")]
// Schema-only input model; constructed by schemars through `Group::json_schema`.
#[allow(dead_code)]
struct GroupInput {
    title: String,
    items: Vec<Item>,
}

/// Output schema model for [`Group`]: items carry the computed `activationSteps`.
#[derive(schemars::JsonSchema)]
#[schemars(rename = "Group", inline, description = "A titled group of items.")]
// Schema-only output model; constructed by schemars through `Group::json_schema`.
#[allow(dead_code)]
struct GroupOutput<'a> {
    title: String,
    items: Vec<SerializedItem<'a>>,
}

impl schemars::JsonSchema for Group {
    fn schema_name() -> std::borrow::Cow<'static, str> {
        "Group".into()
    }

    fn schema_id() -> std::borrow::Cow<'static, str> {
        concat!(module_path!(), "::Group").into()
    }

    fn json_schema(generator: &mut schemars::SchemaGenerator) -> schemars::Schema {
        if generator.contract().is_deserialize() {
            <GroupInput as schemars::JsonSchema>::json_schema(generator)
        } else {
            <GroupOutput<'static> as schemars::JsonSchema>::json_schema(generator)
        }
    }
}

/// Interpret one validated canonical menu key as the steps clients must send.
fn menu_key_steps(key: &str) -> Vec<String> {
    if key.starts_with('-') || key.starts_with('=') {
        let (_, suffix) = key.split_at(1);
        if suffix.chars().count() == 1 {
            return vec![key[..1].to_string(), suffix.to_string()];
        }
    }
    key.split(' ').map(str::to_string).collect()
}

/// A saved set of switches and option values.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Args {
    /// Keys of the switches that are on, e.g. `-a`.
    pub switches: Vec<String>,
    /// Set options, keyed by menu key, e.g. `=A` -> `"Alice"`.
    pub options: BTreeMap<String, String>,
}

// View leaves (re-exported from `magit_lsp::view`).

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

// Protocol payloads (re-exported from `magit_lsp::protocol`).
//
// `Menu`, `Effect` and their direct users (`ViewRender`,
// `ViewInvokeResponse`, `ViewEffectsParams`, request markers resolving to
// them) stay in `magit-lsp`: `Menu`'s behavior needs the server tree and
// menu table, and `src/errors.rs` extends `Effect` with Git-failure behavior.

/// Severity of a message effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum MessageLevel {
    Info,
    Warn,
    Error,
}

/// How an editor-bridge document is edited.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum EditDocumentMode {
    /// Native Git COMMIT_EDITMSG file, synchronized using standard LSP.
    RealFile,
}

/// Run-aware semantic confirmation routed through `magit.command`.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EditConfirmParams {
    /// Semantic command; only common.confirm is accepted by this dispatcher.
    pub command: String,
    /// Server-issued run, protecting a reused COMMIT_EDITMSG URI.
    pub run_id: String,
    /// Exact server-issued canonical file URI.
    pub uri: String,
    /// Exact synchronized version, or the close event's last observed version.
    pub version: i32,
    /// Select synchronized writeback versus independently read saved disk text.
    pub source: EditConfirmSource,
}

/// Run-aware abort intent for an attached commit draft.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EditAbortParams {
    /// Semantic command; only common.cancel is accepted by this dispatcher.
    pub command: String,
    /// Server-issued run identity.
    pub run_id: String,
    /// Exact server-issued draft URI.
    pub uri: String,
    /// Exact open synchronized document version.
    pub version: i32,
}

/// The two intentionally distinct commit confirmation sources.
#[derive(Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "kebab-case")]
pub enum EditConfirmSource {
    /// Validate the exact live version, then safely write it before completion.
    Synchronized,
    /// Read saved disk bytes; never write an unsaved full-sync snapshot.
    SavedFile,
}

/// Semantic executeCommand confirmation, returned after writeback/helper release.
#[derive(Serialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum EditConfirmation {
    /// The selected content source was accepted and the helper released, not
    /// necessarily committed: Git still owns hooks and cleanup.
    #[serde(rename = "confirmed")]
    Confirmed {
        run_id: String,
        uri: String,
        version: i32,
    },
}

/// Result of aborting a pending editor run, not a commit confirmation.
#[derive(Serialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum EditAbortResult {
    /// The pending editor run was aborted.
    #[serde(rename = "aborted")]
    Aborted {
        run_id: String,
        uri: String,
        version: i32,
    },
}

/// A cursor position in the rendered view, 0-based.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct Cursor {
    pub line: usize,
    pub column: usize,
}

/// An inclusive document-line selection, as produced by visual mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Selection {
    pub start_line: usize,
    pub end_line: usize,
}

/// Replace `start_line..end_line` with `lines` (end exclusive).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct LineEdit {
    pub start_line: usize,
    pub end_line: usize,
    pub lines: Vec<String>,
}

/// Method name of the server's render notification.
pub const VIEW_RENDER: &str = "view/render";
/// Method name of the server's asynchronous effect notification.
pub const VIEW_EFFECTS: &str = "view/effects";

/// Method name of the client's ack notification.
pub const VIEW_RENDERED: &str = "view/rendered";
/// Method name of the client's viewport notification.
pub const VIEW_RESIZE: &str = "view/resize";

/// `view/open`: create a view and receive its descriptor.
pub enum ViewOpenRequest {}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewOpenParams {
    #[schemars(with = "String")]
    pub kind: ViewKind,
    /// Kind-specific arguments. A status view carries `repo_path` here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<Placement>,
    pub viewport: Viewport,
}
impl ViewOpenParams {
    /// Repository root carried by a status view's arguments.
    pub fn repo_path(&self) -> Option<&str> {
        self.args.as_ref()?.get("repo_path").and_then(Value::as_str)
    }
}
impl lsp_types::request::Request for ViewOpenRequest {
    type Params = ViewOpenParams;
    type Result = ViewDescriptor;
    const METHOD: &'static str = "view/open";
}

/// `view/close`: drop a view from its session.
pub enum ViewCloseRequest {}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewCloseParams {
    pub view_id: String,
}
impl lsp_types::request::Request for ViewCloseRequest {
    type Params = ViewCloseParams;
    type Result = Value;
    const METHOD: &'static str = "view/close";
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewInvokeParams {
    pub view_id: String,
    pub command: String,
    /// Displayed render version; required for commands consuming cursor/selection.
    /// Only the current or last acknowledged tree is retained. Other versions
    /// (including an omitted version) produce a readable stale-view refusal.
    /// Commit selection (`common.confirm` in a selection view and
    /// `select.toggle-mark`) requires the exact acknowledged version.
    /// Non-positional commands ignore this field.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub args: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cursor: Option<Cursor>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<Selection>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewKeyParams {
    pub view_id: String,
    /// Displayed render version for positional commands, with the same retained
    /// tree policy as `view/invoke`. Non-positional/menu keys ignore it.
    pub version: u64,
    /// One canonical key step, e.g. `s`, `g`, `ctrl+c` (§3.8).
    pub key: String,
    pub editor_mode: EditorMode,
    pub cursor: Cursor,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selection: Option<Selection>,
}

/// How a client wants to receive keymaps (§3.9).
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum KeymapDelivery {
    /// The server pushes `view/keymap` and the client applies it atomically.
    #[default]
    Dynamic,
    /// The client ships static bindings; no push is needed.
    Static,
}

/// How faithfully a client can report key modifiers (§3.8).
///
/// `Basic` still resolves the portable terminal backtab, a lone `shift+Tab`;
/// it implies no broader modifier support.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "lowercase")]
pub enum KeyModifiers {
    #[default]
    Full,
    Basic,
}

/// Method name of the server's keymap notification.
pub const VIEW_KEYMAP: &str = "view/keymap";

/// `view/keymap`: the complete binding set for one view scope.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewKeymapParams {
    pub view_id: String,
    pub scope: String,
    pub version: u64,
    pub capture: bool,
    pub bindings: Vec<Binding>,
    /// The view mode these bindings belong to (`text` has only the toggle).
    pub mode: ViewMode,
    /// The menu steps typed so far, e.g. `-`; empty for other views.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pending: String,
    /// The keys that do something right now, so clients need no chord logic.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub live_keys: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewSetModeParams {
    pub view_id: String,
    pub mode: ViewMode,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewResyncParams {
    pub view_id: String,
}

/// `view/rendered`: the client applied a version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewRenderedParams {
    pub view_id: String,
    pub version: u64,
}

/// `view/resize`: the client's text area changed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewResizeParams {
    pub view_id: String,
    pub cols: u32,
    pub rows: u32,
}

/// Method name of the server's prompt notification.
pub const VIEW_PROMPT: &str = "view/prompt";
/// Method name of the client's prompt answer request.
pub const VIEW_PROMPT_RESPOND: &str = "view/promptRespond";

/// The four kinds of question the server can ask (§3.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PromptKind {
    Confirm,
    Text,
    Choice,
    MultiChoice,
}

/// One selectable item of a `choice` or `multiChoice` prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PromptItem {
    /// The id the server receives back; the client displays `label`.
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// `view/prompt`: one question the server is waiting on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewPromptParams {
    pub prompt_id: String,
    pub kind: PromptKind,
    /// The question, shown prominently.
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yes_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub no_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub destructive: Option<bool>,
    /// Kind-dependent default: a bool, a string or an item id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placeholder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<PromptItem>>,
    #[serde(
        default,
        rename = "allowCustom",
        skip_serializing_if = "Option::is_none"
    )]
    pub allow_custom: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preselected: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<usize>,
}

/// A `choice` answer: one item id, or the text the user typed instead.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum PromptChoiceAnswer {
    Id { id: String },
    Custom { custom: String },
}

/// The value of a prompt answer; its shape follows the prompt kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(untagged)]
pub enum PromptValue {
    Bool(bool),
    Text(String),
    Choice(PromptChoiceAnswer),
    Multi { ids: Vec<String> },
}

/// `view/promptRespond`: the client's answer to a prompt notification.
pub enum ViewPromptRespondRequest {}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewPromptRespondParams {
    pub prompt_id: String,
    pub cancelled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value: Option<PromptValue>,
}
impl lsp_types::request::Request for ViewPromptRespondRequest {
    type Params = ViewPromptRespondParams;
    type Result = Value;
    const METHOD: &'static str = VIEW_PROMPT_RESPOND;
}

/// Method name of the server's pick notification.
pub const VIEW_PICK: &str = "view/pick";
/// Method name of the client's pick answer request.
pub const VIEW_PICK_RESPOND: &str = "view/pickRespond";

/// One selectable item of a `view/pick` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct PickItem {
    /// The id the server receives back; the client displays `label`.
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

/// `view/pick`: a typed selection request the server is waiting on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewPickParams {
    /// The pick this answer refers back to.
    pub pick_id: String,
    /// Why the pick exists, used by clients to choose a rung.
    pub purpose: String,
    /// The question, shown prominently.
    pub prompt: String,
    /// Whether more than one item may be selected.
    pub multi: bool,
    /// Whether the user may answer with text that is not an item id.
    pub allow_free_text: bool,
    /// Item ids the client should pre-select.
    pub preselection: Vec<String>,
    pub items: Vec<PickItem>,
    /// URI of a server-rendered view that offers the same choice when the
    /// native picker cannot present the request shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fallback_view: Option<String>,
}

/// `view/pickRespond`: the client's answer to a pick notification.
pub enum ViewPickRespondRequest {}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewPickRespondParams {
    pub pick_id: String,
    pub cancelled: bool,
    pub selected: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub free_text: Option<String>,
}
impl lsp_types::request::Request for ViewPickRespondRequest {
    type Params = ViewPickRespondParams;
    type Result = Value;
    const METHOD: &'static str = VIEW_PICK_RESPOND;
}
