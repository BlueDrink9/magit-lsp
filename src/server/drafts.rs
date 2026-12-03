use super::*;

/// Validated identity for the `commit-message.add-signoff` draft command.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct SignoffParams {
    /// Semantic command; only commit-message.add-signoff is accepted here.
    command: String,
    /// Server-issued run identity.
    run_id: String,
    /// Exact server-issued commit draft URI.
    uri: String,
    /// Exact synchronized document version the trailer edit is based on.
    version: i32,
}

/// Whether `uri` addresses a Git commit-message file, not a rebase todo.
fn is_commit_message_uri(uri: &str) -> bool {
    crate::file_uri::path_from_uri(uri)
        .and_then(|path| path.file_name().map(|name| name == "COMMIT_EDITMSG"))
        .unwrap_or(false)
}

/// Publish advisory lint for one commit message; an empty `text` clears it.
fn publish_commit_lint(shared: &Shared, uri: &str, version: Option<i32>, text: &str) {
    if !is_commit_message_uri(uri) {
        return;
    }
    let diagnostics: Vec<Value> = crate::editor::lint::diagnostics(text)
        .into_iter()
        .map(|diagnostic| {
            serde_json::json!({
                "range": {
                    "start": {"line": diagnostic.line, "character": diagnostic.start},
                    "end": {"line": diagnostic.line, "character": diagnostic.end},
                },
                "severity": 2,
                "source": "magit-lsp",
                "message": diagnostic.message,
            })
        })
        .collect();
    let params = match version {
        Some(version) => {
            serde_json::json!({"uri": uri, "version": version, "diagnostics": diagnostics})
        }
        None => serde_json::json!({"uri": uri, "diagnostics": diagnostics}),
    };
    let _ = shared.sender.send(Message::Notification(Notification::new(
        "textDocument/publishDiagnostics".to_string(),
        params,
    )));
}

/// Clear advisory lint for a closing, cancelled or replaced commit draft.
fn clear_commit_lint(shared: &Shared, uri: &str) {
    publish_commit_lint(shared, uri, None, "");
}

/// Push one versioned whole-document edit through the client's `workspace/applyEdit`.
fn push_apply_edit(
    shared: &Shared,
    uri: &str,
    version: i32,
    current: &str,
    text: &str,
) -> Result<()> {
    let encoding = shared
        .client
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .encoding;
    let edit = whole_document_edit(uri, version, current, text, encoding);
    let (pending, receiver) =
        shared.register_outbound("workspace/applyEdit", serde_json::json!({"edit": edit}))?;
    let runtime = shared
        .runtime
        .clone()
        .ok_or_else(|| Error::new("server runtime is unavailable"))?;
    let shared = shared.clone();
    runtime.spawn(async move {
        let _ = shared.await_outbound(pending, receiver).await;
    });
    Ok(())
}

