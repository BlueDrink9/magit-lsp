//! The branch menu (Magit `magit-branch`).

use super::*;
use crate::git::GitRepo;
use crate::menu::{Item, Menu};
/// Base labels of the per-setting Configuration rows, keyed by menu key.
/// [`annotate`] rebuilds each label from these so annotating twice never stacks.
fn base_label(key: &str) -> Option<&'static str> {
    match key {
        "d" => Some("Set the branch description"),
        "u" => Some("Set the upstream"),
        "R" => Some("Set the rebase policy"),
        "p" => Some("Set the push remote"),
        _ => None,
    }
}

/// Show one current value, `unset` when absent, or `unreadable` when Git
/// failed to answer (a read failure is never rendered as `unset`).
fn show(explicit: Result<Option<String>, crate::Error>) -> String {
    match explicit {
        Ok(Some(value)) => value,
        Ok(None) => "unset".to_string(),
        Err(_) => "unreadable".to_string(),
    }
}

/// Every rebase choice shown inline in the row; `inherit` is the unset
/// step (the branch then follows `pull.rebase`). The renderer marks the
/// current choice with a highlighted span and mutes the rest, so the
/// selection never lives in the text itself.
fn rebase_choices() -> String {
    ["true", "false", "merges", "interactive", "inherit"].join("|")
}

/// Render the rebase row: the explicit `--local` value (or `unset`) plus
/// every choice inline with the current one marked. An unset branch
/// inherits `pull.rebase`, named distinctly from explicit values; an
/// invalid stored value renders `unreadable`, never `unset`.
fn rebase_row(base: &str, repo: &GitRepo, branch: &str) -> String {
    match repo.branch_rebase_value(branch) {
        Ok(Some(value)) => {
            format!("{base} ({branch}: {value}) [{}]", rebase_choices())
        }
        Ok(None) => {
            let inherited = match repo.pull_rebase_value() {
                Ok(Some(value)) => value.to_string(),
                Ok(None) => "unset".to_string(),
                Err(_) => "unreadable".to_string(),
            };
            format!(
                "{base} ({branch}: unset) inherits pull.rebase={inherited} [{}]",
                rebase_choices()
            )
        }
        Err(_) => format!("{base} ({branch}: unreadable) [{}]", rebase_choices()),
    }
}

/// Render the Configuration rows with the current branch's values.
///
/// Each row shows its explicit `--local` value (or `unset`) for the current
/// local branch, so the menu itself previews configuration instead of only
/// the follow-up picker labels doing so. Display follows the recorded
/// precedence rules: the rebase row shows only the explicit
/// `branch.<name>.rebase` (inheritance from `pull.rebase` is not merged in)
/// alongside every choice with the current one marked, and names the
/// inherited `pull.rebase` distinctly when unset; the push-remote row shows only the explicit
/// `branch.<name>.pushRemote` (the `remote.pushDefault` /
/// `branch.<name>.remote` fallback is not merged in). With no current local
/// branch (detached HEAD or unborn branch) the rows name no branch and carry
/// readable guidance; the underlying commands then ask for a branch name
/// explicitly and write nothing on their own.
pub fn annotate(menu: &mut Menu, repo: &GitRepo) {
    let current = repo
        .current_branch()
        .filter(|branch| repo.is_local_branch(branch));
    for group in &mut menu.groups {
        if group.title != "Configuration" {
            continue;
        }
        for item in &mut group.items {
            let Item::Action { key, label, .. } = item else {
                continue;
            };
            let Some(base) = base_label(key) else {
                continue;
            };
            let Some(branch) = current.as_deref() else {
                *label = format!("{base} (no local branch)");
                continue;
            };
            if key == "R" {
                *label = rebase_row(base, repo, branch);
                continue;
            }
            let value = match key.as_str() {
                "d" => show(repo.branch_description(branch)),
                "u" => show(repo.branch_upstream(branch)),
                "p" => show(repo.branch_push_remote(branch)),
                _ => continue,
            };
            let value = if key == "d" && value.len() > 32 {
                format!("{}…", value.chars().take(31).collect::<String>())
            } else {
                value
            };
            *label = format!("{base} ({branch}: {value})");
        }
    }
}

