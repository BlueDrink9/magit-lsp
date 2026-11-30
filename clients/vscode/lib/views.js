"use strict";

const vscode = require("vscode");

const { deriveContext, inactiveContext } = require("./context");
const { showMenu, hideMenu } = require("./menus");
const { applyRender } = require("./requests");
const { SCHEME, store } = require("./store");
const { message } = require("./util");

/**
 * The view state that owns a virtual document.
 *
 * @param {vscode.Uri} uri
 * @returns {object|undefined}
 */
function stateForUri(uri) {
  const id = store.uriToView.get(uri.toString());
  return id ? store.views.get(id) : undefined;
}

/**
 * The view state that currently has focus.
 *
 * @returns {object|undefined}
 */
function activeState() {
  return store.activeViewId ? store.views.get(store.activeViewId) : undefined;
}

/**
 * Whether a descriptor describes a menu view.
 *
 * @param {string} kind
 * @returns {boolean}
 */
function isMenuKind(kind) {
  return typeof kind === "string" && kind.startsWith("menu.");
}

/**
 * Whether menu views render in the document instead of a QuickPick.
 *
 * Read at call time so the setting applies without reloading the extension.
 *
 * @returns {boolean}
 */
function menuInDocument() {
  return vscode.workspace.getConfiguration("magit-lsp").get("menuInDocument") === true;
}

/**
 * Store a descriptor and its virtual document, replaying any early render.
 *
 * @param {object} descriptor
 * @returns {object|undefined}
 */
function ensureView(descriptor) {
  if (!descriptor || !descriptor.id) {
    return undefined;
  }

  const existing = store.views.get(descriptor.id);
  if (existing) {
    existing.descriptor = descriptor;
    return existing;
  }

  // Keep the server URI as the identity, but use a stable, titled VSCode URI
  // so the editor never presents the repository path as a scratch filename.
  const uri = vscode.Uri.from({
    scheme: SCHEME,
    authority: descriptor.id,
    path: `/${encodeURIComponent(descriptor.title || descriptor.kind || "Magit")}`,
  });
  let resolveFirstRender;
  const state = {
    id: descriptor.id,
    rootId: undefined,
    descriptor,
    uri,
    lines: [],
    version: undefined,
    mode: descriptor.mode,
    menu: undefined,
    cursor: undefined,
    quickPick: undefined,
    quickPickHiding: false,
    pressQueue: Promise.resolve(),
    firstRender: new Promise((resolve) => {
      resolveFirstRender = resolve;
    }),
    resolveFirstRender: undefined,
  };
  state.resolveFirstRender = resolveFirstRender;
  state.firstRenderSettled = false;
  store.views.set(descriptor.id, state);
  store.uriToView.set(uri.toString(), descriptor.id);
  store.documentsChanged.fire(uri);

  const pending = store.pendingRenders.get(descriptor.id);
  if (pending) {
    store.pendingRenders.delete(descriptor.id);
    applyRender(pending);
  }
  return state;
}

/**
 * Open or focus the window for a view descriptor.
 *
 * @param {object} descriptor
 */
async function showView(descriptor) {
  const state = ensureView(descriptor);
  if (!state) {
    return;
  }
  if ((isMenuKind(descriptor.kind) || state.menu) && !menuInDocument()) {
    showMenu(state);
    return;
  }
  await showDocument(state);
}

/**
 * Show a non-menu view as a virtual document.
 *
 * @param {object} state
 */
async function showDocument(state) {
  // `view/open` returns its descriptor before the first `view/render` can
  // arrive. Do not open the provider document until its initial text is ready.
  const rendered = await state.firstRender;
  if (!rendered || store.views.get(state.id) !== state) return;
  const openedVersion = state.version;
  const document = await vscode.workspace.openTextDocument(state.uri);
  state.changingLanguage = true;
  try {
    await vscode.languages.setTextDocumentLanguage(document, "magit");
  } catch (error) {
    store.output.appendLine(`setTextDocumentLanguage failed: ${message(error)}`);
  } finally {
    state.changingLanguage = false;
  }
  await vscode.window.showTextDocument(document, { preview: false, preserveFocus: false });
  // A render can land while the document is closed for the plaintext→magit
  // language change; its change event has no open document, so the reopened
  // document keeps the snapshot it took when it opened. Notify the provider
  // once the document is shown so it reloads the latest acknowledged text.
  if (store.views.get(state.id) === state && state.version !== openedVersion) {
    store.documentsChanged.fire(state.uri);
  }
  activateView(state);
  if (state.id === store.activeViewId) {
    applyCursor(state, state.cursor);
  }
}

