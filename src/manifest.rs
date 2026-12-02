//! Static keymap manifest: every profile × scope × binding, plus emitters.
//!
//! The manifest is the offline view of the server's key space (§3.9). It is
//! used by `magit-lsp keymap`, by CI snapshots, and by static clients such as
//! VSCode that cannot receive `view/keymap` at runtime.

use crate::commands;
use crate::config::{self, Config, ConfigError, Profile};
use crate::keymap::{command_for_key, Binding, EditorMode, Keymap};
use crate::keys::KeyChord;
use serde::Serialize;
use std::collections::BTreeSet;
use std::io::Write;

/// A manifest output format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Json,
    Vscode,
    Neovim,
    Markdown,
}

impl Format {
    /// Parse a `--format` value.
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "json" => Ok(Format::Json),
            "vscode" => Ok(Format::Vscode),
            "neovim" => Ok(Format::Neovim),
            "markdown" => Ok(Format::Markdown),
            other => Err(format!(
                "unknown format `{other}`; expected json, vscode, neovim or markdown"
            )),
        }
    }

    /// The name used on the command line.
    pub fn as_str(self) -> &'static str {
        match self {
            Format::Json => "json",
            Format::Vscode => "vscode",
            Format::Neovim => "neovim",
            Format::Markdown => "markdown",
        }
    }
}

/// The bindings of one scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeManifest {
    pub scope: String,
    pub bindings: Vec<Binding>,
}

/// One profile's scopes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileManifest {
    pub profile: String,
    pub scopes: Vec<ScopeManifest>,
}

/// The full static manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Manifest {
    pub profiles: Vec<ProfileManifest>,
}

/// Build the manifest for `profiles`, overlaying `config` on each profile.
pub fn build(profiles: &[Profile], config: &Config) -> Result<Manifest, ConfigError> {
    let mut out = Vec::new();
    for profile in profiles {
        let mut merged = config.clone();
        merged.profile = *profile;
        let mut scopes = Vec::new();
        for scope in config::VIEW_SCOPES {
            let keymap = Keymap::resolve(scope, *profile, &merged)?;
            let bindings = keymap.bindings().to_vec();
            scopes.push(ScopeManifest {
                scope: scope.to_string(),
                bindings,
            });
        }
        out.push(ProfileManifest {
            profile: profile.as_str().to_string(),
            scopes,
        });
    }
    Ok(Manifest { profiles: out })
}

/// Validate the merged keymap and profile coverage for each profile.
pub fn check(profiles: &[Profile], config: &Config) -> Result<(), ConfigError> {
    for profile in profiles {
        check_coverage(*profile)?;
        let mut merged = config.clone();
        merged.profile = *profile;
        crate::keymap::validate(&merged)?;
    }
    Ok(())
}

/// Check that a shipped profile binds or explicitly unbinds every command (R5).
fn check_coverage(profile: Profile) -> Result<(), ConfigError> {
    let keys = config::profile_keys(profile)?;
    check_coverage_keys(profile, &keys)
}