/// The branch transient with Magit's complete action and argument list.
pub fn definition() -> MenuDef {
    MenuDef {
        id: "branch",
        title: "Branch",
        base_command: "git branch",
        groups: vec![
            group(
                "Arguments",
                vec![
                    switch(
                        "-m",
                        "--merge",
                        "Automatically merge conflicting local modifications",
                    ),
                    switch(
                        "-r",
                        "--recurse-submodules",
                        "Recurse submodules when checking out an existing branch",
                    ),
                ],
            ),
            group(
                "Configuration",
                vec![
                    action(
                        "d",
                        "branch.configure-description",
                        "Set the branch description",
                        "magit-branch.<branch>.description",
                        "",
                    ),
                    action(
                        "u",
                        "branch.configure-upstream",
                        "Set the upstream",
                        "-",
                        "",
                    ),
                    action(
                        "R",
                        "branch.configure-rebase",
                        "Set the rebase policy",
                        "-",
                        "",
                    ),
                    action(
                        "p",
                        "branch.configure-pushremote",
                        "Set the push remote",
                        "-",
                        "",
                    ),
                    action(
                        "B",
                        "branch.update-default",
                        "Update default branch",
                        "magit-update-default-branch",
                        "R-6.1",
                    ),
                ],
            ),
            group(
                "Checkout",
                vec![
                    action(
                        "b",
                        "branch.checkout",
                        "branch/revision",
                        "magit-checkout",
                        "",
                    ),
                    action(
                        "l",
                        "branch.checkout-local",
                        "local branch",
                        "magit-branch-checkout",
                        "",
                    ),
                    action(
                        "o",
                        "branch.orphan",
                        "new orphan",
                        "magit-branch-orphan",
                        "R-6.1",
                    ),
                    action(
                        "r",
                        "branch.checkout-remote",
                        "remote ref",
                        "magit-checkout-remote-ref",
                        "",
                    ),
                ],
            ),
            group(
                "Checkout new",
                vec![
                    action(
                        "c",
                        "branch.create-and-checkout",
                        "checkout new branch",
                        "magit-branch-and-checkout",
                        "",
                    ),
                    action(
                        "s",
                        "branch.spinoff",
                        "new spin-off",
                        "magit-branch-spinoff",
                        "",
                    ),
                    action(
                        "w",
                        "branch.worktree-checkout",
                        "checkout new worktree",
                        "magit-worktree-checkout",
                        "R-6.1",
                    ),
                ],
            ),
            group(
                "Create",
                vec![
                    action(
                        "n",
                        "branch.create",
                        "new branch",
                        "magit-branch-create",
                        "",
                    ),
                    action(
                        "S",
                        "branch.spinout",
                        "new spin-out",
                        "magit-branch-spinout",
                        "",
                    ),
                    action(
                        "W",
                        "branch.worktree-create",
                        "new worktree",
                        "magit-worktree-branch",
                        "R-6.1",
                    ),
                ],
            ),
            group(
                "Do",
                vec![
                    action(
                        "C",
                        "branch.configure",
                        "configure...",
                        "magit-branch-configure",
                        "",
                    ),
                    action("m", "branch.rename", "rename", "magit-branch-rename", ""),
                    action("x", "branch.reset", "reset", "magit-branch-reset", ""),
                    action("k", "branch.delete", "delete", "magit-branch-delete", ""),
                    action(
                        "h",
                        "branch.shelve",
                        "shelve",
                        "magit-branch-shelve",
                        "R-6.1",
                    ),
                    action(
                        "H",
                        "branch.unshelve",
                        "unshelve",
                        "magit-branch-unshelve",
                        "R-6.1",
                    ),
                ],
            ),
        ],
    }
}
