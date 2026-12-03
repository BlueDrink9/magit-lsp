//! Configuration: TOML loading, includes, layering and hot reload (§3.18).
//!
//! Layers run from lowest to highest precedence: built-in defaults, the shipped
//! profile (its bindings are consulted by the keymap resolver, not copied into
//! the user config), the user config with its includes, the client's
//! `initializationOptions`, and finally a trusted per-repository
//! `.magit-lsp.toml`. Tables merge key by key; arrays and scalars replace.

use crate::keymap::{self, EditorMode, Keymap};
use crate::keys::KeyChord;
use crate::quirks;
use std::collections::BTreeMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use toml_edit::{Array, Document, DocumentMut, InlineTable, Item, Table, Value as TomlValue};

/// Environment variable naming the config file when no flag is given.
pub const CONFIG_ENV: &str = "MAGIT_LSP_CONFIG";

/// View scopes the server resolves keymaps for.
pub const VIEW_SCOPES: &[&str] = &[
    "common",
    "status",
    "log",
    "log.select",
    "revision",
    "diff",
    "refs",
    "select",
    "menu",
    "rebase-todo",
    "commit-message",
    "process-log",
];

/// A shipped default profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Standard,
    Vim,
}

impl Profile {
    /// The profile name as written in config.
    pub fn as_str(self) -> &'static str {
        match self {
            Profile::Standard => "standard",
            Profile::Vim => "vim",
        }
    }

    /// Parse a profile name.
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "standard" => Ok(Profile::Standard),
            "vim" => Ok(Profile::Vim),
            other => Err(format!(
                "unknown profile `{other}`; expected `standard` or `vim`"
            )),
        }
    }

    /// The profile's TOML source, shipped inside the binary.
    pub fn source(self) -> &'static str {
        match self {
            Profile::Standard => include_str!("../profiles/standard.toml"),
            Profile::Vim => include_str!("../profiles/vim.toml"),
        }
    }

    /// The label used in error messages for this profile.
    pub fn file_label(self) -> PathBuf {
        PathBuf::from(format!("profiles/{}.toml", self.as_str()))
    }
}

/// Where a binding was declared, for file:line error messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Origin {
    pub file: PathBuf,
    pub line: usize,
}

/// A parsed binding declaration: keys plus the editor modes it applies in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BindingSpec {
    pub keys: Vec<KeyChord>,
    pub modes: Vec<EditorMode>,
}

impl BindingSpec {
    /// A binding active in both editor modes.
    pub fn new(keys: Vec<KeyChord>) -> Self {
        Self {
            keys,
            modes: vec![EditorMode::Normal, EditorMode::Visual],
        }
    }
}

/// Bindings declared for one scope.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScopeKeys {
    /// Command name (as written) → declaration.
    pub commands: BTreeMap<String, BindingSpec>,
    /// Key chords removed from the profile's bindings for this scope.
    pub unbind: Vec<KeyChord>,
    /// Where each command name was declared.
    pub origins: BTreeMap<String, Origin>,
}

/// User-level key overrides, keyed by scope.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KeysConfig {
    pub scopes: BTreeMap<String, ScopeKeys>,
}

impl KeysConfig {
    fn merge(&mut self, other: KeysConfig) {
        for (scope, keys) in other.scopes {
            let entry = self.scopes.entry(scope).or_default();
            for (name, spec) in keys.commands {
                entry.commands.insert(name.clone(), spec);
                if let Some(origin) = keys.origins.get(&name) {
                    entry.origins.insert(name, origin.clone());
                }
            }
            if !keys.unbind.is_empty() {
                entry.unbind = keys.unbind;
            }
        }
    }
}

/// How much context `git diff` shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffSettings {
    pub context: u32,
    /// keep-for: TASKS §3.18 configuration schema; currently parsed but not applied (R-5.5).
    pub whitespace: Option<String>,
}

/// How the interactive status view's deferred opening is seeded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StatusOpen {
    /// Closed first render, expanded by a background fetch that beats the open
    /// promise. The product default.
    #[default]
    Auto,
    /// Fully expanded from the first ready render, like the synchronous open.
    Open,
    /// Closed, with no background fetch.
    Collapsed,
}

impl StatusOpen {
    /// The value as written in config.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Open => "open",
            Self::Collapsed => "collapsed",
        }
    }

    /// Parse a `sections.default_visibility` value.
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "auto" => Some(Self::Auto),
            "open" => Some(Self::Open),
            "collapsed" => Some(Self::Collapsed),
            _ => None,
        }
    }
}

/// Section ordering and initial visibility.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionSettings {
    /// keep-for: TASKS §3.18 typed layering decision; currently inactive.
    pub order: Option<Vec<String>>,
    /// The interactive status opening's seeded state; `None` is [`StatusOpen::Auto`].
    pub default_visibility: Option<StatusOpen>,
}

/// Status view behaviour settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusSettings {
    /// Whether the status buffer opens with its key-hint line.
    pub key_hints: bool,
}

impl Default for StatusSettings {
    /// Hints render unless explicitly disabled.
    fn default() -> Self {
        Self { key_hints: true }
    }
}

/// UI behaviour settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiSettings {
    /// keep-for: TASKS §3.18 config schema; discard execution is implemented (R-3.6); setting currently inactive.
    pub confirm_discard: bool,
}

/// Log view defaults.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogSettings {
    /// keep-for: TASKS §3.18 config schema; parsed but currently not applied (R-5.1).
    pub default_args: Vec<String>,
    /// keep-for: TASKS §3.18 config schema; parsed but currently not applied (R-5.1).
    pub margin: Option<u32>,
}

/// How action titles are rendered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TitleStyle {
    /// Titles are rendered without decoration.
    #[default]
    Plain,
    /// Titles show a highlighted mnemonic character.
    Mnemonic,
    /// Titles show the action's path.
    Path,
    /// Titles show a path with a highlighted mnemonic character.
    MnemonicPath,
}

impl TitleStyle {
    /// The style name as written in config.
    pub fn as_str(self) -> &'static str {
        match self {
            TitleStyle::Plain => "plain",
            TitleStyle::Mnemonic => "mnemonic",
            TitleStyle::Path => "path",
            TitleStyle::MnemonicPath => "mnemonicPath",
        }
    }

    /// Parse a title style name.
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "plain" => Ok(TitleStyle::Plain),
            "mnemonic" => Ok(TitleStyle::Mnemonic),
            "path" => Ok(TitleStyle::Path),
            "mnemonicPath" => Ok(TitleStyle::MnemonicPath),
            other => Err(format!(
                "unknown title_style `{other}`; expected `plain`, `mnemonic`, `path` or `mnemonicPath`"
            )),
        }
    }
}

/// Action presentation settings.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ActionsSettings {
    /// How action titles are rendered.
    pub title_style: TitleStyle,
}

/// Settings for the Plain presentation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlainSettings {
    /// Maximum section size before Plain rendering should collapse it.
    pub max_section_lines: u32,
    /// Maximum time in milliseconds to wait for a paired delete/insert key edit.
    pub keys_pair_timeout_ms: u64,
    /// Default Plain key-policy choice, disabled unless explicitly enabled.
    pub keys_default: bool,
    /// Per-client Plain key-policy choices, keyed by exact `clientInfo.name`.
    pub keys_clients: BTreeMap<String, bool>,
}

/// Stable source for an effective Plain key-policy choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlainKeysSource {
    /// The built-in disabled default.
    BuiltIn,
    /// The configured user-wide default.
    UserDefault,
    /// A matching exact client-name setting.
    ExactClient,
    /// The per-document toggle.
    Document,
    /// A quirk prohibition that forces the setting off.
    Quirk,
}