fn check_coverage_keys(profile: Profile, keys: &config::KeysConfig) -> Result<(), ConfigError> {
    let mut declared = BTreeSet::new();
    for (scope, scope_keys) in &keys.scopes {
        for name in scope_keys.commands.keys() {
            let id = command_for_key(scope, name).ok_or_else(|| {
                ConfigError::new(format!("unknown command `{name}` in scope `{scope}`"))
                    .at_file(profile.file_label())
            })?;
            declared.insert(id);
        }
    }
    for command in commands::registry().iter() {
        if command.doc.trim().is_empty() {
            return Err(
                ConfigError::new(format!("command `{}` has no doc", command.id))
                    .at_file(profile.file_label()),
            );
        }
        if !command.requires_profile_binding() {
            continue;
        }
        if !declared.contains(command.id) {
            return Err(ConfigError::new(format!(
                "{} profile does not bind or explicitly unbind `{}`",
                profile.as_str(),
                command.id
            ))
            .at_file(profile.file_label()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod coverage_tests {
    use super::*;

    #[test]
    fn todo_user_commands_require_profile_bindings() {
        let commands = [
            "rebase.todo-submit",
            "rebase.todo-pick",
            "rebase.todo-reword",
            "rebase.todo-edit",
            "rebase.todo-squash",
            "rebase.todo-fixup",
            "rebase.todo-drop",
            "rebase.todo-up",
            "rebase.todo-down",
        ];
        for command in commands {
            let mut keys = config::profile_keys(Profile::Standard).unwrap();
            keys.scopes
                .get_mut("rebase-todo")
                .unwrap()
                .commands
                .remove(command);
            let error = check_coverage_keys(Profile::Standard, &keys).unwrap_err();
            assert!(error.to_string().contains(command), "{command}: {error}");
        }
    }

    #[test]
    fn todo_argument_commands_remain_unbound() {
        let keys = config::profile_keys(Profile::Standard).unwrap();
        let todo = &keys.scopes["rebase-todo"].commands;
        assert!(!todo.contains_key("rebase.todo-set-action"));
        assert!(!todo.contains_key("rebase.todo-move-before"));
        check_coverage_keys(Profile::Standard, &keys).unwrap();
    }
}

/// A VSCode `contributes.keybindings` entry plus the data the deny-list needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VscodeEntry {
    pub profile: String,
    pub scope: String,
    pub key: String,
    /// The canonical server command passed to `magit.invoke` as `args.command`.
    pub binding: String,
    /// The canonical step or chord passed as `args.key`.
    pub when: String,
}

/// The generated VSCode keybindings: compacted shared bindings, then the
/// per-scope remainder in manifest order.
///
/// A binding every concrete scope carries with the same command, keys and
/// modes is emitted once, first, as a `common` entry whose `when` clause omits
/// the scope term, and the per-scope loops skip it. Its effective condition is
/// the union of the per-scope terms it replaces, so the compaction changes no
/// behaviour. Every other entry keeps its exact scope term. Text mode keeps
/// exactly the toggle bound, so the toggle is emitted once without a mode term
/// instead of the two per-scope entries it used to need.
pub fn vscode_entries(manifest: &Manifest) -> Vec<VscodeEntry> {
    let mut entries = Vec::new();
    for profile in &manifest.profiles {
        let shared = shared_bindings(&profile.scopes);
        for binding in &shared {
            // The only key active in both modes is the text-mode toggle.
            let both_modes = binding.command == "common.toggle-text-mode";
            for key in &binding.keys {
                let chord = KeyChord::parse(key).expect("manifest keys are canonical");
                let vscode_key = chord.to_vscode();
                if !emit_cancel_escape(None, binding, &vscode_key) {
                    continue;
                }
                let tab_context = vscode_key == "tab" || vscode_key == "shift+tab";
                entries.push(VscodeEntry {
                    profile: profile.profile.clone(),
                    scope: "common".to_string(),
                    key: vscode_key,
                    binding: binding.command.clone(),
                    when: when_clause(None, both_modes, tab_context),
                });
            }
        }
        for scope in &profile.scopes {
            for binding in &scope.bindings {
                if shared
                    .iter()
                    .any(|candidate| same_binding(candidate, binding))
                {
                    continue;
                }
                for key in &binding.keys {
                    let chord = KeyChord::parse(key).expect("manifest keys are canonical");
                    let vscode_key = chord.to_vscode();
                    if !emit_cancel_escape(Some(&scope.scope), binding, &vscode_key) {
                        continue;
                    }
                    let tab_context = vscode_key == "tab" || vscode_key == "shift+tab";
                    entries.push(VscodeEntry {
                        profile: profile.profile.clone(),
                        scope: scope.scope.clone(),
                        key: vscode_key,
                        binding: binding.command.clone(),
                        when: when_clause(Some(&scope.scope), false, tab_context),
                    });
                }
            }
        }
    }
    entries
}

/// Scopes where `cancel` pops something, so `escape` stays bound there.
///
/// Every other view leaves `escape` unbound so Vim mode and other VSCode
/// extensions receive it; `common.cancel` still fires from `ctrl+c`.
const CANCEL_ESCAPE_SCOPES: &[&str] = &["menu", "select", "log.select", "rebase-todo"];

/// Whether the `escape` chord of `common.cancel` should be emitted for `scope`.
///
/// `scope` is `None` for a compacted shared entry, which covers every concrete
/// scope at once, so `escape` is never emitted there.
fn emit_cancel_escape(scope: Option<&str>, binding: &Binding, vscode_key: &str) -> bool {
    if binding.command != "common.cancel" || vscode_key != "escape" {
        return true;
    }
    scope.is_some_and(|scope| CANCEL_ESCAPE_SCOPES.contains(&scope))
}

/// Whether two bindings agree on the fields the VSCode emission cares about.
fn same_binding(left: &Binding, right: &Binding) -> bool {
    left.command == right.command && left.keys == right.keys && left.modes == right.modes
}

/// Bindings every concrete scope binds identically.
///
/// The synthetic `common` scope is the base of the view scopes and no view
/// reports it, so it takes no part in the comparison.
fn shared_bindings(scopes: &[ScopeManifest]) -> Vec<&Binding> {
    let mut concrete = scopes.iter().filter(|scope| scope.scope != "common");
    let Some(first) = concrete.next() else {
        return Vec::new();
    };
    let rest: Vec<&ScopeManifest> = concrete.collect();
    first
        .bindings
        .iter()
        .filter(|binding| {
            rest.iter().all(|scope| {
                scope
                    .bindings
                    .iter()
                    .any(|candidate| same_binding(candidate, binding))
            })
        })
        .collect()
}

/// The `when` clause of one entry.
///
/// `scope` is `None` for a shared entry, whose clause must then hold in every
/// magit view; `both_modes` drops the text-mode term for the toggle;
/// `tab_context` adds the `editorTabMovesFocus` guard native Tab bindings carry,
/// so a fold entry never claims Tab while VS Code reserves it for focus
/// traversal.
fn when_clause(scope: Option<&str>, both_modes: bool, tab_context: bool) -> String {
    let mut when = String::from(
        "magit.active && editorTextFocus && !quickInputVisible && !suggestWidgetVisible && !findWidgetVisible && !renameInputVisible",
    );
    if tab_context {
        when.push_str(" && !editorTabMovesFocus");
    }
    if let Some(scope) = scope {
        when.push_str(&format!(" && magit.scope == '{scope}'"));
    }
    if !both_modes {
        when.push_str(" && !magit.textMode");
    }
    when
}

/// One Neovim `lhs` binding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeovimEntry {
    pub profile: String,
    pub lhs: String,
    pub command: String,
    pub modes: Vec<EditorMode>,
    pub scope: String,
}

/// The generated Neovim bindings, in manifest order.
pub fn neovim_entries(manifest: &Manifest) -> Vec<NeovimEntry> {
    let mut entries = Vec::new();
    for profile in &manifest.profiles {
        for scope in &profile.scopes {
            for binding in &scope.bindings {
                for key in &binding.keys {
                    let chord = KeyChord::parse(key).expect("manifest keys are canonical");
                    entries.push(NeovimEntry {
                        profile: profile.profile.clone(),
                        lhs: chord.to_neovim(),
                        command: binding.command.clone(),
                        modes: binding.modes.clone(),
                        scope: scope.scope.clone(),
                    });
                }
            }
        }
    }
    entries
}

/// VSCode workbench shortcuts the generated keybindings must not shadow.
pub const WORKBENCH_DENY_LIST: &[&str] = &[
    "ctrl+p",
    "ctrl+shift+p",
    "ctrl+w",
    "ctrl+tab",
    "ctrl+n",
    "ctrl+t",
    "f1",
    "alt+tab",
    "ctrl+shift+n",
    "ctrl+shift+w",
    "ctrl+q",
    "ctrl+s",
    "ctrl+r",
    "ctrl+z",
    "ctrl+c",
    "ctrl+v",
    "ctrl+x",
];

/// A deliberate override of a denied workbench shortcut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllowEntry {
    pub key: &'static str,
    /// `None` allows the key in every scope; `Some(scope)` only in that scope.
    pub scope: Option<&'static str>,
    pub reason: &'static str,
}

/// Denied keys we bind on purpose, with the reason.
pub const WORKBENCH_ALLOW: &[AllowEntry] = &[
    AllowEntry {
        key: "ctrl+t",
        scope: None,
        reason: "common.toggle-text-mode is the only key that leaves text mode",
    },
    AllowEntry {
        key: "ctrl+c",
        scope: None,
        reason: "common.cancel passes through to copy when there is nothing to cancel",
    },
    AllowEntry {
        key: "ctrl+s",
        scope: Some("menu"),
        reason: "menu.save-args is restricted to menu views",
    },
    AllowEntry {
        key: "ctrl+r",
        scope: Some("menu"),
        reason: "menu.reset-args is restricted to menu views",
    },
    AllowEntry {
        key: "ctrl+s",
        scope: Some("rebase-todo"),
        reason: "rebase.todo-submit is restricted to rebase todo views",
    },
];

/// A denied key that has no allow entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeniedEntry {
    pub profile: String,
    pub scope: String,
    pub key: String,
    pub command: String,
}

/// Every generated VSCode key that shadows a workbench shortcut without an
/// explicit, matching allow entry.
pub fn denied_entries(manifest: &Manifest) -> Vec<DeniedEntry> {
    let mut denied = Vec::new();
    for entry in vscode_entries(manifest) {
        if !WORKBENCH_DENY_LIST.contains(&entry.key.as_str()) {
            continue;
        }
        let allowed = WORKBENCH_ALLOW.iter().any(|allow| {
            allow.key == entry.key
                && allow
                    .scope
                    .is_none_or(|scope| scope == entry.scope.as_str())
        });
        if !allowed {
            denied.push(DeniedEntry {
                profile: entry.profile,
                scope: entry.scope,
                key: entry.key,
                command: entry.binding,
            });
        }
    }
    denied
}

/// The JSON manifest, pretty-printed with a trailing newline.
pub fn json(manifest: &Manifest) -> String {
    let mut text = serde_json::to_string_pretty(manifest).expect("manifest serialises");
    text.push('\n');
    text
}

/// The VSCode `contributes.keybindings` array.
pub fn vscode(manifest: &Manifest) -> String {
    #[derive(Serialize)]
    struct Args {
        command: String,
    }

    #[derive(Serialize)]
    struct Entry {
        key: String,
        command: &'static str,
        args: Args,
        when: String,
    }

    let entries: Vec<Entry> = vscode_entries(manifest)
        .into_iter()
        .map(|entry| Entry {
            key: entry.key,
            command: "magit.invoke",
            args: Args {
                command: entry.binding,
            },
            when: entry.when,
        })
        .collect();
    let mut text = serde_json::to_string_pretty(&entries).expect("keybindings serialise");
    text.push('\n');
    text
}

/// The Neovim binding list.
pub fn neovim(manifest: &Manifest) -> String {
    #[derive(Serialize)]
    struct Entry {
        lhs: String,
        command: String,
        modes: Vec<EditorMode>,
        scope: String,
    }

    let entries: Vec<Entry> = neovim_entries(manifest)
        .into_iter()
        .map(|entry| Entry {
            lhs: entry.lhs,
            command: entry.command,
            modes: entry.modes,
            scope: entry.scope,
        })
        .collect();
    let mut text = serde_json::to_string_pretty(&entries).expect("bindings serialise");
    text.push('\n');
    text
}

/// Human-readable tables per profile and scope.
pub fn markdown(manifest: &Manifest) -> String {
    let mut out = String::new();
    for profile in &manifest.profiles {
        out.push_str(&format!("# magit-lsp keymap: {}\n\n", profile.profile));
        for scope in &profile.scopes {
            out.push_str(&format!("## {}\n\n", scope.scope));
            out.push_str("| Command | Keys | Status | Description |\n");
            out.push_str("| --- | --- | --- | --- |\n");
            for binding in &scope.bindings {
                let keys = if binding.keys.is_empty() {
                    "(unbound)".to_string()
                } else {
                    binding
                        .keys
                        .iter()
                        .map(|key| format!("`{key}`"))
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                let doc = binding.label.replace('|', "\\|");
                out.push_str(&format!(
                    "| `{}` | {} | {} | {} |\n",
                    binding.command, keys, binding.status, doc
                ));
            }
            out.push('\n');
        }
    }
    out
}

/// Render `format` for `profiles` to `out`.
pub fn render(
    format: Format,
    profiles: &[Profile],
    config: &Config,
    out: &mut impl Write,
) -> crate::Result<()> {
    let manifest = build(profiles, config).map_err(|error| crate::Error::new(error.to_string()))?;
    let text = match format {
        Format::Json => json(&manifest),
        Format::Vscode => vscode(&manifest),
        Format::Neovim => neovim(&manifest),
        Format::Markdown => markdown(&manifest),
    };
    out.write_all(text.as_bytes())?;
    Ok(())
}
