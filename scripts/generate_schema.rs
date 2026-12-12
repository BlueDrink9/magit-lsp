//! Directional JSON Schema generation for Plain wire payloads.

#[path = "example_recordings.rs"]
pub mod example_recordings;
#[path = "schema_luals.rs"]
pub mod schema_luals;
#[path = "schema_markdown.rs"]
pub mod schema_markdown;
#[path = "schema_typescript.rs"]
pub mod schema_typescript;

use lsp_types::request::Request;
use magit_lsp::protocol::{
    ViewCloseParams, ViewCloseRequest, ViewEffectsParams, ViewInvokeParams, ViewInvokeRequest,
    ViewInvokeResponse, ViewKeyParams, ViewKeyRequest, ViewKeymapParams, ViewOpenParams,
    ViewOpenRequest, ViewPickParams, ViewPickRespondParams, ViewPickRespondRequest,
    ViewPromptParams, ViewPromptRespondParams, ViewPromptRespondRequest, ViewRender,
    ViewRenderedParams, ViewResizeParams, ViewResyncParams, ViewResyncRequest, ViewSetModeParams,
    ViewSetModeRequest, VIEW_EFFECTS, VIEW_KEYMAP, VIEW_PICK, VIEW_PROMPT, VIEW_RENDER,
    VIEW_RENDERED, VIEW_RESIZE,
};
use magit_lsp::view::ViewDescriptor;
use magit_lsp::wire::{OPTIONAL_EFFECTS, OPTIONAL_PROMPT_KINDS};
use schemars::generate::SchemaSettings;
use schemars::JsonSchema;
use serde_json::Value;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Wire direction a payload schema describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Client-to-server input, generated from the deserialization contract.
    Input,
    /// Server-to-client output, generated from the serialization contract.
    Output,
}

/// One committed schema artifact under `docs/schema/`.
pub struct Artifact {
    /// File name relative to `docs/schema/`.
    pub file: &'static str,
    /// Generated root schema.
    pub schema: Value,
}

/// Generate the root schema for one payload using the requested wire direction.
pub fn directional_schema<T: JsonSchema>(direction: Direction) -> Value {
    let settings = match direction {
        Direction::Input => SchemaSettings::draft2020_12().for_deserialize(),
        Direction::Output => SchemaSettings::draft2020_12().for_serialize(),
    };
    let schema = settings.into_generator().into_root_schema_for::<T>();
    serde_json::to_value(schema).expect("generated schema must serialize")
}

/// Whether a cataloged method carries a result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MethodKind {
    /// A client-initiated request with an explicit result.
    Request,
    /// A one-way notification, which never has a result.
    Notification,
}

/// Reference from a catalog entry to a wire payload schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Payload {
    /// A Rust wire type with its generated artifact under `docs/schema/`.
    Schema {
        /// Rust type name carried in the catalog.
        rust_type: &'static str,
        /// Artifact file name relative to `docs/schema/`.
        file: &'static str,
    },
    /// `serde_json::Value`: unconstrained JSON with no generated artifact.
    UnconstrainedJson,
}

impl Payload {
    /// Rust type name recorded in the catalog.
    pub fn rust_type(&self) -> &'static str {
        match self {
            Payload::Schema { rust_type, .. } => rust_type,
            Payload::UnconstrainedJson => "Value",
        }
    }

    /// Artifact file name, or `None` for unconstrained JSON.
    pub fn file(&self) -> Option<&'static str> {
        match self {
            Payload::Schema { file, .. } => Some(file),
            Payload::UnconstrainedJson => None,
        }
    }
}

/// One custom protocol method in the hand-maintained catalog.
pub struct MethodEntry {
    /// Wire method or notification name.
    pub method: &'static str,
    /// Direction of the initiating message.
    pub direction: Direction,
    /// Request or one-way notification.
    pub kind: MethodKind,
    /// Payload carried by the initiating message.
    pub params: Payload,
    /// Request result schema; `None` for notifications.
    pub result: Option<Payload>,
}

/// Reference a generated artifact for a Rust wire type.
fn schema_payload<T: JsonSchema>(file: &'static str) -> Payload {
    Payload::Schema {
        rust_type: std::any::type_name::<T>()
            .rsplit("::")
            .next()
            .expect("type name has a segment"),
        file,
    }
}

