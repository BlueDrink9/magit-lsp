//! Wire payloads with server-side behavior attached.
//!
//! Pure wire data lives in `magit_lsp_wire::protocol` and is re-exported here.
//! What stays: `Effect` (`src/errors.rs` extends it with Git-failure
//! behavior), `Menu` carriers (`ViewRender`), `Vec<Effect>` payloads and the
//! request markers resolving to them, plus the internal `DraftFinish*` types
//! (not a wire method).

use crate::menu::Menu;
pub use crate::wire::protocol::{
    Cursor, EditAbortParams, EditAbortResult, EditConfirmParams, EditConfirmSource,
    EditConfirmation, EditDocumentMode, KeyModifiers, KeymapDelivery, LineEdit, MessageLevel,
    PickItem, PromptChoiceAnswer, PromptItem, PromptKind, PromptValue, Selection, ViewCloseParams,
    ViewCloseRequest, ViewDescriptor, ViewInvokeParams, ViewKeyParams, ViewKeymapParams, ViewMode,
    ViewOpenParams, ViewOpenRequest, ViewPickParams, ViewPickRespondParams, ViewPickRespondRequest,
    ViewPromptParams, ViewPromptRespondParams, ViewPromptRespondRequest, ViewRenderedParams,
    ViewResizeParams, ViewResyncParams, ViewSetModeParams, VIEW_EFFECTS, VIEW_KEYMAP, VIEW_PICK,
    VIEW_PICK_RESPOND, VIEW_PROMPT, VIEW_PROMPT_RESPOND, VIEW_RENDER, VIEW_RENDERED, VIEW_RESIZE,
};
use serde::{Deserialize, Serialize};

/// A user-facing consequence of a request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Effect {
    /// Show a notification; `hint` and `detail` are optional extras.
    Message {
        level: MessageLevel,
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        hint: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// The key is not bound here; perform its normal editor behaviour.
    PassThrough { key: String },
    /// Put `text` on the system clipboard.
    Clipboard { text: String },
    /// Create a window/buffer/panel and show it, remembering the previous view so `PopView` returns.
    PushView { descriptor: ViewDescriptor },
    /// Close that view and focus the previous one.
    PopView {
        #[serde(rename = "viewId")]
        view_id: String,
    },
    /// Focus an existing view.
    FocusView {
        #[serde(rename = "viewId")]
        view_id: String,
    },
    /// Close every view of the session.
    Quit,
    /// Open a worktree file at a location the server resolved from its tree.
    /// `uri` is a `file:` URI; `line` and `column` are 0-based.
    VisitFile { uri: String, line: u32, column: u32 },
    /// Open Git's real commit-message file, or re-present the same pending run
    /// after failed native close. New runs start at version 1; recovery carries
    /// the accepted snapshot and must not replace retained client edits/versions.
    EditDocument {
        #[serde(rename = "runId")]
        run_id: String,
        uri: String,
        text: String,
        version: i32,
        kind: String,
        title: String,
        mode: EditDocumentMode,
        scope: String,
    },
    /// Open the client's native merge tool for the unresolved paths of the
    /// merge in progress. `paths` are repository-relative unmerged paths.
    OpenMergeTool { paths: Vec<String> },
}

impl Effect {
    /// Create a plain message effect with no hint or detail.
    pub fn message(level: MessageLevel, text: impl Into<String>) -> Self {
        Effect::Message {
            level,
            text: text.into(),
            hint: None,
            detail: None,
        }
    }
}

/// `view/render`: a full document or a line-range update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewRender {
    pub view_id: String,
    pub version: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_version: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub edits: Option<Vec<LineEdit>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<Cursor>,
    /// The view mode this render belongs to, so the client can show it.
    pub mode: ViewMode,
    /// The menu steps typed so far, e.g. `-` or `g`; empty otherwise.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pending: String,
    /// The structured menu model, for menu views only (§3.11).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub menu: Option<Menu>,
}

/// `view/effects`: effects produced after a request already answered, such as
/// an `editDocument` from a detached Git process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ViewEffectsParams {
    pub effects: Vec<Effect>,
}

/// `view/invoke`: run a command against a view.
pub enum ViewInvokeRequest {}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ViewInvokeResponse {
    pub effects: Vec<Effect>,
}
impl lsp_types::request::Request for ViewInvokeRequest {
    type Params = ViewInvokeParams;
    type Result = ViewInvokeResponse;
    const METHOD: &'static str = "view/invoke";
}

/// `view/key`: press one canonical key step in a view.
pub enum ViewKeyRequest {}
impl lsp_types::request::Request for ViewKeyRequest {
    type Params = ViewKeyParams;
    type Result = ViewInvokeResponse;
    const METHOD: &'static str = "view/key";
}

/// `view/setMode`: switch a view between interactive and text mode.
pub enum ViewSetModeRequest {}
impl lsp_types::request::Request for ViewSetModeRequest {
    type Params = ViewSetModeParams;
    type Result = ViewInvokeResponse;
    const METHOD: &'static str = "view/setMode";
}

/// `view/resync`: return the current full text after a lost update.
pub enum ViewResyncRequest {}
impl lsp_types::request::Request for ViewResyncRequest {
    type Params = ViewResyncParams;
    type Result = ViewRender;
    const METHOD: &'static str = "view/resync";
}

/// `magit/lineTints`: whole-line diff tints for a view document.
pub enum LineTintsRequest {}
impl lsp_types::request::Request for LineTintsRequest {
    type Params = LineTintsParams;
    type Result = Option<Vec<crate::tree::LineTint>>;
    const METHOD: &'static str = "magit/lineTints";
}

/// Params of `magit/lineTints`: the view document whose tints are wanted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LineTintsParams {
    /// The view document, addressed like the standard positional reads.
    pub text_document: lsp_types::TextDocumentIdentifier,
}

/// Internal confirmation source after the server has validated dispatch input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DraftFinishReason {
    /// Explicit confirm names the exact synchronized live version for writeback.
    Confirm,
    /// Normal close reads saved disk bytes independently of live text/version.
    NormalClose,
}

/// Validated internal confirmation identity and source; not a wire method.
pub struct DraftFinishParams {
    /// Server-issued run identity.
    pub run_id: String,
    /// Exact opaque document URI.
    pub uri: String,
    /// Selected saved version, not necessarily the newest live version on close.
    pub version: i32,
    /// Explicit confirm or positively classified user close.
    pub reason: DraftFinishReason,
}