/// Draft barriers on the receive-order lane; JSON-RPC ids correlate results.
#[cfg(unix)]
pub(super) fn draft_request(shared: &Shared, request: &Request) -> Result<Value> {
    let response = match request.method.as_str() {
        "workspace/executeCommand" => {
            let params: lsp_types::ExecuteCommandParams = from_params(request.params.clone())?;
            if params.command != "magit.command" || params.arguments.len() != 1 {
                return Err(Error::new(
                    "Expected magit.command with one semantic command",
                ));
            }
            if params.arguments[0]["command"] == "common.cancel" {
                let command: crate::protocol::EditAbortParams =
                    from_params(params.arguments[0].clone())?;
                if command.command != "common.cancel"
                    || editor::registry().run_for_uri(&shared.draft_owner, &command.uri)?
                        != command.run_id
                {
                    return Err(Error::new(
                        "Commit draft abort identity is stale or foreign",
                    ));
                }
                let documents = shared.documents.lock().unwrap_or_else(|p| p.into_inner());
                if !documents
                    .get(&command.uri)
                    .is_some_and(|doc| !doc.repair && doc.version == command.version)
                {
                    return Err(Error::new(
                        "Wait for the exact synchronized document version",
                    ));
                }
                drop(documents);
                let repo = editor::registry().repo_for_uri(&shared.draft_owner, &command.uri)?;
                if !editor::registry().resolve(&command.run_id, editor::Reply::Abort) {
                    return Err(Error::new("Commit draft is no longer pending"));
                }
                clear_commit_lint(shared, &command.uri);
                super::view_execution::close_draft_companion(shared, &repo, &command.run_id);
                return serde_json::to_value(crate::protocol::EditAbortResult::Aborted {
                    run_id: command.run_id,
                    uri: command.uri,
                    version: command.version,
                })
                .map_err(|error| Error::new(error.to_string()));
            }
            if params.arguments[0]["command"] == "commit-message.add-signoff" {
                let signoff: SignoffParams = from_params(params.arguments[0].clone())?;
                if signoff.command != "commit-message.add-signoff" {
                    return Err(Error::new(
                        "Only commit-message.add-signoff is supported here",
                    ));
                }
                let run = editor::registry().run_for_uri(&shared.draft_owner, &signoff.uri)?;
                if run != signoff.run_id {
                    return Err(Error::new("Commit draft run is stale or foreign"));
                }
                let (text, version) = editor::registry().apply(
                    &shared.draft_owner,
                    &run,
                    &signoff.uri,
                    |draft, _context| {
                        let live = draft
                            .live()
                            .ok_or_else(|| Error::new("Commit draft is not synchronized"))?;
                        if live.version() != signoff.version {
                            return Err(Error::new(
                                "Wait for the exact synchronized document version",
                            ));
                        }
                        Ok((live.text().to_string(), live.version()))
                    },
                )?;
                let repo_path =
                    editor::registry().repo_for_uri(&shared.draft_owner, &signoff.uri)?;
                let ident = crate::git::GitRepo::open(repo_path.as_str())?.author_ident()?;
                let signed = crate::editor::lint::add_signoff(&text, &ident);
                if signed != text {
                    push_apply_edit(shared, &signoff.uri, version, &text, &signed)?;
                }
                return Ok(Value::Null);
            }
            let command: EditConfirmParams = from_params(params.arguments[0].clone())?;
            if command.command != "common.confirm" {
                return Err(Error::new("Only common.confirm is supported here"));
            }
            if editor::registry()
                .run_for_uri(&shared.draft_owner, &command.uri)
                .ok()
                .as_deref()
                != Some(command.run_id.as_str())
            {
                return Err(Error::new("Commit draft is no longer pending"));
            }
            let p = DraftFinishParams {
                run_id: command.run_id,
                uri: command.uri,
                version: command.version,
                reason: match command.source {
                    EditConfirmSource::Synchronized => DraftFinishReason::Confirm,
                    EditConfirmSource::SavedFile => DraftFinishReason::NormalClose,
                },
            };
            if p.reason == DraftFinishReason::Confirm {
                let documents = shared.documents.lock().unwrap_or_else(|p| p.into_inner());
                if !documents
                    .get(&p.uri)
                    .is_some_and(|doc| !doc.repair && doc.version == p.version)
                {
                    return Err(Error::new(
                        "Wait for the exact synchronized document version; full-text repair may be required",
                    ));
                }
            }
            // Open the publication window before Git resumes: the detached
            // worker holds it across the commit's renders and the Committed
            // outcome, so no watcher refresh can interleave between the
            // confirm's own effects and that outcome.
            let repo = editor::registry().repo_for_uri(&shared.draft_owner, &p.uri)?;
            shared.hold_deferred_publication(repo.clone());
            let finished = editor::registry().finish(&shared.draft_owner, &p);
            if finished.is_err()
                && editor::registry()
                    .run_for_uri(&shared.draft_owner, &p.uri)
                    .is_ok()
            {
                // The action failed without releasing the draft: Git never
                // resumes and no worker will open the window, so clear the
                // marker. A released draft leaves it to the worker.
                shared.reclaim_deferred_publication(&repo);
            }
            if let Some(warning) = finished? {
                let _ = shared
                    .sender
                    .send(custom_ui(&shared.client).effects(ViewEffectsParams {
                        effects: vec![Effect::message(MessageLevel::Warn, warning)],
                    }));
            }
            super::view_execution::close_draft_companion(shared, &repo, &p.run_id);
            EditConfirmation::Confirmed {
                run_id: p.run_id,
                uri: p.uri,
                version: p.version,
            }
        }
        _ => return Err(Error::new("Unknown commit draft request")),
    };
    serde_json::to_value(response).map_err(|error| Error::new(error.to_string()))
}