/// Effective Plain key-policy state and the layer that selected it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EffectivePlainKeys {
    /// Whether key policy is enabled.
    pub enabled: bool,
    /// The highest-precedence source that selected the state.
    pub source: PlainKeysSource,
}

/// Resolve key-policy settings without consulting repository state.
pub fn resolve_plain_keys(
    settings: &PlainSettings,
    client_name: Option<&str>,
    document: Option<bool>,
    quirk_allowed: bool,
) -> EffectivePlainKeys {
    if !quirk_allowed {
        return EffectivePlainKeys {
            enabled: false,
            source: PlainKeysSource::Quirk,
        };
    }
    if let Some(enabled) = document {
        return EffectivePlainKeys {
            enabled,
            source: PlainKeysSource::Document,
        };
    }
    if let Some(enabled) = client_name
        .and_then(|name| settings.keys_clients.get(name))
        .copied()
    {
        return EffectivePlainKeys {
            enabled,
            source: PlainKeysSource::ExactClient,
        };
    }
    if settings.keys_default {
        return EffectivePlainKeys {
            enabled: true,
            source: PlainKeysSource::UserDefault,
        };
    }
    EffectivePlainKeys {
        enabled: false,
        source: PlainKeysSource::BuiltIn,
    }
}

/// Pick preference limits, global or per client name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PickSettings {
    /// Maximum number of items a pick may offer, regardless of client.
    pub max_items: Option<usize>,
    /// Per-client item limits, keyed by `clientInfo.name`.
    pub clients: BTreeMap<String, usize>,
}

/// The fully resolved configuration.
#[derive(Debug, Clone)]
pub struct Config {
    pub profile: Profile,
    pub trust_repo_config: bool,
    pub keys: KeysConfig,
    /// Validated per-client quirk overrides, layered by quirk identifier.
    pub quirks: BTreeMap<String, bool>,
    pub diff: DiffSettings,
    pub sections: SectionSettings,
    pub status: StatusSettings,
    pub ui: UiSettings,
    pub log: LogSettings,
    pub actions: ActionsSettings,
    /// Plain presentation settings.
    pub plain: PlainSettings,
    /// Pick preference limits.
    pub pick: PickSettings,
    /// File basenames used for the Plain presentation document (default `.magit`).
    pub presentation_files: Vec<String>,
    /// Every file that contributed, for the watcher.
    pub files: Vec<PathBuf>,
}

/// Whether a path is one of the configured Plain presentation documents.
pub fn is_presentation_file(path: &Path, names: &[String]) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| names.iter().any(|candidate| candidate == name))
}

impl Default for Config {
    fn default() -> Self {
        Self {
            profile: Profile::Vim,
            trust_repo_config: false,
            keys: KeysConfig::default(),
            quirks: BTreeMap::new(),
            diff: DiffSettings {
                context: 3,
                whitespace: None,
            },
            sections: SectionSettings {
                order: None,
                default_visibility: None,
            },
            status: StatusSettings::default(),
            ui: UiSettings {
                confirm_discard: true,
            },
            log: LogSettings {
                default_args: Vec::new(),
                margin: None,
            },
            actions: ActionsSettings::default(),
            plain: PlainSettings {
                max_section_lines: 400,
                keys_pair_timeout_ms: 250,
                keys_default: false,
                keys_clients: BTreeMap::new(),
            },
            pick: PickSettings::default(),
            presentation_files: vec![".magit".to_owned()],
            files: Vec::new(),
        }
    }
}

impl Config {
    /// The interactive status opening's seeded state.
    pub fn status_open(&self) -> StatusOpen {
        self.sections.default_visibility.unwrap_or_default()
    }

    /// Whether the status buffer renders its key-hint line.
    pub fn status_key_hints(&self) -> bool {
        self.status.key_hints
    }
}

/// A configuration problem, optionally located in a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError {
    pub message: String,
    pub file: Option<PathBuf>,
    pub line: Option<usize>,
}

impl ConfigError {
    /// A problem with no file location.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            file: None,
            line: None,
        }
    }

    /// Attach a declaration's origin.
    pub fn at(mut self, origin: &Origin) -> Self {
        self.file = Some(origin.file.clone());
        if origin.line > 0 {
            self.line = Some(origin.line);
        }
        self
    }

    /// Attach a file and line.
    pub fn at_file_line(mut self, file: impl Into<PathBuf>, line: usize) -> Self {
        self.file = Some(file.into());
        if line > 0 {
            self.line = Some(line);
        }
        self
    }

    /// Attach only a file.
    pub fn at_file(mut self, file: impl Into<PathBuf>) -> Self {
        self.file = Some(file.into());
        self
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match (&self.file, self.line) {
            (Some(file), Some(line)) => {
                write!(f, "{}:{}: {}", file.display(), line, self.message)
            }
            (Some(file), None) => write!(f, "{}: {}", file.display(), self.message),
            _ => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for ConfigError {}

/// Everything needed to (re)load a configuration.
#[derive(Debug, Clone, Default)]
pub struct LoadOptions {
    /// An explicit `--config` path; takes precedence over [`CONFIG_ENV`].
    pub config_path: Option<PathBuf>,
    /// The repository whose `.magit-lsp.toml` may apply.
    pub repo_path: Option<PathBuf>,
    /// The client's `initializationOptions`.
    pub initialization: Option<serde_json::Value>,
}

/// Load and validate a configuration from all layers.
pub fn load_config(options: &LoadOptions) -> Result<Config, ConfigError> {
    let mut config = Config::default();
    let mut files = Vec::new();

    let resolved = resolve_config_path(options.config_path.as_deref());
    if let Some(path) = resolved {
        let explicit = options.config_path.is_some();
        if path.is_file() {
            let mut layered = Layered::default();
            let mut visiting = Vec::new();
            load_file(&path, &mut layered, &mut visiting)?;
            apply_layered(&mut config, layered);
            files.push(path);
        } else if explicit {
            return Err(ConfigError::new("config file not found").at_file(path));
        }
    }

    if let Some(init) = &options.initialization {
        apply_initialization(&mut config, init)?;
    }

    if config.trust_repo_config {
        if let Some(repo) = &options.repo_path {
            let repo_config = repo.join(".magit-lsp.toml");
            files.push(repo_config.clone());
            if repo_config.is_file() {
                let mut layered = Layered::default();
                let mut visiting = Vec::new();
                load_file(&repo_config, &mut layered, &mut visiting)?;
                // Per-repo config may only tune keys and display settings.
                layered.profile = None;
                layered.trust_repo_config = None;
                layered.plain_keys_default = None;
                layered.plain_keys_clients.clear();
                apply_layered(&mut config, layered);
                files.push(repo_config);
            }
        }
    }

    for file in files {
        if !config.files.contains(&file) {
            config.files.push(file);
        }
    }
    config.files.sort();
    config.files.dedup();

    // Resolving every scope validates unknown commands and conflicts.
    keymap::validate(&config)?;
    Ok(config)
}

/// Parse a shipped profile's bindings.
///
/// Shipped profiles are immutable for the process lifetime, so each profile is
/// parsed and validated once; later calls clone the cached result, keeping the
/// returned value independently owned and mutable.
pub fn profile_keys(profile: Profile) -> Result<KeysConfig, ConfigError> {
    profile_cache(profile)
        .get_or_init(|| parse_profile_keys(profile))
        .clone()
}

/// The process-wide parse cache, one slot per shipped profile.
fn profile_cache(profile: Profile) -> &'static OnceLock<Result<KeysConfig, ConfigError>> {
    static CACHES: [OnceLock<Result<KeysConfig, ConfigError>>; 2] =
        [OnceLock::new(), OnceLock::new()];
    &CACHES[profile_slot(profile)]
}

/// The cache slot index for `profile`.
fn profile_slot(profile: Profile) -> usize {
    match profile {
        Profile::Standard => 0,
        Profile::Vim => 1,
    }
}

/// Counts successful and failed embedded-profile parses in unit-test builds.
#[cfg(test)]
fn profile_parse_count(profile: Profile) -> usize {
    PROFILE_PARSES[profile_slot(profile)].load(Ordering::Relaxed)
}

/// Per-profile parse counter backing the cache-reuse regression test.
#[cfg(test)]
static PROFILE_PARSES: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];

