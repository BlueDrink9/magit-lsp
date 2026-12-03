//! Prepared, in-memory authority for an initial linear interactive rebase.

use crate::git::GitRepo;
use crate::rebase_todo::{RebaseTodo, TodoAction};
use crate::{Error, Result};

/// An initial rebase plan, bound to the exact clean repository state it captured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedRebase {
    base: String,
    head: String,
    head_reference: Option<String>,
    entries: Vec<crate::rebase_todo::TodoEntry>,
    membership: Vec<String>,
    /// Captured parents for merge-tolerant plans, keyed by full commit ID.
    parents: std::collections::HashMap<String, Vec<String>>,
    /// Whether this plan was prepared with `--rebase-merges`.
    merges: bool,
    index: String,
    worktree: String,
    repository: String,
    /// Extra `git rebase` arguments captured from the rebase menu.
    arguments: Vec<String>,
}

/// Result after launch validation, distinguishing refusal from an attempted Git operation.
#[derive(Debug)]
pub enum LaunchOutcome {
    Started(Result<()>),
}

impl PreparedRebase {
    /// Prepare commits after exclusive `base` through current `HEAD` for replay,
    /// adding the already validated `arguments` to the launch.
    pub fn prepare(repo: &GitRepo, base: &str, arguments: &[String]) -> Result<Self> {
        let repository = repo.repository_identity()?;
        let (head, head_reference) = repo.head_identity()?;
        let base = repo.resolve_commit(base)?;
        let (index, worktree) = repo.rebase_launch_preconditions()?;
        let merges = arguments
            .iter()
            .any(|argument| argument == "--rebase-merges");
        let (membership, parents, entries) = if merges {
            let rows = repo.replay_commits_with_parents(&base, &head)?;
            if rows.is_empty() {
                return Err(Error::new("selected base has no commits to replay"));
            }
            let mut parents = std::collections::HashMap::new();
            let mut entries = Vec::new();
            for (oid, commit_parents) in rows {
                let subject = repo
                    .commit_subject(&oid)
                    .ok()
                    .filter(|subject| !subject.is_empty())
                    .unwrap_or_else(|| "(no subject)".into());
                parents.insert(oid.clone(), commit_parents);
                entries.push(crate::rebase_todo::TodoEntry {
                    action: TodoAction::Pick,
                    oid,
                    subject,
                });
            }
            let membership = entries.iter().map(|entry| entry.oid.clone()).collect();
            (membership, parents, entries)
        } else {
            let oids = repo.linear_replay_membership(&base, &head)?;
            if oids.is_empty() {
                return Err(Error::new("selected base has no commits to replay"));
            }
            let source = oids
                .iter()
                .map(|oid| {
                    format!(
                        "pick {oid} {}\n",
                        repo.commit_subject(oid)
                            .unwrap_or_else(|_| "(no subject)".into())
                    )
                })
                .collect::<String>();
            let todo = RebaseTodo::parse(repo, source.as_bytes())?;
            (oids, std::collections::HashMap::new(), todo.entries)
        };
        Ok(Self {
            base,
            head,
            head_reference,
            entries,
            membership,
            parents,
            merges,
            index,
            worktree,
            repository,
            arguments: arguments.to_vec(),
        })
    }

    /// Current editable ordered instructions; edits remain in memory only.
    pub fn entries(&self) -> &[crate::rebase_todo::TodoEntry] {
        &self.entries
    }

    /// Replace the plan entries after validating the captured membership and todo constraints.
    pub(crate) fn replace_entries(
        &mut self,
        entries: Vec<crate::rebase_todo::TodoEntry>,
    ) -> Result<()> {
        if entries.len() != self.membership.len()
            || entries
                .iter()
                .any(|entry| !self.membership.contains(&entry.oid))
            || entries
                .iter()
                .map(|entry| &entry.oid)
                .collect::<std::collections::HashSet<_>>()
                .len()
                != entries.len()
        {
            return Err(Error::new("edited rebase plan membership changed"));
        }
        if entries.iter().any(|entry| {
            self.parents
                .get(&entry.oid)
                .is_some_and(|parents| parents.len() > 1)
                && entry.action != TodoAction::Pick
        }) {
            return Err(Error::new(
                "edited rebase plan cannot change a merge commit action",
            ));
        }
        if matches!(
            entries.first().map(|entry| entry.action),
            Some(TodoAction::Squash | TodoAction::Fixup)
        ) {
            return Err(Error::new("first todo action cannot squash or fixup"));
        }
        self.entries = entries;
        Ok(())
    }