/// Whether a synchronized document belongs to this Plain connection: a pending
/// draft run or a server-owned presentation document. Rich clients keep their
/// own documents, so only Plain applies this ownership check.
fn draft_document_is_owned(shared: &Shared, uri: &str) -> bool {
    if editor::registry()
        .run_for_uri(&shared.draft_owner, uri)
        .is_ok()
    {
        return true;
    }
    let plain = matches!(
        shared
            .client
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .presentation
            .as_ref(),
        Some(Presentation::Plain(_))
    );
    !plain || is_plain_provider_uri(shared, uri) || is_workspace_commit_message(shared, uri)
}

/// Whether the URI addresses a workspace repository's commit message file, which
/// a Plain client may open before a draft run claims it.
fn is_workspace_commit_message(shared: &Shared, uri: &str) -> bool {
    let Some(path) = crate::file_uri::path_from_uri(uri) else {
        return false;
    };
    if !path
        .file_name()
        .is_some_and(|name| name == "COMMIT_EDITMSG")
    {
        return false;
    }
    let Some(dir) = path.parent() else {
        return false;
    };
    let dir = crate::path::canonical_or_raw(dir);
    shared
        .client
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .workspace_repositories
        .iter()
        .any(|repository| repository.git_dir == dir)
}

/// Accepted Plain change data captured before replacing the mirrored document.
pub(super) struct AcceptedChange {
    pub(super) pre: crate::docstore::Document,
    pub(super) changes: Vec<crate::docstore::Change>,
    pub(super) post_version: i32,
    pub(super) post_text: String,
}

/// Whether a pending draft run on this connection owns `uri`. Platforms
/// without draft transport never have a pending run.
fn has_pending_draft(shared: &Shared, uri: &str) -> bool {
    editor::registry()
        .run_for_uri(&shared.draft_owner, uri)
        .is_ok()
}

/// Finish the pending draft run owning a synchronized close; it is known to
/// exist because [`has_pending_draft`] was checked first.
#[cfg(unix)]
fn finish_pending_close(shared: &Shared, uri: &str) -> Result<()> {
    let run = editor::registry().run_for_uri(&shared.draft_owner, uri)?;
    let repo = editor::registry().repo_for_uri(&shared.draft_owner, uri)?;
    let close_confirms = shared
        .client
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .close_confirms;
    if close_confirms {
        let result = editor::registry().finish(
            &shared.draft_owner,
            &DraftFinishParams {
                run_id: run.clone(),
                uri: uri.to_string(),
                version: 0,
                reason: DraftFinishReason::NormalClose,
            },
        );
        if result.is_err() {
            editor::registry().apply(&shared.draft_owner, &run, uri, |draft, context| {
                draft.did_close(context)
            })?;
        }
        result?;
    } else {
        editor::registry().apply(&shared.draft_owner, &run, uri, |draft, context| {
            draft.did_close(context)
        })?;
    }
    super::view_execution::close_draft_companion(shared, &repo, &run);
    Ok(())
}