/// Read and validate one shipped profile's source.
fn parse_profile_keys(profile: Profile) -> Result<KeysConfig, ConfigError> {
    #[cfg(test)]
    PROFILE_PARSES[profile_slot(profile)].fetch_add(1, Ordering::Relaxed);
    let source = profile.source();
    let file = profile.file_label();
    let doc = Document::<String>::parse(source.to_string())
        .map_err(|error| toml_error(&file, source, &error))?;
    let mut keys = KeysConfig::default();
    if let Some(item) = doc.get("keys") {
        let table = item.as_table().ok_or_else(|| {
            ConfigError::new("`keys` must be a table").at_file_line(&file, item_line(source, item))
        })?;
        apply_keys(table, &file, source, &mut keys)?;
    }
    Ok(keys)
}

/// The config path chosen from the flag, the environment, then the default.
pub fn resolve_config_path(cli: Option<&Path>) -> Option<PathBuf> {
    let env = std::env::var_os(CONFIG_ENV);
    resolve_config_path_from(cli, env.as_deref(), default_config_path())
}

/// Pure precedence helper: flag, then environment, then default.
pub fn resolve_config_path_from(
    cli: Option<&Path>,
    env: Option<&std::ffi::OsStr>,
    default: Option<PathBuf>,
) -> Option<PathBuf> {
    if let Some(path) = cli {
        return Some(path.to_path_buf());
    }
    if let Some(value) = env {
        return Some(PathBuf::from(value));
    }
    default
}

/// The OS config path: `$XDG_CONFIG_HOME/magit-lsp/config.toml` (or
/// `~/.config` on Unix), `~/Library/Application Support/magit-lsp/config.toml`
/// on macOS, `%APPDATA%\magit-lsp\config.toml` on Windows.
pub fn default_config_path() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .map(|base| base.join("magit-lsp").join("config.toml"))
    }
    #[cfg(target_os = "macos")]
    {
        dirs::config_dir().map(|base| base.join("magit-lsp").join("config.toml"))
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let base = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
        Some(base.join("magit-lsp").join("config.toml"))
    }
}

/// The allowlisted user-config settings the config menu can write.
///
/// Only keys with a live reader are writable; a key that is parsed but not
/// applied stays out of this list.
pub const SERVER_SETTINGS: &[&str] = &[
    "profile",
    "diff.context",
    "sections.default_visibility",
    "status.key_hints",
    "plain.max_section_lines",
    "actions.title_style",
    "pick.max_items",
];

/// The effective value of one allowlisted server setting, `unset` for an
/// absent optional number, or `None` for a setting outside the allowlist.
pub fn server_effective_value(config: &Config, setting: &str) -> Option<String> {
    match setting {
        "profile" => Some(config.profile.as_str().to_owned()),
        "diff.context" => Some(config.diff.context.to_string()),
        "sections.default_visibility" => Some(config.status_open().as_str().to_owned()),
        "status.key_hints" => Some(config.status.key_hints.to_string()),
        "plain.max_section_lines" => Some(config.plain.max_section_lines.to_string()),
        "actions.title_style" => Some(config.actions.title_style.as_str().to_owned()),
        "pick.max_items" => Some(
            config
                .pick
                .max_items
                .map_or_else(|| "unset".to_string(), |value| value.to_string()),
        ),
        _ => None,
    }
}

/// Write one allowlisted server setting to the resolved user config file.
///
/// `value` is the typed value text; `None` removes the key. The value is
/// validated with the same parser the loader uses before the file is touched,
/// and the document is edited with `toml_edit` so comments and unrelated
/// settings survive. Missing parent directories are created.
pub fn write_user_option(
    path: &Path,
    setting: &str,
    value: Option<&str>,
) -> Result<(), ConfigError> {
    let mut document = match std::fs::read_to_string(path) {
        Ok(source) => Document::<String>::parse(source)
            .map_err(|error| ConfigError::new(error.to_string()).at_file(path))?
            .into_mut(),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => DocumentMut::new(),
        Err(error) => return Err(ConfigError::new(error.to_string()).at_file(path)),
    };
    let parts: Vec<&str> = setting.split('.').collect();
    match value {
        Some(value) => {
            let item = server_value_item(setting, value)?;
            set_dotted(document.as_table_mut(), &parts, item)?;
        }
        None => {
            if !SERVER_SETTINGS.contains(&setting) {
                return Err(ConfigError::new(format!(
                    "unknown server setting `{setting}`"
                )));
            }
            remove_dotted(document.as_table_mut(), &parts);
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| ConfigError::new(error.to_string()).at_file(path))?;
    }
    std::fs::write(path, document.to_string())
        .map_err(|error| ConfigError::new(error.to_string()).at_file(path))
}

/// Validate and convert one typed server setting value into its TOML item.
fn server_value_item(setting: &str, raw: &str) -> Result<Item, ConfigError> {
    let item = match setting {
        "profile" => Item::Value(TomlValue::from(
            Profile::parse(raw).map_err(ConfigError::new)?.as_str(),
        )),
        "diff.context" => Item::Value(TomlValue::from(i64::from(
            raw.parse::<u32>()
                .map_err(|_| ConfigError::new("`diff.context` must be a non-negative integer"))?,
        ))),
        "sections.default_visibility" => Item::Value(TomlValue::from(
            StatusOpen::parse(raw)
                .ok_or_else(|| {
                    ConfigError::new(
                        "`sections.default_visibility` must be `auto`, `open` or `collapsed`",
                    )
                })?
                .as_str(),
        )),
        "status.key_hints" => {
            Item::Value(TomlValue::from(parse_toml_bool(raw).ok_or_else(|| {
                ConfigError::new("`status.key_hints` must be a boolean")
            })?))
        }
        "plain.max_section_lines" => {
            let value = raw.parse::<u32>().map_err(|_| {
                ConfigError::new("`plain.max_section_lines` must be a positive integer")
            })?;
            if value == 0 {
                return Err(ConfigError::new(
                    "`plain.max_section_lines` must be a positive integer",
                ));
            }
            Item::Value(TomlValue::from(i64::from(value)))
        }
        "actions.title_style" => Item::Value(TomlValue::from(
            TitleStyle::parse(raw).map_err(ConfigError::new)?.as_str(),
        )),
        "pick.max_items" => Item::Value(TomlValue::from(i64::from(
            raw.parse::<u32>()
                .map_err(|_| ConfigError::new("`pick.max_items` must be a non-negative integer"))?,
        ))),
        _ => {
            return Err(ConfigError::new(format!(
                "unknown server setting `{setting}`"
            )))
        }
    };
    Ok(item)
}

fn parse_toml_bool(raw: &str) -> Option<bool> {
    match raw.to_ascii_lowercase().as_str() {
        "true" | "yes" | "on" | "1" => Some(true),
        "false" | "no" | "off" | "0" => Some(false),
        _ => None,
    }
}

