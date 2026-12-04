//! The configuration menu (git config identity and repository defaults).

use super::*;
use crate::config::Config;
use crate::git::{ConfigScope, GitRepo};
use crate::menu::{Item, Menu};

/// Base labels of the Git settings rows, keyed by menu key. [`annotate`]
/// rebuilds each label from these so annotating twice never stacks.
fn base_label(key: &str) -> Option<&'static str> {
    match key {
        "n" => Some("Set user.name"),
        "e" => Some("Set user.email"),
        "r" => Some("Set pull.rebase"),
        "p" => Some("Set push.default"),
        _ => None,
    }
}

/// Base labels of the Server rows, keyed by menu key.
fn server_base_label(key: &str) -> Option<&'static str> {
    match key {
        "P" => Some("Set profile"),
        "c" => Some("Set diff.context"),
        "v" => Some("Set sections.default_visibility"),
        "k" => Some("Set status.key_hints"),
        "m" => Some("Set plain.max_section_lines"),
        "t" => Some("Set actions.title_style"),
        "i" => Some("Set pick.max_items"),
        _ => None,
    }
}

/// Show one current value, `unset` when absent, or `unreadable` when Git
/// failed to answer (a read failure is never rendered as `unset`).
fn show(explicit: Result<Option<String>, crate::Error>) -> String {
    match explicit {
        Ok(Some(value)) if !value.is_empty() => value,
        Ok(_) => "unset".to_string(),
        Err(_) => "unreadable".to_string(),
    }
}

/// Render the settings rows with the repository-local explicit values. Only
/// what `git config --local` stores is shown, so a global or system value is
/// never presented as this repository's setting.
pub fn annotate(menu: &mut Menu, repo: &GitRepo) {
    for group in &mut menu.groups {
        if group.title != "Git settings" {
            continue;
        }
        for item in &mut group.items {
            let Item::Action { key, label, .. } = item else {
                continue;
            };
            let Some(base) = base_label(key) else {
                continue;
            };
            let value = match key.as_str() {
                "n" | "e" => {
                    let name = if key == "n" {
                        "user.name"
                    } else {
                        "user.email"
                    };
                    show(
                        repo.config_get_scoped(&ConfigScope::Local, name)
                            .map(|value| value.map(|value| value.trim().to_owned())),
                    )
                }
                "r" => show(
                    repo.config_get_scoped(&ConfigScope::Local, "pull.rebase")
                        .and_then(|value| match value {
                            Some(value) => crate::git::RebaseValue::parse(&value)
                                .map(|value| value.to_string())
                                .map(Some)
                                .ok_or_else(|| {
                                    crate::Error::new(format!("Invalid pull.rebase value: {value}"))
                                }),
                            None => Ok(None),
                        }),
                ),
                "p" => show(
                    repo.config_get_scoped(&ConfigScope::Local, "push.default")
                        .and_then(|value| match value {
                            Some(value) => crate::git::PushDefault::parse(&value)
                                .map(|value| format!("{value:?}").to_ascii_lowercase())
                                .map(Some),
                            None => Ok(None),
                        }),
                ),
                _ => continue,
            };
            *label = format!("{base} ({value})");
        }
    }
}

/// Render the Server rows with the effective value from the resolved
/// configuration. This is the value the running server applies, including the
/// user file, initialization options and a trusted repository file.
///
/// When `rich` is set, the rows a rich client's editor owns (`P` profile and
/// `k` status.key_hints) are marked [`MenuStatus::Disabled`]: the effective
/// value still shows, but writing them is refused.
pub fn annotate_server(menu: &mut Menu, config: &Config, rich: bool) {
    for group in &mut menu.groups {
        if group.title != "Server" {
            continue;
        }
        for item in &mut group.items {
            let Item::Action {
                key, label, status, ..
            } = item
            else {
                continue;
            };
            let Some(base) = server_base_label(key) else {
                continue;
            };
            let setting = match key.as_str() {
                "P" => "profile",
                "c" => "diff.context",
                "v" => "sections.default_visibility",
                "k" => "status.key_hints",
                "m" => "plain.max_section_lines",
                "t" => "actions.title_style",
                "i" => "pick.max_items",
                _ => continue,
            };
            let Some(value) = crate::config::server_effective_value(config, setting) else {
                continue;
            };
            *label = format!("{base} ({value})");
            if rich && matches!(key.as_str(), "P" | "k") {
                *status = crate::menu::MenuStatus::Disabled;
            }
        }
    }
}

/// The configuration menu with Git's configuration scopes, the Git settings
/// this view can write, and the server settings it persists to the user config.
pub fn definition() -> MenuDef {
    MenuDef {
        id: "config",
        title: "Config",
        base_command: "git config",
        groups: vec![
            group(
                "Arguments",
                vec![
                    switch("-l", "--local", "Repository-local configuration (default)"),
                    switch("-g", "--global", "User-global configuration"),
                    switch("-f", "--file", "Configuration from the given file"),
                    option("=f", "--file", "Configuration file path", Reader::Path),
                ],
            ),
            group(
                "Git settings",
                vec![
                    action("n", "config.set-user-name", "Set user.name", "-", ""),
                    action("e", "config.set-user-email", "Set user.email", "-", ""),
                    action("r", "config.set-pull-rebase", "Set pull.rebase", "-", ""),
                    action("p", "config.set-push-default", "Set push.default", "-", ""),
                ],
            ),
            group(
                "Server",
                vec![
                    action("P", "config.set-server-profile", "Set profile", "-", ""),
                    action(
                        "c",
                        "config.set-server-diff-context",
                        "Set diff.context",
                        "-",
                        "",
                    ),
                    action(
                        "v",
                        "config.set-server-section-visibility",
                        "Set sections.default_visibility",
                        "-",
                        "",
                    ),
                    action(
                        "k",
                        "config.set-server-key-hints",
                        "Set status.key_hints",
                        "-",
                        "",
                    ),
                    action(
                        "m",
                        "config.set-server-plain-max-lines",
                        "Set plain.max_section_lines",
                        "-",
                        "",
                    ),
                    action(
                        "t",
                        "config.set-server-title-style",
                        "Set actions.title_style",
                        "-",
                        "",
                    ),
                    action(
                        "i",
                        "config.set-server-pick-max-items",
                        "Set pick.max_items",
                        "-",
                        "",
                    ),
                ],
            ),
        ],
    }
}
