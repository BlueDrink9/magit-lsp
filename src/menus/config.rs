//! The configuration menu (git config identity and repository defaults).

use super::*;
use crate::git::{ConfigScope, GitRepo};
use crate::menu::{Item, Menu};

/// Base labels of the settings rows, keyed by menu key. [`annotate`] rebuilds
/// each label from these so annotating twice never stacks.
fn base_label(key: &str) -> Option<&'static str> {
    match key {
        "n" => Some("Set user.name"),
        "e" => Some("Set user.email"),
        "r" => Some("Set pull.rebase"),
        "p" => Some("Set push.default"),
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
        if group.title != "Settings" {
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

/// The configuration menu with Git's configuration scopes and the settings
/// this view can write.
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
                "Settings",
                vec![
                    action("n", "config.set-user-name", "Set user.name", "-", ""),
                    action("e", "config.set-user-email", "Set user.email", "-", ""),
                    action("r", "config.set-pull-rebase", "Set pull.rebase", "-", ""),
                    action("p", "config.set-push-default", "Set push.default", "-", ""),
                ],
            ),
        ],
    }
}