fn set_dotted(table: &mut Table, parts: &[&str], item: Item) -> Result<(), ConfigError> {
    let Some((first, rest)) = parts.split_first() else {
        return Ok(());
    };
    if rest.is_empty() {
        table.insert(first, item);
        return Ok(());
    }
    if !table.contains_key(first) {
        table.insert(first, Item::Table(Table::new()));
    }
    let Some(next) = table.get_mut(first).and_then(Item::as_table_mut) else {
        return Err(ConfigError::new(format!(
            "`{first}` must be a table to set this setting"
        )));
    };
    set_dotted(next, rest, item)
}

fn remove_dotted(table: &mut Table, parts: &[&str]) -> bool {
    let Some((first, rest)) = parts.split_first() else {
        return false;
    };
    if rest.is_empty() {
        return table.remove(first).is_some();
    }
    table
        .get_mut(first)
        .and_then(Item::as_table_mut)
        .is_some_and(|next| remove_dotted(next, rest))
}

#[derive(Debug, Default)]
struct Layered {
    profile: Option<Profile>,
    trust_repo_config: Option<bool>,
    keys: KeysConfig,
    quirks: BTreeMap<String, bool>,
    diff_context: Option<u32>,
    diff_whitespace: Option<String>,
    sections_order: Option<Vec<String>>,
    sections_default_visibility: Option<StatusOpen>,
    status_key_hints: Option<bool>,
    ui_confirm_discard: Option<bool>,
    log_default_args: Option<Vec<String>>,
    log_margin: Option<u32>,
    actions_title_style: Option<TitleStyle>,
    plain_max_section_lines: Option<u32>,
    plain_keys_pair_timeout_ms: Option<u64>,
    plain_keys_default: Option<bool>,
    plain_keys_clients: BTreeMap<String, bool>,
    pick_max_items: Option<usize>,
    pick_clients: BTreeMap<String, usize>,
    presentation_files: Option<Vec<String>>,
    files: Vec<PathBuf>,
}

fn apply_layered(config: &mut Config, layered: Layered) {
    if let Some(profile) = layered.profile {
        config.profile = profile;
    }
    if let Some(trust) = layered.trust_repo_config {
        config.trust_repo_config = trust;
    }
    config.keys.merge(layered.keys);
    config.quirks.extend(layered.quirks);
    if let Some(context) = layered.diff_context {
        config.diff.context = context;
    }
    if let Some(whitespace) = layered.diff_whitespace {
        config.diff.whitespace = Some(whitespace);
    }
    if let Some(order) = layered.sections_order {
        config.sections.order = Some(order);
    }
    if let Some(visibility) = layered.sections_default_visibility {
        config.sections.default_visibility = Some(visibility);
    }
    if let Some(key_hints) = layered.status_key_hints {
        config.status.key_hints = key_hints;
    }
    if let Some(confirm) = layered.ui_confirm_discard {
        config.ui.confirm_discard = confirm;
    }
    if let Some(args) = layered.log_default_args {
        config.log.default_args = args;
    }
    if let Some(margin) = layered.log_margin {
        config.log.margin = Some(margin);
    }
    if let Some(style) = layered.actions_title_style {
        config.actions.title_style = style;
    }
    if let Some(max) = layered.plain_max_section_lines {
        config.plain.max_section_lines = max;
    }
    if let Some(timeout) = layered.plain_keys_pair_timeout_ms {
        config.plain.keys_pair_timeout_ms = timeout;
    }
    if let Some(enabled) = layered.plain_keys_default {
        config.plain.keys_default = enabled;
    }
    config.plain.keys_clients.extend(layered.plain_keys_clients);
    if let Some(max_items) = layered.pick_max_items {
        config.pick.max_items = Some(max_items);
    }
    config.pick.clients.extend(layered.pick_clients);
    if let Some(names) = layered.presentation_files {
        config.presentation_files = names;
    }
    for file in layered.files {
        if !config.files.contains(&file) {
            config.files.push(file);
        }
    }
}

fn load_file(
    path: &Path,
    layered: &mut Layered,
    visiting: &mut Vec<PathBuf>,
) -> Result<(), ConfigError> {
    let canonical = crate::path::canonical_or_raw(path);
    if let Some(start) = visiting.iter().position(|seen| seen == &canonical) {
        let mut chain: Vec<String> = visiting[start..]
            .iter()
            .map(|p| p.display().to_string())
            .collect();
        chain.push(canonical.display().to_string());
        return Err(ConfigError::new(format!(
            "include cycle: {}",
            chain.join(" -> ")
        )));
    }

    let source = std::fs::read_to_string(path)
        .map_err(|error| ConfigError::new(error.to_string()).at_file(path))?;
    let doc = Document::<String>::parse(source.to_string())
        .map_err(|error| toml_error(path, &source, &error))?;

    visiting.push(canonical);
    let result = load_document(&doc, path, &source, layered, visiting);
    visiting.pop();
    result?;

    if !layered.files.contains(&path.to_path_buf()) {
        layered.files.push(path.to_path_buf());
    }
    Ok(())
}

fn load_document(
    doc: &Document<String>,
    file: &Path,
    source: &str,
    layered: &mut Layered,
    visiting: &mut Vec<PathBuf>,
) -> Result<(), ConfigError> {
    load_includes(doc, file, source, layered, visiting)?;
    apply_document(doc, file, source, layered)
}

fn load_includes(
    doc: &Document<String>,
    file: &Path,
    source: &str,
    layered: &mut Layered,
    visiting: &mut Vec<PathBuf>,
) -> Result<(), ConfigError> {
    for (key, required) in [("include", true), ("include_optional", false)] {
        let Some(item) = doc.get(key) else {
            continue;
        };
        let array = item.as_array().ok_or_else(|| {
            ConfigError::new(format!("`{key}` must be an array of paths"))
                .at_file_line(file, item_line(source, item))
        })?;
        for value in array.iter() {
            let Some(text) = value.as_str() else {
                return Err(ConfigError::new(format!("`{key}` entries must be strings"))
                    .at_file_line(file, span_line(source, value.span())));
            };
            let resolved = resolve_include(file, text);
            if resolved.is_file() {
                load_file(&resolved, layered, visiting)?;
            } else if required {
                return Err(ConfigError::new(format!(
                    "included file not found: {}",
                    resolved.display()
                ))
                .at_file_line(file, span_line(source, value.span())));
            }
        }
    }
    Ok(())
}