/** Resolve a view's initial-render wait once, whether rendered or removed. */
function settleFirstRender(state, rendered = false) {
  if (state.firstRenderSettled) return;
  state.firstRenderSettled = true;
  const resolve = state.resolveFirstRender;
  state.resolveFirstRender = undefined;
  if (resolve) resolve(rendered);
}

/**
 * Move the cursor to the server's successor position.
 *
 * @param {object} state
 * @param {{line: number, column: number}|undefined} cursor
 */
function applyCursor(state, cursor) {
  if (!cursor) {
    return;
  }
  const editor = vscode.window.visibleTextEditors.find(
    (candidate) => candidate.document.uri.toString() === state.uri.toString(),
  );
  if (!editor) {
    return;
  }
  const line = Math.min(cursor.line || 0, Math.max(0, editor.document.lineCount - 1));
  const text = editor.document.lineAt(line).text;
  const character = Math.min(cursor.column || 0, text.length);
  const position = new vscode.Position(line, character);
  editor.selection = new vscode.Selection(position, position);
  editor.revealRange(
    new vscode.Range(position, position),
    vscode.TextEditorRevealType.InCenterIfOutsideViewport,
  );
}

/**
 * Set the `magit.*` context keys for a focused view.
 *
 * @param {object|undefined} state
 */
function activateView(state) {
  store.activeViewId = state ? state.id : undefined;
  const values = state ? deriveContext(state.descriptor, state.mode) : inactiveContext();
  for (const [key, value] of Object.entries(values)) {
    void vscode.commands.executeCommand("setContext", key, value);
  }
}

/**
 * Close a view's QuickPick/document and optionally focus the previous view.
 *
 * @param {string} viewId
 * @param {boolean} focusPrevious
 */
async function closeView(viewId, focusPrevious) {
  const state = store.views.get(viewId);
  if (!state) {
    return;
  }

  hideMenu(state);
  settleFirstRender(state);
  store.views.delete(viewId);
  store.uriToView.delete(state.uri.toString());
  store.documentsChanged.fire(state.uri);

  if (store.activeViewId !== viewId) {
    return;
  }
  store.activeViewId = undefined;

  if (focusPrevious) {
    const previous = Array.from(store.views.values()).pop();
    if (previous) {
      await focusView(previous.id);
      return;
    }
  }
  activateView(undefined);
}

/**
 * The URI string a tab's input represents, at the dynamic editor boundary.
 *
 * @param {vscode.Tab} tab
 * @returns {string|undefined}
 */
function tabUri(tab) {
  const input = tab.input;
  if (!input || typeof input !== "object" || !("uri" in input) || !input.uri) {
    return undefined;
  }
  return /** @type {vscode.Uri} */ (input.uri).toString();
}

/** Close every local view belonging to one server repository session. */
async function closeRoot(rootId) {
  if (!rootId) return;
  const states = Array.from(store.views.values()).filter((state) => state.rootId === rootId);
  const uris = new Set(states.map((state) => state.uri.toString()));
  for (const state of states) {
    hideMenu(state);
    settleFirstRender(state);
    store.views.delete(state.id);
    store.uriToView.delete(state.uri.toString());
    store.pendingRenders.delete(state.id);
    store.documentsChanged.fire(state.uri);
  }
  const tabs = vscode.window.tabGroups.all
    .flatMap((group) => group.tabs)
    .filter((tab) => {
      const uri = tabUri(tab);
      return uri !== undefined && uris.has(uri);
    });
  if (tabs.length) await vscode.window.tabGroups.close(tabs, true);
  if (states.some((state) => state.id === store.activeViewId)) activateView(undefined);
}

/** Remove all local views when their server transport disconnects. */
async function disconnectViews() {
  const roots = new Set(Array.from(store.views.values(), (state) => state.rootId).filter(Boolean));
  if (roots.size) {
    for (const rootId of roots) await closeRoot(rootId);
  }
  for (const state of Array.from(store.views.values())) await closeView(state.id, false);
  store.pendingRenders.clear();
}

/**
 * Focus an already-open view.
 *
 * @param {string} viewId
 */
async function focusView(viewId) {
  const state = store.views.get(viewId);
  if (!state) {
    return;
  }
  if ((isMenuKind(state.descriptor.kind) || state.menu) && !menuInDocument()) {
    showMenu(state);
    return;
  }
  activateView(state);
  await showDocument(state);
}

exports.stateForUri = stateForUri;
exports.activeState = activeState;
exports.isMenuKind = isMenuKind;
exports.menuInDocument = menuInDocument;
exports.tabUri = tabUri;
exports.ensureView = ensureView;
exports.showView = showView;
exports.applyCursor = applyCursor;
exports.activateView = activateView;
exports.closeView = closeView;
exports.closeRoot = closeRoot;
exports.settleFirstRender = settleFirstRender;
exports.disconnectViews = disconnectViews;
exports.focusView = focusView;