/// Hand-maintained catalog of the project's custom protocol methods.
///
/// Method names come from the request trait constants and notification
/// constants in `src/protocol.rs`; payloads reference the directional roots.
pub fn methods() -> Vec<MethodEntry> {
    vec![
        MethodEntry {
            method: <ViewOpenRequest as Request>::METHOD,
            direction: Direction::Input,
            kind: MethodKind::Request,
            params: schema_payload::<ViewOpenParams>("view-open-params.json"),
            result: Some(schema_payload::<ViewDescriptor>("view-descriptor.json")),
        },
        MethodEntry {
            method: <ViewCloseRequest as Request>::METHOD,
            direction: Direction::Input,
            kind: MethodKind::Request,
            params: schema_payload::<ViewCloseParams>("view-close-params.json"),
            result: Some(Payload::UnconstrainedJson),
        },
        MethodEntry {
            method: <ViewInvokeRequest as Request>::METHOD,
            direction: Direction::Input,
            kind: MethodKind::Request,
            params: schema_payload::<ViewInvokeParams>("view-invoke-params.json"),
            result: Some(schema_payload::<ViewInvokeResponse>(
                "view-invoke-response.json",
            )),
        },
        MethodEntry {
            method: <ViewKeyRequest as Request>::METHOD,
            direction: Direction::Input,
            kind: MethodKind::Request,
            params: schema_payload::<ViewKeyParams>("view-key-params.json"),
            result: Some(schema_payload::<ViewInvokeResponse>(
                "view-invoke-response.json",
            )),
        },
        MethodEntry {
            method: <ViewSetModeRequest as Request>::METHOD,
            direction: Direction::Input,
            kind: MethodKind::Request,
            params: schema_payload::<ViewSetModeParams>("view-set-mode-params.json"),
            result: Some(schema_payload::<ViewInvokeResponse>(
                "view-invoke-response.json",
            )),
        },
        MethodEntry {
            method: <ViewResyncRequest as Request>::METHOD,
            direction: Direction::Input,
            kind: MethodKind::Request,
            params: schema_payload::<ViewResyncParams>("view-resync-params.json"),
            result: Some(schema_payload::<ViewRender>("view-render.json")),
        },
        MethodEntry {
            method: <ViewPromptRespondRequest as Request>::METHOD,
            direction: Direction::Input,
            kind: MethodKind::Request,
            params: schema_payload::<ViewPromptRespondParams>("view-prompt-respond-params.json"),
            result: Some(Payload::UnconstrainedJson),
        },
        MethodEntry {
            method: <ViewPickRespondRequest as Request>::METHOD,
            direction: Direction::Input,
            kind: MethodKind::Request,
            params: schema_payload::<ViewPickRespondParams>("view-pick-respond-params.json"),
            result: Some(Payload::UnconstrainedJson),
        },
        MethodEntry {
            method: VIEW_RENDER,
            direction: Direction::Output,
            kind: MethodKind::Notification,
            params: schema_payload::<ViewRender>("view-render.json"),
            result: None,
        },
        MethodEntry {
            method: VIEW_EFFECTS,
            direction: Direction::Output,
            kind: MethodKind::Notification,
            params: schema_payload::<ViewEffectsParams>("view-effects-params.json"),
            result: None,
        },
        MethodEntry {
            method: VIEW_KEYMAP,
            direction: Direction::Output,
            kind: MethodKind::Notification,
            params: schema_payload::<ViewKeymapParams>("view-keymap-params.json"),
            result: None,
        },
        MethodEntry {
            method: VIEW_PROMPT,
            direction: Direction::Output,
            kind: MethodKind::Notification,
            params: schema_payload::<ViewPromptParams>("view-prompt-params.json"),
            result: None,
        },
        MethodEntry {
            method: VIEW_PICK,
            direction: Direction::Output,
            kind: MethodKind::Notification,
            params: schema_payload::<ViewPickParams>("view-pick-params.json"),
            result: None,
        },
        MethodEntry {
            method: VIEW_RENDERED,
            direction: Direction::Input,
            kind: MethodKind::Notification,
            params: schema_payload::<ViewRenderedParams>("view-rendered-params.json"),
            result: None,
        },
        MethodEntry {
            method: VIEW_RESIZE,
            direction: Direction::Input,
            kind: MethodKind::Notification,
            params: schema_payload::<ViewResizeParams>("view-resize-params.json"),
            result: None,
        },
    ]
}