fn apply_document(
    doc: &Document<String>,
    file: &Path,
    source: &str,
    layered: &mut Layered,
) -> Result<(), ConfigError> {
    for (key, item) in doc.iter() {
        let line = item_line(source, item);
        match key {
            "include" | "include_optional" => {}
            "profile" => {
                let value = item.as_str().ok_or_else(|| {
                    ConfigError::new("`profile` must be a string").at_file_line(file, line)
                })?;
                layered.profile = Some(
                    Profile::parse(value)
                        .map_err(|message| ConfigError::new(message).at_file_line(file, line))?,
                );
            }
            "trust_repo_config" => {
                let value = item.as_bool().ok_or_else(|| {
                    ConfigError::new("`trust_repo_config` must be a boolean")
                        .at_file_line(file, line)
                })?;
                layered.trust_repo_config = Some(value);
            }
            "keys" => {
                let table = item.as_table().ok_or_else(|| {
                    ConfigError::new("`keys` must be a table").at_file_line(file, line)
                })?;
                apply_keys(table, file, source, &mut layered.keys)?;
            }
            "quirks" => {
                let table = settings_table(item, "quirks", file, line)?;
                for (id, value) in table.iter() {
                    let line = item_line(source, value);
                    if !quirks::REGISTRY.iter().any(|quirk| quirk.id == id) {
                        return Err(ConfigError::new(format!("unknown quirk id: {id}"))
                            .at_file_line(file, line));
                    }
                    let enabled = value.as_bool().ok_or_else(|| {
                        ConfigError::new(format!("quirk override {id} must be boolean"))
                            .at_file_line(file, line)
                    })?;
                    layered.quirks.insert(id.to_string(), enabled);
                }
            }
            "diff" => {
                let table = settings_table(item, "diff", file, line)?;
                for (name, value) in table.iter() {
                    let line = item_line(source, value);
                    match name {
                        "context" => {
                            layered.diff_context = Some(integer(value, "diff.context", file, line)?)
                        }
                        "whitespace" => {
                            layered.diff_whitespace =
                                Some(string(value, "diff.whitespace", file, line)?)
                        }
                        other => return Err(unknown_key(file, line, "diff", other)),
                    }
                }
            }
            "sections" => {
                let table = settings_table(item, "sections", file, line)?;
                for (name, value) in table.iter() {
                    let line = item_line(source, value);
                    match name {
                        "order" => {
                            layered.sections_order =
                                Some(string_array(value, "sections.order", file, source)?)
                        }
                        "default_visibility" => {
                            let value = string(value, "sections.default_visibility", file, line)?;
                            let parsed = StatusOpen::parse(&value).ok_or_else(|| {
                                ConfigError::new(
                                    "`sections.default_visibility` must be `auto`, `open` or `collapsed`",
                                )
                                .at_file_line(file, line)
                            })?;
                            layered.sections_default_visibility = Some(parsed);
                        }
                        other => return Err(unknown_key(file, line, "sections", other)),
                    }
                }
            }
            "status" => {
                let table = settings_table(item, "status", file, line)?;
                for (name, value) in table.iter() {
                    let line = item_line(source, value);
                    match name {
                        "key_hints" => {
                            let setting = value.as_bool().ok_or_else(|| {
                                ConfigError::new("`status.key_hints` must be a boolean")
                                    .at_file_line(file, line)
                            })?;
                            layered.status_key_hints = Some(setting);
                        }
                        other => return Err(unknown_key(file, line, "status", other)),
                    }
                }
            }
            "ui" => {
                let table = settings_table(item, "ui", file, line)?;
                for (name, value) in table.iter() {
                    let line = item_line(source, value);
                    match name {
                        "confirm_discard" => {
                            let setting = value.as_bool().ok_or_else(|| {
                                ConfigError::new("`ui.confirm_discard` must be a boolean")
                                    .at_file_line(file, line)
                            })?;
                            layered.ui_confirm_discard = Some(setting);
                        }
                        other => return Err(unknown_key(file, line, "ui", other)),
                    }
                }
            }
            "menus" => {
                // The saved-argument persistence scope is deferred (TASKS §0):
                // every `menus.*` setting is obsolete and rejected by its exact
                // name instead of being parsed and silently ignored.
                let table = settings_table(item, "menus", file, line)?;
                if let Some((name, value)) = table.iter().next() {
                    let line = item_line(source, value);
                    return Err(unknown_key(file, line, "menus", name));
                }
            }
            "log" => {
                let table = settings_table(item, "log", file, line)?;
                for (name, value) in table.iter() {
                    let line = item_line(source, value);
                    match name {
                        "default_args" => {
                            layered.log_default_args =
                                Some(string_array(value, "log.default_args", file, source)?)
                        }
                        "margin" => {
                            layered.log_margin = Some(integer(value, "log.margin", file, line)?)
                        }
                        other => return Err(unknown_key(file, line, "log", other)),
                    }
                }
            }
            "actions" => {
                let table = settings_table(item, "actions", file, line)?;
                for (name, value) in table.iter() {
                    let line = item_line(source, value);
                    match name {
                        "title_style" => {
                            let text = string(value, "actions.title_style", file, line)?;
                            layered.actions_title_style =
                                Some(TitleStyle::parse(&text).map_err(|message| {
                                    ConfigError::new(message).at_file_line(file, line)
                                })?);
                        }
                        other => return Err(unknown_key(file, line, "actions", other)),
                    }
                }
            }
            "presentation" => {
                let table = settings_table(item, "presentation", file, line)?;
                for (name, value) in table.iter() {
                    let line = item_line(source, value);
                    match name {
                        "files" => {
                            let names = string_array(value, "presentation.files", file, source)?;
                            if names.iter().any(|name| {
                                name.is_empty()
                                    || name.contains(['/', '\\', '\0'])
                                    || name == "."
                                    || name == ".."
                            }) {
                                return Err(ConfigError::new(
                                    "`presentation.files` entries must be non-empty file basenames",
                                )
                                .at_file_line(file, line));
                            }
                            layered.presentation_files = Some(names);
                        }
                        other => return Err(unknown_key(file, line, "presentation", other)),
                    }
                }
            }
            "plain" => {
                let table = settings_table(item, "plain", file, line)?;
                for (name, value) in table.iter() {
                    let line = item_line(source, value);
                    match name {
                        "max_section_lines" => {
                            let max = integer(value, "plain.max_section_lines", file, line)?;
                            if max == 0 {
                                return Err(ConfigError::new(
                                    "`plain.max_section_lines` must be a positive integer",
                                )
                                .at_file_line(file, line));
                            }
                            layered.plain_max_section_lines = Some(max);
                        }
                        "keys" => {
                            let keys = settings_table(value, "plain.keys", file, line)?;
                            for (key, value) in keys.iter() {
                                match key {
                                    "pair_timeout_ms" => {
                                        let timeout = integer(
                                            value,
                                            "plain.keys.pair_timeout_ms",
                                            file,
                                            item_line(source, value),
                                        )?;
                                        if timeout == 0 {
                                            return Err(ConfigError::new("`plain.keys.pair_timeout_ms` must be a positive integer").at_file_line(file, item_line(source, value)));
                                        }
                                        layered.plain_keys_pair_timeout_ms = Some(timeout as u64);
                                    }
                                    "default" => {
                                        layered.plain_keys_default =
                                            Some(value.as_bool().ok_or_else(|| {
                                                ConfigError::new(
                                                    "`plain.keys.default` must be a boolean",
                                                )
                                                .at_file_line(file, item_line(source, value))
                                            })?)
                                    }
                                    "clients" => {
                                        for (client, enabled) in settings_table(
                                            value,
                                            "plain.keys.clients",
                                            file,
                                            item_line(source, value),
                                        )?
                                        .iter()
                                        {
                                            let client_value = enabled.as_bool().ok_or_else(|| ConfigError::new(format!("`plain.keys.clients.{client}` must be a boolean")).at_file_line(file, item_line(source, enabled)))?;
                                            layered
                                                .plain_keys_clients
                                                .insert(client.to_string(), client_value);
                                        }
                                    }
                                    _ => {
                                        return Err(unknown_key(
                                            file,
                                            item_line(source, value),
                                            "plain.keys",
                                            key,
                                        ))
                                    }
                                }
                            }
                        }
                        other => return Err(unknown_key(file, line, "plain", other)),
                    }
                }
            }
            "pick" => {
                let table = settings_table(item, "pick", file, line)?;
                for (name, value) in table.iter() {
                    let line = item_line(source, value);
                    match name {
                        "max_items" => {
                            let max = integer(value, "pick.max_items", file, line)?;
                            layered.pick_max_items = Some(usize::try_from(max).map_err(|_| {
                                ConfigError::new("`pick.max_items` must be a non-negative integer")
                                    .at_file_line(file, line)
                            })?);
                        }
                        "clients" => {
                            let clients = settings_table(value, "pick.clients", file, line)?;
                            for (client, limit) in clients.iter() {
                                let line = item_line(source, limit);
                                let what = format!("pick.clients.{client}");
                                let limit = integer(limit, &what, file, line)?;
                                let limit = usize::try_from(limit).map_err(|_| {
                                    ConfigError::new(format!(
                                        "`{what}` must be a non-negative integer"
                                    ))
                                    .at_file_line(file, line)
                                })?;
                                layered.pick_clients.insert(client.to_string(), limit);
                            }
                        }
                        other => return Err(unknown_key(file, line, "pick", other)),
                    }
                }
            }
            other => {
                return Err(
                    ConfigError::new(format!("unknown setting `{other}`")).at_file_line(file, line)
                )
            }
        }
    }
    Ok(())
}