/// Apply synchronized text on every platform and forward accepted snapshots to
/// any pending draft where draft transport exists.
pub(super) fn draft_notification(
    shared: &Shared,
    notification: &Notification,
) -> Result<Option<AcceptedChange>> {
    use lsp_types::{
        DidChangeTextDocumentParams, DidCloseTextDocumentParams, DidOpenTextDocumentParams,
    };
    if shared.closing.load(Ordering::SeqCst) {
        return Err(Error::new("Server is shutting down"));
    }
    match notification.method.as_str() {
        "textDocument/didOpen" => {
            let p: DidOpenTextDocumentParams = from_params(notification.params.clone())?;
            let doc = p.text_document;
            let uri = doc.uri.as_str();
            if !draft_document_is_owned(shared, uri) {
                return Err(Error::new(
                    "Commit draft URI is not pending on this connection",
                ));
            }
            #[cfg(unix)]
            if let Ok(run) = editor::registry().run_for_uri(&shared.draft_owner, uri) {
                editor::registry().apply(&shared.draft_owner, &run, uri, |draft, context| {
                    draft.did_open(context, doc.version, doc.text.as_bytes())
                })?;
            }
            publish_commit_lint(shared, uri, Some(doc.version), &doc.text);
            shared
                .documents
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .open(uri, doc.text, doc.version);
            Ok(None)
        }
        "textDocument/didChange" => {
            let p: DidChangeTextDocumentParams = from_params(notification.params.clone())?;
            let uri = p.text_document.uri.as_str();
            if !draft_document_is_owned(shared, uri) {
                return Err(Error::new(
                    "Commit draft change is detached, stale or duplicated",
                ));
            }
            let encoding = shared
                .client
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .encoding;
            let changes = p
                .content_changes
                .iter()
                .map(|change| StoredChange {
                    start: change.range.map(|r| (r.start.line, r.start.character)),
                    end: change.range.map(|r| (r.end.line, r.end.character)),
                    text: change.text.clone(),
                })
                .collect::<Vec<_>>();
            let mut docs = shared.documents.lock().unwrap_or_else(|p| p.into_inner());
            let Some(mut candidate) = docs.get(uri).cloned() else {
                return Err(Error::new("Document is not open"));
            };
            let pre = candidate.clone();
            if candidate
                .change(p.text_document.version, &changes, encoding)
                .is_err()
            {
                let stale_full_text =
                    p.content_changes.len() == 1 && p.content_changes[0].range.is_none();
                drop(docs);
                if stale_full_text {
                    return Err(Error::new(
                        "Commit draft change is detached, stale or duplicated",
                    ));
                }
                return Err(Error::new(
                    "Invalid document change or stale or duplicated version; document requires repair",
                ));
            }
            let text = candidate.text.clone();
            let captured = crate::presentation::keys::capture(&pre, &changes, &candidate, encoding)
                .ok_or_else(|| {
                    Error::new("Accepted change did not derive its stored post-state")
                })?;
            let handoff = AcceptedChange {
                pre: captured.pre,
                changes: captured.changes,
                post_version: captured.post_version,
                post_text: captured.post_text,
            };
            #[cfg(unix)]
            if let Ok(run) = editor::registry().run_for_uri(&shared.draft_owner, uri) {
                editor::registry().apply(&shared.draft_owner, &run, uri, |draft, context| {
                    if draft.opened() {
                        draft.did_change(context, p.text_document.version, text.as_bytes())
                    } else {
                        // A preopened buffer has no second didOpen. Attach only
                        // after its synchronized echo matches the new template;
                        // an applyEdit success alone never proves delivery.
                        draft.did_open(context, p.text_document.version, text.as_bytes())
                    }
                })?;
            }
            docs.replace(uri, candidate)
                .map_err(|_| Error::new("Document is not open"))?;
            publish_commit_lint(shared, uri, Some(p.text_document.version), &text);
            Ok(Some(handoff))
        }
        "textDocument/didClose" => {
            let p: DidCloseTextDocumentParams = from_params(notification.params.clone())?;
            let uri = p.text_document.uri.as_str();
            let owned = draft_document_is_owned(shared, uri);
            shared
                .documents
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .close(uri);
            clear_commit_lint(shared, uri);
            if !has_pending_draft(shared, uri) {
                return if owned {
                    // A close after an abort just detaches the document store.
                    Ok(None)
                } else {
                    Err(Error::new(
                        "Commit draft URI is not pending on this connection",
                    ))
                };
            }
            #[cfg(unix)]
            finish_pending_close(shared, uri)?;
            Ok(None)
        }
        "textDocument/didSave" => {
            let p: lsp_types::DidSaveTextDocumentParams = from_params(notification.params.clone())?;
            if let Some(text) = p.text {
                shared
                    .documents
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .save_text(p.text_document.uri.as_str(), &text)
                    .map_err(|_| Error::new("Save text does not match an open document; synchronize changes before saving"))?;
            }
            Ok(None)
        }
        _ => Err(Error::new("Unknown commit draft notification")),
    }
}

/// Reject managed drafts on platforms without the validated helper boundary.
#[cfg(not(unix))]
pub(super) fn draft_request(_shared: &Shared, _request: &Request) -> Result<Value> {
    Err(Error::new("managed commit drafts require Unix"))
}