/// Render one payload reference as catalog JSON.
fn payload_json(payload: &Payload) -> Value {
    match payload {
        Payload::Schema { rust_type, file } => serde_json::json!({
            "type": rust_type,
            "schema": file,
        }),
        Payload::UnconstrainedJson => serde_json::json!({
            "type": "Value",
            "unconstrained": true,
        }),
    }
}

/// Build the deterministic custom-method catalog committed as `methods.json`.
pub fn methods_catalog() -> Value {
    let methods: Vec<Value> = methods()
        .iter()
        .map(|entry| {
            serde_json::json!({
                "method": entry.method,
                "kind": match entry.kind {
                    MethodKind::Request => "request",
                    MethodKind::Notification => "notification",
                },
                "direction": match entry.direction {
                    Direction::Input => "clientToServer",
                    Direction::Output => "serverToClient",
                },
                "params": payload_json(&entry.params),
                "result": entry.result.as_ref().map(payload_json),
            })
        })
        .collect();
    serde_json::json!({
        "$comment": "Hand-maintained custom protocol method catalog; method names come from src/protocol.rs.",
        "methods": methods,
    })
}

/// One generated client module carrying the shared capability lists.
pub struct ClientListFile {
    /// Repository-relative output path.
    pub path: &'static str,
    /// Complete generated file text.
    pub text: String,
}

/// Repository-relative path of the generated Lua shared-list module.
pub const LUA_SHARED_PATH: &str = "clients/neovim/lua/magit-lsp/shared.lua";
/// Repository-relative path of the generated VSCode shared-list module.
pub const VSCODE_SHARED_PATH: &str = "clients/vscode/types/shared-lists.js";

/// Render one wire name as a double-quoted Lua string literal.
///
/// Double quotes and backslashes are escaped so the output matches StyLua's
/// `AutoPreferDouble` hook-formatted bytes.
pub fn lua_string(name: &str) -> String {
    let mut out = String::from("\"");
    for character in name.chars() {
        match character {
            '"' | '\\' => {
                out.push('\\');
                out.push(character);
            }
            _ => out.push(character),
        }
    }
    out.push('"');
    out
}

/// Render one wire-name list as a Lua table literal.
fn lua_list(names: &[&str]) -> String {
    let items: Vec<String> = names.iter().map(|name| lua_string(name)).collect();
    format!("{{ {} }}", items.join(", "))
}

/// Render a name list as an indented JavaScript array of quoted strings.
fn javascript_list(names: &[&str], indent: &str) -> String {
    let items: Vec<String> = names
        .iter()
        .map(|name| {
            format!(
                "{indent}{}",
                serde_json::to_string(name).expect("name serializes")
            )
        })
        .collect();
    format!(
        "[\n{}\n{}]",
        items.join(",\n"),
        &indent[..indent.len().saturating_sub(2)]
    )
}

/// Generate the client-loadable shared-list modules from the typed constants.
///
/// Both clients require these modules instead of re-declaring the wire names, so
/// the committed `shared-lists.json` artifact and these modules stay in lockstep
/// with `src/presentation/mod.rs`.
pub fn client_list_files() -> Vec<ClientListFile> {
    let lua = format!(
        "-- Generated by scripts/generate_schema.rs from src/presentation/mod.rs; do not edit.\n\
         -- Run `make update-schema` to regenerate.\n\
         \n\
         --- Shared capability name lists mirrored from the server's typed constants.\n\
         ---@class MagitSharedLists\n\
         ---@field optional_effects string[] Optional effects a client may declare.\n\
         ---@field optional_prompt_kinds string[] Optional prompt kinds a client may declare.\n\
         \n\
         --- Optional effects a client may declare in `capabilities.experimental.magit`.\n\
         ---@type string[]\n\
         local optional_effects = {effects}\n\
         \n\
         --- Optional prompt kinds a client may declare in `capabilities.experimental.magit`.\n\
         ---@type string[]\n\
         local optional_prompt_kinds = {prompts}\n\
         \n\
         ---@type MagitSharedLists\n\
         return {{\n\
         \x20 optional_effects = optional_effects,\n\
         \x20 optional_prompt_kinds = optional_prompt_kinds,\n\
         }}\n",
        effects = lua_list(OPTIONAL_EFFECTS),
        prompts = lua_list(OPTIONAL_PROMPT_KINDS),
    );
    let javascript = format!(
        "'use strict';\n\
         \n\
         // Generated by scripts/generate_schema.rs from src/presentation/mod.rs; do not edit.\n\
         // Run `make update-schema` to regenerate.\n\
         \n\
         /** Optional effects a client may declare in `capabilities.experimental.magit`. @type {{readonly string[]}} */\n\
         const optionalEffects = Object.freeze({effects});\n\
         \n\
         /** Optional prompt kinds a client may declare in `capabilities.experimental.magit`. @type {{readonly string[]}} */\n\
         const optionalPromptKinds = Object.freeze({prompts});\n\
         \n\
         module.exports = {{ optionalEffects, optionalPromptKinds }};\n",
        effects = javascript_list(OPTIONAL_EFFECTS, "  "),
        prompts = javascript_list(OPTIONAL_PROMPT_KINDS, "  "),
    );
    vec![
        ClientListFile {
            path: LUA_SHARED_PATH,
            text: lua,
        },
        ClientListFile {
            path: VSCODE_SHARED_PATH,
            text: javascript,
        },
    ]
}