fn apply_keys(
    table: &Table,
    file: &Path,
    source: &str,
    keys: &mut KeysConfig,
) -> Result<(), ConfigError> {
    for (scope, item) in table.iter() {
        let scope_table = item.as_table().ok_or_else(|| {
            ConfigError::new(format!("`keys.{scope}` must be a table"))
                .at_file_line(file, item_line(source, item))
        })?;
        let entry = keys.scopes.entry(scope.to_string()).or_default();
        for (name, value) in scope_table.iter() {
            let line = scope_table
                .key(name)
                .and_then(|key| key.span())
                .map(|span| span_line(source, Some(span)))
                .unwrap_or_else(|| item_line(source, value));
            if name == "unbind" {
                let array = value.as_array().ok_or_else(|| {
                    ConfigError::new(format!("`keys.{scope}.unbind` must be an array"))
                        .at_file_line(file, line)
                })?;
                for element in array.iter() {
                    let text = element.as_str().ok_or_else(|| {
                        ConfigError::new("`unbind` entries must be strings")
                            .at_file_line(file, span_line(source, element.span()))
                    })?;
                    entry
                        .unbind
                        .push(parse_chord(text, file, span_line(source, element.span()))?);
                }
                continue;
            }
            let spec = parse_binding(value, file, source)?;
            entry.commands.insert(name.to_string(), spec);
            entry.origins.insert(
                name.to_string(),
                Origin {
                    file: file.to_path_buf(),
                    line,
                },
            );
        }
    }
    Ok(())
}

fn parse_binding(item: &Item, file: &Path, source: &str) -> Result<BindingSpec, ConfigError> {
    if let Some(array) = item.as_array() {
        return Ok(BindingSpec::new(parse_chord_array(array, file, source)?));
    }
    if let Some(inline) = item.as_value().and_then(TomlValue::as_inline_table) {
        return parse_binding_table(inline, file, source);
    }
    if let Some(table) = item.as_table() {
        return parse_binding_table_from_table(table, file, source);
    }
    Err(
        ConfigError::new("a binding must be an array of keys or a table with `keys`")
            .at_file_line(file, item_line(source, item)),
    )
}

fn parse_binding_table(
    inline: &InlineTable,
    file: &Path,
    source: &str,
) -> Result<BindingSpec, ConfigError> {
    let keys = inline.get("keys").ok_or_else(|| {
        ConfigError::new("binding table needs a `keys` array")
            .at_file_line(file, span_line(source, inline.span()))
    })?;
    let array = keys.as_array().ok_or_else(|| {
        ConfigError::new("binding `keys` must be an array")
            .at_file_line(file, span_line(source, keys.span()))
    })?;
    let mut spec = BindingSpec::new(parse_chord_array(array, file, source)?);
    if let Some(modes) = inline.get("modes") {
        spec.modes = parse_modes(modes, file, source)?;
    }
    Ok(spec)
}

fn parse_binding_table_from_table(
    table: &Table,
    file: &Path,
    source: &str,
) -> Result<BindingSpec, ConfigError> {
    let keys = table.get("keys").ok_or_else(|| {
        ConfigError::new("binding table needs a `keys` array")
            .at_file_line(file, span_line(source, table.span()))
    })?;
    let array = keys.as_array().ok_or_else(|| {
        ConfigError::new("binding `keys` must be an array")
            .at_file_line(file, item_line(source, keys))
    })?;
    let mut spec = BindingSpec::new(parse_chord_array(array, file, source)?);
    if let Some(modes) = table.get("modes").and_then(Item::as_value) {
        spec.modes = parse_modes(modes, file, source)?;
    }
    Ok(spec)
}

fn parse_modes(
    item: &TomlValue,
    file: &Path,
    source: &str,
) -> Result<Vec<EditorMode>, ConfigError> {
    let array = item.as_array().ok_or_else(|| {
        ConfigError::new("`modes` must be an array")
            .at_file_line(file, span_line(source, item.span()))
    })?;
    let mut modes = Vec::new();
    for element in array.iter() {
        let text = element.as_str().ok_or_else(|| {
            ConfigError::new("`modes` entries must be strings")
                .at_file_line(file, span_line(source, element.span()))
        })?;
        modes.push(EditorMode::parse(text).map_err(|message| {
            ConfigError::new(message).at_file_line(file, span_line(source, element.span()))
        })?);
    }
    Ok(modes)
}

fn parse_chord_array(
    array: &Array,
    file: &Path,
    source: &str,
) -> Result<Vec<KeyChord>, ConfigError> {
    let mut keys = Vec::new();
    for element in array.iter() {
        let text = element.as_str().ok_or_else(|| {
            ConfigError::new("key entries must be strings")
                .at_file_line(file, span_line(source, element.span()))
        })?;
        keys.push(parse_chord(text, file, span_line(source, element.span()))?);
    }
    Ok(keys)
}

fn parse_chord(text: &str, file: &Path, line: usize) -> Result<KeyChord, ConfigError> {
    KeyChord::parse(text).map_err(|error| {
        ConfigError::new(format!("invalid key `{text}`: {error}")).at_file_line(file, line)
    })
}

fn settings_table<'a>(
    item: &'a Item,
    name: &str,
    file: &Path,
    line: usize,
) -> Result<&'a Table, ConfigError> {
    item.as_table().ok_or_else(|| {
        ConfigError::new(format!("`{name}` must be a table")).at_file_line(file, line)
    })
}

fn string(item: &Item, what: &str, file: &Path, line: usize) -> Result<String, ConfigError> {
    item.as_str().map(str::to_string).ok_or_else(|| {
        ConfigError::new(format!("`{what}` must be a string")).at_file_line(file, line)
    })
}

fn integer(item: &Item, what: &str, file: &Path, line: usize) -> Result<u32, ConfigError> {
    let value = item.as_integer().ok_or_else(|| {
        ConfigError::new(format!("`{what}` must be an integer")).at_file_line(file, line)
    })?;
    u32::try_from(value).map_err(|_| {
        ConfigError::new(format!("`{what}` must be a non-negative integer"))
            .at_file_line(file, line)
    })
}

fn string_array(
    item: &Item,
    what: &str,
    file: &Path,
    source: &str,
) -> Result<Vec<String>, ConfigError> {
    let array = item.as_array().ok_or_else(|| {
        ConfigError::new(format!("`{what}` must be an array"))
            .at_file_line(file, item_line(source, item))
    })?;
    let mut out = Vec::new();
    for element in array.iter() {
        let text = element.as_str().ok_or_else(|| {
            ConfigError::new(format!("`{what}` entries must be strings"))
                .at_file_line(file, span_line(source, element.span()))
        })?;
        out.push(text.to_string());
    }
    Ok(out)
}

fn unknown_key(file: &Path, line: usize, table: &str, key: &str) -> ConfigError {
    ConfigError::new(format!("unknown setting `{table}.{key}`")).at_file_line(file, line)
}