    /// Change an entry action by full commit object ID.
    pub fn set_action(&mut self, oid: &str, action: TodoAction) -> Result<()> {
        let mut entries = self.entries.clone();
        let index = entries
            .iter()
            .position(|entry| entry.oid == oid)
            .ok_or_else(|| Error::new("commit is not in the prepared rebase plan"))?;
        entries[index].action = action;
        self.replace_entries(entries)
    }

    /// Move an existing commit before another, or to the end when `before` is absent.
    pub fn move_before(&mut self, oid: &str, before: Option<&str>) -> Result<()> {
        let mut entries = self.entries.clone();
        let from = entries
            .iter()
            .position(|entry| entry.oid == oid)
            .ok_or_else(|| Error::new("commit is not in the prepared rebase plan"))?;
        let to = match before {
            Some(id) => entries
                .iter()
                .position(|candidate| candidate.oid == id)
                .ok_or_else(|| Error::new("target is not in the prepared rebase plan"))?,
            None => entries.len(),
        };
        if oid == before.unwrap_or("") {
            return Err(Error::new("invalid todo move"));
        }
        let entry = entries.remove(from);
        let to = if to > from { to - 1 } else { to };
        entries.insert(to, entry);
        self.replace_entries(entries)
    }

    /// Recheck launch inputs without changing the edited plan or repository.
    pub fn validate_launch(&self, repo: &GitRepo) -> Result<()> {
        if matches!(
            self.entries.first().map(|entry| entry.action),
            Some(TodoAction::Squash | TodoAction::Fixup)
        ) {
            return Err(Error::new("first todo action cannot squash or fixup"));
        }
        if repo.repository_identity()? != self.repository {
            return Err(Error::new(
                "repository identity changed since rebase plan preparation",
            ));
        }
        let (head, reference) = repo.head_identity()?;
        if head != self.head {
            return Err(Error::new("HEAD changed since rebase plan preparation"));
        }
        if reference != self.head_reference {
            return Err(Error::new(
                "HEAD attachment changed since rebase plan preparation",
            ));
        }
        let (index, worktree) = repo.rebase_launch_preconditions()?;
        if index != self.index {
            return Err(Error::new("index changed since rebase plan preparation"));
        }
        if worktree != self.worktree {
            return Err(Error::new("worktree changed since rebase plan preparation"));
        }
        let current = if self.merges {
            repo.replay_commits_with_parents(&self.base, &self.head)?
                .into_iter()
                .map(|(oid, _parents)| oid)
                .collect()
        } else {
            repo.linear_replay_membership(&self.base, &self.head)?
        };
        let mut planned = self
            .entries
            .iter()
            .map(|entry| entry.oid.clone())
            .collect::<Vec<_>>();
        planned.sort();
        let mut captured = self.membership.clone();
        captured.sort();
        if current != self.membership || planned != captured {
            return Err(Error::new("edited rebase plan membership changed"));
        }
        if self.merges {
            self.validate_merge_topology()?;
        }
        Ok(())
    }

    /// A label that cannot be confused with the original commit object ID.
    fn merge_label(oid: &str) -> String {
        format!("magit-{oid}")
    }

    /// Resolve a parent to the todo revision available when a child references it.
    fn parent_position(&self, parent: &str) -> String {
        if parent == self.base {
            "onto".to_owned()
        } else if self.parents.contains_key(parent) {
            Self::merge_label(parent)
        } else {
            // Untouched ancestors keep their original object identity.
            parent.to_owned()
        }
    }