/// Build the deterministic shared capability lists committed as
/// `shared-lists.json`.
///
/// The lists are data, not payload schemas: every client consumes them directly
/// instead of re-declaring the names.
pub fn shared_lists() -> Value {
    serde_json::json!({
        "$comment": "Generated from src/presentation/mod.rs; do not edit by hand.",
        "optionalEffects": OPTIONAL_EFFECTS,
        "optionalPromptKinds": OPTIONAL_PROMPT_KINDS,
    })
}

/// Generate every committed artifact in stable file order.
pub fn artifacts() -> Vec<Artifact> {
    vec![
        Artifact {
            file: "plain-action-params.json",
            schema: directional_schema::<magit_lsp::dispatch::PlainActionParams>(Direction::Input),
        },
        Artifact {
            file: "edit-confirm-params.json",
            schema: directional_schema::<magit_lsp::protocol::EditConfirmParams>(Direction::Input),
        },
        Artifact {
            file: "edit-abort-params.json",
            schema: directional_schema::<magit_lsp::protocol::EditAbortParams>(Direction::Input),
        },
        Artifact {
            file: "edit-confirmation.json",
            schema: directional_schema::<magit_lsp::protocol::EditConfirmation>(Direction::Output),
        },
        Artifact {
            file: "edit-abort-result.json",
            schema: directional_schema::<magit_lsp::protocol::EditAbortResult>(Direction::Output),
        },
        Artifact {
            file: "effect.json",
            schema: directional_schema::<magit_lsp::protocol::Effect>(Direction::Output),
        },
        Artifact {
            file: "menu.json",
            schema: directional_schema::<magit_lsp::menu::Menu>(Direction::Output),
        },
        Artifact {
            file: "view-render.json",
            schema: directional_schema::<magit_lsp::protocol::ViewRender>(Direction::Output),
        },
        Artifact {
            file: "view-open-params.json",
            schema: directional_schema::<magit_lsp::protocol::ViewOpenParams>(Direction::Input),
        },
        Artifact {
            file: "view-descriptor.json",
            schema: directional_schema::<magit_lsp::view::ViewDescriptor>(Direction::Output),
        },
        Artifact {
            file: "view-close-params.json",
            schema: directional_schema::<magit_lsp::protocol::ViewCloseParams>(Direction::Input),
        },
        Artifact {
            file: "view-invoke-params.json",
            schema: directional_schema::<magit_lsp::protocol::ViewInvokeParams>(Direction::Input),
        },
        Artifact {
            file: "view-invoke-response.json",
            schema: directional_schema::<magit_lsp::protocol::ViewInvokeResponse>(
                Direction::Output,
            ),
        },
        Artifact {
            file: "view-key-params.json",
            schema: directional_schema::<magit_lsp::protocol::ViewKeyParams>(Direction::Input),
        },
        Artifact {
            file: "view-set-mode-params.json",
            schema: directional_schema::<magit_lsp::protocol::ViewSetModeParams>(Direction::Input),
        },
        Artifact {
            file: "view-resync-params.json",
            schema: directional_schema::<magit_lsp::protocol::ViewResyncParams>(Direction::Input),
        },
        Artifact {
            file: "view-rendered-params.json",
            schema: directional_schema::<magit_lsp::protocol::ViewRenderedParams>(Direction::Input),
        },
        Artifact {
            file: "view-resize-params.json",
            schema: directional_schema::<magit_lsp::protocol::ViewResizeParams>(Direction::Input),
        },
        Artifact {
            file: "view-effects-params.json",
            schema: directional_schema::<magit_lsp::protocol::ViewEffectsParams>(Direction::Output),
        },
        Artifact {
            file: "view-keymap-params.json",
            schema: directional_schema::<magit_lsp::protocol::ViewKeymapParams>(Direction::Output),
        },
        Artifact {
            file: "view-prompt-params.json",
            schema: directional_schema::<magit_lsp::protocol::ViewPromptParams>(Direction::Output),
        },
        Artifact {
            file: "view-prompt-respond-params.json",
            schema: directional_schema::<magit_lsp::protocol::ViewPromptRespondParams>(
                Direction::Input,
            ),
        },
        Artifact {
            file: "view-pick-params.json",
            schema: directional_schema::<magit_lsp::protocol::ViewPickParams>(Direction::Output),
        },
        Artifact {
            file: "view-pick-respond-params.json",
            schema: directional_schema::<magit_lsp::protocol::ViewPickRespondParams>(
                Direction::Input,
            ),
        },
        Artifact {
            file: "methods.json",
            schema: methods_catalog(),
        },
        Artifact {
            file: "shared-lists.json",
            schema: shared_lists(),
        },
    ]
}