fn apply_initialization(config: &mut Config, value: &serde_json::Value) -> Result<(), ConfigError> {
    let label = PathBuf::from("<initializationOptions>");
    if let Some(profile) = value.get("profile").and_then(serde_json::Value::as_str) {
        config.profile =
            Profile::parse(profile).map_err(|message| ConfigError::new(message).at_file(&label))?;
    }
    if let Some(trust) = value
        .get("trust_repo_config")
        .and_then(serde_json::Value::as_bool)
    {
        config.trust_repo_config = trust;
    }
    if let Some(keys) = value.get("keys") {
        config.keys.merge(keys_from_json(keys, &label)?);
    }
    if let Some(value) = value.get("quirks") {
        let overrides = quirks::parse_overrides(Some(value))
            .map_err(|message| ConfigError::new(message).at_file(&label))?;
        config.quirks.extend(
            overrides
                .into_iter()
                .map(|(id, enabled)| (id.to_owned(), enabled)),
        );
    }
    if let Some(plain) = value.get("plain") {
        let Some(plain) = plain.as_object() else {
            return Err(ConfigError::new("`plain` must be an object").at_file(&label));
        };
        for (name, value) in plain {
            if name == "keys" {
                let keys = value.as_object().ok_or_else(|| {
                    ConfigError::new("`plain.keys` must be an object").at_file(&label)
                })?;
                for (key, v) in keys {
                    match key.as_str() {
                        "pair_timeout_ms" => {
                            let timeout = v.as_u64().filter(|n| *n > 0).ok_or_else(|| {
                                ConfigError::new(
                                    "`plain.keys.pair_timeout_ms` must be a positive integer",
                                )
                                .at_file(&label)
                            })?;
                            config.plain.keys_pair_timeout_ms = timeout;
                        }
                        "default" => {
                            config.plain.keys_default = v.as_bool().ok_or_else(|| {
                                ConfigError::new("`plain.keys.default` must be a boolean")
                                    .at_file(&label)
                            })?
                        }
                        "clients" => {
                            let clients = v.as_object().ok_or_else(|| {
                                ConfigError::new("`plain.keys.clients` must be an object")
                                    .at_file(&label)
                            })?;
                            for (client, enabled) in clients {
                                config.plain.keys_clients.insert(
                                    client.clone(),
                                    enabled.as_bool().ok_or_else(|| {
                                        ConfigError::new(format!(
                                            "`plain.keys.clients.{client}` must be a boolean"
                                        ))
                                        .at_file(&label)
                                    })?,
                                );
                            }
                        }
                        _ => {
                            return Err(ConfigError::new(format!(
                                "unknown setting `plain.keys.{key}`"
                            ))
                            .at_file(&label))
                        }
                    }
                }
                continue;
            }
            if name != "max_section_lines" {
                return Err(
                    ConfigError::new(format!("unknown setting `plain.{name}`")).at_file(&label)
                );
            }
            let max = value
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| {
                    ConfigError::new(
                        "`plain.max_section_lines` must be a positive representable integer",
                    )
                    .at_file(&label)
                })?;
            if max == 0 {
                return Err(ConfigError::new(
                    "`plain.max_section_lines` must be a positive integer",
                )
                .at_file(&label));
            }
            config.plain.max_section_lines = max;
        }
    }
    Ok(())
}

fn keys_from_json(value: &serde_json::Value, file: &Path) -> Result<KeysConfig, ConfigError> {
    let mut keys = KeysConfig::default();
    let Some(scopes) = value.as_object() else {
        return Err(ConfigError::new("`keys` must be an object").at_file(file));
    };
    for (scope, entries) in scopes {
        let Some(entries) = entries.as_object() else {
            return Err(
                ConfigError::new(format!("`keys.{scope}` must be an object")).at_file(file),
            );
        };
        let entry = keys.scopes.entry(scope.clone()).or_default();
        for (name, spec) in entries {
            if name == "unbind" {
                let Some(array) = spec.as_array() else {
                    return Err(ConfigError::new(format!(
                        "`keys.{scope}.unbind` must be an array"
                    ))
                    .at_file(file));
                };
                for key in array {
                    let Some(text) = key.as_str() else {
                        return Err(
                            ConfigError::new("`unbind` entries must be strings").at_file(file)
                        );
                    };
                    entry.unbind.push(parse_chord(text, file, 0)?);
                }
                continue;
            }
            let parsed = match spec {
                serde_json::Value::Array(items) => {
                    let mut chords = Vec::new();
                    for key in items {
                        let Some(text) = key.as_str() else {
                            return Err(
                                ConfigError::new("key entries must be strings").at_file(file)
                            );
                        };
                        chords.push(parse_chord(text, file, 0)?);
                    }
                    BindingSpec::new(chords)
                }
                serde_json::Value::Object(table) => {
                    let Some(items) = table.get("keys").and_then(serde_json::Value::as_array)
                    else {
                        return Err(
                            ConfigError::new("binding object needs a `keys` array").at_file(file)
                        );
                    };
                    let mut chords = Vec::new();
                    for key in items {
                        let Some(text) = key.as_str() else {
                            return Err(
                                ConfigError::new("key entries must be strings").at_file(file)
                            );
                        };
                        chords.push(parse_chord(text, file, 0)?);
                    }
                    let mut spec = BindingSpec::new(chords);
                    if let Some(modes) = table.get("modes").and_then(serde_json::Value::as_array) {
                        spec.modes.clear();
                        for mode in modes {
                            let Some(text) = mode.as_str() else {
                                return Err(ConfigError::new("`modes` entries must be strings")
                                    .at_file(file));
                            };
                            spec.modes.push(
                                EditorMode::parse(text)
                                    .map_err(|message| ConfigError::new(message).at_file(file))?,
                            );
                        }
                    }
                    spec
                }
                _ => {
                    return Err(ConfigError::new(
                        "a binding must be an array of keys or an object with `keys`",
                    )
                    .at_file(file))
                }
            };
            entry.commands.insert(name.clone(), parsed);
            entry.origins.insert(
                name.clone(),
                Origin {
                    file: file.to_path_buf(),
                    line: 0,
                },
            );
        }
    }
    Ok(keys)
}

fn resolve_include(including: &Path, raw: &str) -> PathBuf {
    let expanded = expand_vars(raw);
    let path = if let Some(rest) = expanded.strip_prefix("~/") {
        match std::env::var_os("HOME") {
            Some(home) => PathBuf::from(home).join(rest),
            None => PathBuf::from(rest),
        }
    } else if expanded == "~" {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("~"))
    } else {
        PathBuf::from(expanded)
    };
    if path.is_absolute() {
        path
    } else {
        including
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(path)
    }
}

/// Expand `$VAR` and `${VAR}` in an include path.
fn expand_vars(input: &str) -> String {
    let mut out = String::new();
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '$' {
            out.push(c);
            continue;
        }
        let braced = chars.peek() == Some(&'{');
        if braced {
            chars.next();
        }
        let mut name = String::new();
        while let Some(&next) = chars.peek() {
            if next.is_ascii_alphanumeric() || next == '_' {
                name.push(next);
                chars.next();
            } else {
                break;
            }
        }
        if braced && chars.peek() == Some(&'}') {
            chars.next();
        }
        if name.is_empty() {
            out.push('$');
        } else {
            out.push_str(&std::env::var(&name).unwrap_or_default());
        }
    }
    out
}

fn toml_error(file: &Path, source: &str, error: &toml_edit::TomlError) -> ConfigError {
    let line = error
        .span()
        .map(|span| span_line(source, Some(span)))
        .unwrap_or(1);
    ConfigError::new(error.message().to_string()).at_file_line(file, line)
}

fn item_line(source: &str, item: &Item) -> usize {
    span_line(source, item.span())
}