    /// Check edited order still lets each replayed commit reference its parents.
    fn validate_merge_topology(&self) -> Result<()> {
        let referenced = self
            .parents
            .values()
            .flatten()
            .map(String::as_str)
            .collect::<std::collections::HashSet<_>>();
        let mut seen = std::collections::HashSet::new();
        for entry in &self.entries {
            let parents = self.parents.get(&entry.oid).cloned().unwrap_or_default();
            if parents.len() > 1 && entry.action != TodoAction::Pick {
                return Err(Error::new(
                    "edited rebase plan cannot change a merge commit action",
                ));
            }
            if entry.action == TodoAction::Drop && referenced.contains(entry.oid.as_str()) {
                return Err(Error::new(
                    "edited rebase plan drops a commit needed by a merge",
                ));
            }
            for parent in &parents {
                if parent == &self.base || !self.parents.contains_key(parent) {
                    // The base and untouched ancestors are always resolvable.
                    continue;
                }
                if !seen.contains(parent.as_str()) {
                    return Err(Error::new(
                        "edited rebase plan breaks merge parent ordering",
                    ));
                }
            }
            if entry.action != TodoAction::Drop {
                seen.insert(entry.oid.clone());
            }
        }
        Ok(())
    }

    /// Revalidate captured repository state, then launch this exact edited plan.
    pub fn launch(&self, repo: &GitRepo, executable: &std::path::Path) -> Result<()> {
        match self.launch_outcome(repo, executable, &[])? {
            LaunchOutcome::Started(result) => result,
        }
    }

    /// Revalidate, then distinguish a preflight refusal from a started Git operation.
    ///
    /// `editor_env` carries the registered commit-message editor variables Git
    /// needs for `reword`/`squash`; without a managed `GIT_EDITOR` those actions
    /// stay refused rather than falling back to an ambient terminal editor.
    pub fn launch_outcome(
        &self,
        repo: &GitRepo,
        executable: &std::path::Path,
        editor_env: &[(&str, &str)],
    ) -> Result<LaunchOutcome> {
        self.validate_launch(repo)?;
        if self
            .entries
            .iter()
            .any(|entry| matches!(entry.action, TodoAction::Reword | TodoAction::Squash))
            && !editor_env.iter().any(|(key, _)| *key == "GIT_EDITOR")
        {
            return Err(Error::new(
                "prepared rebase message editing requires the managed commit-message editor",
            ));
        }
        let mut todo = String::new();
        if self.merges {
            todo.push_str("label onto\n");
            let mut current = "onto".to_owned();
            for entry in &self.entries {
                let parents = self.parents.get(&entry.oid).cloned().unwrap_or_default();
                let target = parents
                    .first()
                    .map(|parent| self.parent_position(parent))
                    .unwrap_or_else(|| "onto".to_owned());
                if target != current {
                    todo.push_str(&format!("reset {target}\n"));
                }
                if parents.len() > 1 {
                    let merges = parents[1..]
                        .iter()
                        .map(|parent| self.parent_position(parent))
                        .collect::<Vec<_>>()
                        .join(" ");
                    todo.push_str(&format!("merge -C {} {merges}", entry.oid));
                    if !entry.subject.is_empty() {
                        todo.push_str(&format!(" # {}", entry.subject));
                    }
                    todo.push('\n');
                } else {
                    let action = match entry.action {
                        TodoAction::Pick => "pick",
                        TodoAction::Reword => "reword",
                        TodoAction::Edit => "edit",
                        TodoAction::Squash => "squash",
                        TodoAction::Fixup => "fixup",
                        TodoAction::Drop => "drop",
                    };
                    todo.push_str(&format!("{action} {} {}\n", entry.oid, entry.subject));
                }
                if entry.action != TodoAction::Drop {
                    todo.push_str(&format!("label {}\n", Self::merge_label(&entry.oid)));
                    current = Self::merge_label(&entry.oid);
                }
            }
        } else {
            for entry in &self.entries {
                let action = match entry.action {
                    TodoAction::Pick => "pick",
                    TodoAction::Reword => "reword",
                    TodoAction::Edit => "edit",
                    TodoAction::Squash => "squash",
                    TodoAction::Fixup => "fixup",
                    TodoAction::Drop => "drop",
                };
                todo.push_str(&format!("{action} {} {}\n", entry.oid, entry.subject));
            }
        }
        Ok(LaunchOutcome::Started(
            repo.launch_interactive_rebase_with_env(
                &self.base,
                Some(todo.as_bytes()),
                crate::rebase_sequence_editor::SequenceEditorPolicy::PreparedReplacement,
                executable,
                editor_env,
                &self.arguments,
            ),
        ))
    }
}