/// Schema for the `capabilities.experimental.magit` declaration.
///
/// The declaration is an initialize capability input rather than a custom
/// method payload, so it is committed and drift-checked with the payload
/// artifacts but does not feed the payload-table or client-type generators.
pub fn capability_artifact() -> Artifact {
    Artifact {
        file: "rich-capabilities.json",
        schema: directional_schema::<magit_lsp::presentation::RichCapabilityDeclaration>(
            Direction::Input,
        ),
    }
}

/// Every artifact the pipeline writes and drift-checks.
///
/// Payload artifacts keep their stable order; the capability declaration is
/// appended because it is not a payload root consumed by client generators.
pub fn committed_artifacts() -> Vec<Artifact> {
    let mut all = artifacts();
    all.push(capability_artifact());
    all
}

/// Render one artifact as deterministic pretty JSON with a trailing newline.
pub fn render(artifact: &Artifact) -> String {
    let mut out = serde_json::to_string_pretty(&artifact.schema)
        .expect("generated schema must render as JSON");
    out.push('\n');
    out
}

/// One generated client file with formatter-canonical bytes.
struct FormattedClientFile {
    /// Repository-relative output path.
    path: &'static str,
    /// Formatter-canonical file text.
    text: String,
}

/// Repository root of the generator, independent of the output root.
///
/// Schema fixtures write into a temporary directory, so tool and config
/// resolution must not follow the output root.
fn repository_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Pipe `raw` through StyLua from `PATH`, failing readably instead of
/// falling back to unformatted text.
fn run_stylua(repo_root: &Path, output_path: &str, raw: &str) -> std::io::Result<String> {
    let config = repo_root.join(".stylua.toml");
    let mut child = Command::new("stylua")
        .args([
            "--config-path",
            &config.to_string_lossy(),
            "--stdin-filepath",
            output_path,
            "-",
        ])
        .current_dir(repo_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            std::io::Error::new(
                error.kind(),
                format!("cannot run stylua from PATH (install StyLua 2.6.0): {error}"),
            )
        })?;
    child
        .stdin
        .take()
        .expect("stylua stdin is piped")
        .write_all(raw.as_bytes())?;
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "stylua failed for {output_path}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ));
    }
    String::from_utf8(output.stdout).map_err(|error| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("stylua emitted non-UTF-8 bytes for {output_path}: {error}"),
        )
    })
}

/// Pipe `raw` through Prettier from `PATH`, failing readably instead of
/// falling back to unformatted text.
fn run_prettier(repo_root: &Path, output_path: &str, raw: &str) -> std::io::Result<String> {
    let config = repo_root.join(".prettierrc.json");
    #[cfg(windows)]
    let executable = "prettier.cmd";
    #[cfg(not(windows))]
    let executable = "prettier";
    let mut child = Command::new(executable)
        .args([
            "--config",
            &config.to_string_lossy(),
            "--stdin-filepath",
            output_path,
        ])
        .current_dir(repo_root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            std::io::Error::new(
                error.kind(),
                format!("cannot run {executable} from PATH (install Prettier 3.9.10, or use the flake dev shell on Linux): {error}"),
            )
        })?;
    child
        .stdin
        .take()
        .expect("prettier stdin is piped")
        .write_all(raw.as_bytes())?;
    let output = child.wait_with_output()?;
    if !output.status.success() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "prettier failed for {output_path}: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ),
        ));
    }
    String::from_utf8(output.stdout).map_err(|error| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("prettier emitted non-UTF-8 bytes for {output_path}: {error}"),
        )
    })
}