fn span_line(source: &str, span: Option<std::ops::Range<usize>>) -> usize {
    let Some(span) = span else {
        return 1;
    };
    let end = span.start.min(source.len());
    source[..end].bytes().filter(|byte| *byte == b'\n').count() + 1
}

/// A loaded configuration plus its resolved keymaps, with hot reload.
pub struct ConfigService {
    inner: Mutex<ServiceState>,
    // When both are needed, lock repositories before inner, never the reverse.
    repositories: Mutex<BTreeMap<PathBuf, Arc<ConfigService>>>,
}

struct ServiceState {
    options: LoadOptions,
    config: Arc<Config>,
    keymaps: Arc<BTreeMap<String, Keymap>>,
    error: Option<ConfigError>,
    observed: u64,
}

/// What a reload attempt did.
#[derive(Debug, Clone, Default)]
pub struct ReloadOutcome {
    /// The watched files changed (even if the new config was invalid).
    pub changed: bool,
    /// Errors to show; the previous configuration is still active.
    pub errors: Vec<ConfigError>,
}

impl ConfigService {
    /// Load a configuration and resolve its keymaps.
    pub fn load(options: LoadOptions) -> Result<Self, ConfigError> {
        let config = load_config(&options)?;
        let keymaps = keymap::validate(&config)?;
        let observed = hash_files(&config.files);
        Ok(Self {
            repositories: Mutex::new(BTreeMap::new()),
            inner: Mutex::new(ServiceState {
                options,
                config: Arc::new(config),
                keymaps: Arc::new(keymaps),
                error: None,
                observed,
            }),
        })
    }

    /// A service holding the defaults, for when startup loading failed.
    pub fn with_defaults(options: LoadOptions, error: ConfigError) -> Self {
        let config = Config::default();
        let keymaps = keymap::validate(&config).unwrap_or_default();
        Self {
            repositories: Mutex::new(BTreeMap::new()),
            inner: Mutex::new(ServiceState {
                options,
                config: Arc::new(config),
                keymaps: Arc::new(keymaps),
                error: Some(error),
                observed: 0,
            }),
        }
    }

    /// Apply the client's `initializationOptions` and reload.
    pub fn set_initialization(&self, init: Option<serde_json::Value>) -> ReloadOutcome {
        {
            let repositories = self.repositories.lock().unwrap_or_else(|p| p.into_inner());
            let mut state = self.lock();
            state.options.initialization = init.clone();
            for service in repositories.values() {
                service.lock().options.initialization = init.clone();
            }
        }
        self.reload(true)
    }

    /// Return the cached configuration for an already resolved working-tree root.
    pub fn for_repository(&self, root: &Path) -> Arc<ConfigService> {
        let mut repositories = self.repositories.lock().unwrap_or_else(|p| p.into_inner());
        repositories
            .entry(root.to_path_buf())
            .or_insert_with(|| {
                let state = self.lock();
                let mut options = state.options.clone();
                options.repo_path = Some(root.to_path_buf());
                let service = Self::load(options.clone()).unwrap_or_else(|error| {
                    let mut config = (*state.config).clone();
                    config.files.push(root.join(".magit-lsp.toml"));
                    let observed = hash_files(&config.files);
                    Self {
                        repositories: Mutex::new(BTreeMap::new()),
                        inner: Mutex::new(ServiceState {
                            options,
                            config: Arc::new(config),
                            keymaps: state.keymaps.clone(),
                            error: Some(error),
                            observed,
                        }),
                    }
                });
                Arc::new(service)
            })
            .clone()
    }

    /// Reload if a watched file changed (or unconditionally when `force`).
    pub fn reload(&self, force: bool) -> ReloadOutcome {
        let mut outcome = self.reload_local(force);
        let force_repositories = force || outcome.changed;
        for service in self
            .repositories
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .values()
        {
            let repo = service.reload_local(force_repositories);
            outcome.changed |= repo.changed;
            outcome.errors.extend(repo.errors);
        }
        outcome
    }

    fn reload_local(&self, force: bool) -> ReloadOutcome {
        let mut state = self.lock();
        let options = state.options.clone();
        let observed = hash_files(&state.config.files);
        if !force && observed == state.observed {
            return ReloadOutcome::default();
        }
        match load_config(&options).and_then(|config| {
            let keymaps = keymap::validate(&config)?;
            Ok((config, keymaps))
        }) {
            Ok((config, keymaps)) => {
                state.observed = hash_files(&config.files);
                state.error = None;
                state.config = Arc::new(config);
                state.keymaps = Arc::new(keymaps);
                ReloadOutcome {
                    changed: true,
                    errors: Vec::new(),
                }
            }
            Err(error) => {
                // Keep the previous config so the user's bindings do not vanish.
                state.observed = observed;
                state.error = Some(error.clone());
                ReloadOutcome {
                    changed: true,
                    errors: vec![error],
                }
            }
        }
    }

    /// The current configuration.
    pub fn config(&self) -> Arc<Config> {
        self.lock().config.clone()
    }

    /// The resolved keymap for a scope.
    pub fn keymap(&self, scope: &str) -> Option<Keymap> {
        self.lock().keymaps.get(scope).cloned()
    }

    /// Every resolved keymap.
    pub fn keymaps(&self) -> Arc<BTreeMap<String, Keymap>> {
        self.lock().keymaps.clone()
    }

    /// The files the watcher should poll.
    pub fn files(&self) -> Vec<PathBuf> {
        self.lock().config.files.clone()
    }

    /// The config file path this service resolves: `--config`, then
    /// [`CONFIG_ENV`], then [`default_config_path`].
    pub fn resolved_config_path(&self) -> Option<PathBuf> {
        let explicit = self.lock().options.config_path.clone();
        resolve_config_path(explicit.as_deref())
    }

    /// The last reload error, if the current config is the previous good one.
    pub fn last_error(&self) -> Option<ConfigError> {
        self.lock().error.clone()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ServiceState> {
        self.inner
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn hash_files(files: &[PathBuf]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for file in files {
        file.hash(&mut hasher);
        match std::fs::read(file) {
            Ok(bytes) => {
                bytes.hash(&mut hasher);
            }
            Err(_) => 0u8.hash(&mut hasher),
        }
    }
    hasher.finish()
}

#[cfg(test)]
mod profile_cache_tests {
    use super::*;

    #[test]
    fn repeated_lookups_reuse_one_cached_parse() {
        // The first lookup parses the embedded TOML; unit tests share this
        // process cache, so a successful profile parses exactly once.
        let primed = profile_keys(Profile::Standard).expect("embedded profile parses");
        assert_eq!(
            profile_parse_count(Profile::Standard),
            1,
            "the first lookup parses the embedded profile once"
        );

        let mut mutated = profile_keys(Profile::Standard).expect("embedded profile parses");
        mutated.scopes.clear();

        assert_eq!(
            profile_parse_count(Profile::Standard),
            1,
            "later lookups reuse the cached parse instead of re-reading TOML"
        );
        assert_eq!(
            profile_keys(Profile::Standard).expect("embedded profile parses"),
            primed,
            "a caller mutating its own result cannot poison the cache"
        );
    }

    #[test]
    fn switching_profiles_caches_each_parse_separately() {
        let standard = profile_keys(Profile::Standard).expect("embedded profile parses");
        let vim = profile_keys(Profile::Vim).expect("embedded profile parses");
        assert_ne!(standard, vim, "profiles keep independent bindings");
        assert_eq!(profile_parse_count(Profile::Standard), 1);
        assert_eq!(profile_parse_count(Profile::Vim), 1);

        let _ = profile_keys(Profile::Vim).expect("embedded profile parses");
        assert_eq!(
            profile_parse_count(Profile::Vim),
            1,
            "repeated lookups for one profile do not reparse"
        );
    }
}
