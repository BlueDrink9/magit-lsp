//! Shared wire name lists for the rich capability contract.
//!
//! Single source of truth for the optional effect and prompt-kind names
//! accepted in `capabilities.experimental.magit` and exported as the
//! committed `docs/schema/shared-lists.json` artifact.

pub mod protocol;

/// Optional effects a client may declare in `capabilities.experimental.magit`.
///
/// Also exported by `scripts/generate_schema.rs` as the committed
/// `docs/schema/shared-lists.json` artifact, so this array is the single source
/// of truth for the wire names.
pub const OPTIONAL_EFFECTS: &[&str] = &["visitFile", "clipboard", "editDocument", "openMergeTool"];
/// Optional prompt kinds a client may declare in `capabilities.experimental.magit`.
///
/// Also exported by `scripts/generate_schema.rs` as the committed
/// `docs/schema/shared-lists.json` artifact, so this array is the single source
/// of truth for the wire names.
pub const OPTIONAL_PROMPT_KINDS: &[&str] = &["confirm", "text", "choice", "multiChoice", "secret"];