/// Format the four generated client sources through their owning formatters.
///
/// Raw schema/type renderers stay pure; this pass canonicalizes their text so
/// committed bytes match what the formatters would produce. The two Lua files
/// go through StyLua from `PATH`, the two JS/TS files through Prettier from
/// `PATH` (Prettier 3.9.10 installed natively, or the flake dev shell on
/// Linux). Repository config and the output
/// pathname travel explicitly in
/// stdin/filepath mode, resolved from the generator's repository root rather
/// than the output root.
fn formatted_client_files() -> std::io::Result<Vec<FormattedClientFile>> {
    let repo_root = repository_root();
    let annotations = schema_luals::protocol_annotations()
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let declarations = schema_typescript::protocol_declarations()
        .map_err(|error| std::io::Error::new(std::io::ErrorKind::InvalidData, error))?;
    let lists = client_list_files();
    let lua_shared = lists
        .iter()
        .find(|file| file.path == LUA_SHARED_PATH)
        .expect("client lists include the Lua shared module");
    let vscode_shared = lists
        .iter()
        .find(|file| file.path == VSCODE_SHARED_PATH)
        .expect("client lists include the VSCode shared module");
    let raw = [
        (annotations.path, annotations.text, false),
        (lua_shared.path, lua_shared.text.clone(), false),
        (declarations.path, declarations.text, true),
        (vscode_shared.path, vscode_shared.text.clone(), true),
    ];
    let mut out = Vec::with_capacity(raw.len());
    for (path, text, is_web) in raw {
        let formatted = if is_web {
            run_prettier(&repo_root, path, &text)?
        } else {
            run_stylua(&repo_root, path, &text)?
        };
        out.push(FormattedClientFile {
            path,
            text: formatted,
        });
    }
    Ok(out)
}

/// Write every artifact under `root/docs/schema` plus the generated client
/// declarations and LuaLS annotations.
pub fn write_all(root: &Path) -> std::io::Result<()> {
    let clients = formatted_client_files()?;
    let declarations = clients
        .iter()
        .find(|file| file.path == schema_typescript::DECLARATION_PATH)
        .expect("formatted clients include the TypeScript declarations");
    let annotations = clients
        .iter()
        .find(|file| file.path == schema_luals::ANNOTATION_PATH)
        .expect("formatted clients include the LuaLS annotations");
    let dir = root.join("docs/schema");
    fs::create_dir_all(&dir)?;
    for artifact in committed_artifacts() {
        fs::write(dir.join(artifact.file), render(&artifact))?;
    }
    let path = root.join(declarations.path);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, &declarations.text)?;
    let path = root.join(annotations.path);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, &annotations.text)?;
    for file in clients
        .iter()
        .filter(|file| file.path == LUA_SHARED_PATH || file.path == VSCODE_SHARED_PATH)
    {
        let path = root.join(file.path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, &file.text)?;
    }
    schema_markdown::write(root)?;
    Ok(())
}

/// Compare fresh generation with every committed artifact.
///
/// Returns one relative path per stale or missing file.
pub fn stale_files(root: &Path) -> std::io::Result<Vec<PathBuf>> {
    let clients = formatted_client_files()?;
    let dir = root.join("docs/schema");
    let mut stale = Vec::new();
    for artifact in committed_artifacts() {
        let path = dir.join(artifact.file);
        let fresh = render(&artifact);
        let committed = fs::read_to_string(&path).unwrap_or_default();
        if committed != fresh {
            stale.push(PathBuf::from("docs/schema").join(artifact.file));
        }
    }
    for file in &clients {
        let path = root.join(file.path);
        let committed = fs::read_to_string(&path).unwrap_or_default();
        if committed != file.text {
            stale.push(PathBuf::from(file.path));
        }
    }
    stale.extend(schema_markdown::stale_paths(root)?);
    Ok(stale)
}
