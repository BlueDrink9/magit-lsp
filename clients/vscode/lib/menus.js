"use strict";

const vscode = require("vscode");

const { quickPickItems, switchQuickPickItems, routeTyped } = require("./menu");
const { press } = require("./requests");
const { store } = require("./store");
const { message } = require("./util");

/**
 * A menu QuickPick row: a VSCode item plus the canonical menu key and steps.
 *
 * @typedef {vscode.QuickPickItem & {
 *   key?: string,
 *   activationSteps?: string[],
 *   itemKind?: string,
 *   status?: string,
 * }} MenuQuickPickItem
 */

/**
 * Show a menu view as a QuickPick.
 *
 * Switches live behind a second QuickPick opened by typing `-`/`=` or
 * accepting the switches entry. The prefix itself is never forwarded: the
 * second menu sends the full `activationSteps` on accept, so the server never
 * observes a dangling pending prefix from the submenu flow. Typed characters
 * are otherwise forwarded one key step at a time; the server owns the other
 * prefixes, chords and the pop keys, so the input is cleared after each step.
 *
 * @param {object} state
 */
function showMenu(state) {
  // `views` requires this module; resolve its export after the cycle loads.
  const { activateView } = require("./views");
  if (state.quickPick) {
    updateQuickPick(state);
    state.quickPick.show();
    activateView(state);
    return;
  }

  /** @type {vscode.QuickPick<MenuQuickPickItem>} */
  const quickPick = vscode.window.createQuickPick();
  quickPick.title = state.menu ? state.menu.title : state.descriptor.title;
  quickPick.placeholder = "Press a menu key";
  quickPick.matchOnDescription = true;
  quickPick.matchOnDetail = true;
  quickPick.items = menuItems(state.menu);
  state.quickPick = quickPick;
  store.quickPickViewId = state.id;

  quickPick.onDidChangeValue((value) => {
    if (!value) {
      return;
    }
    if (value[0] === "-" || value[0] === "=") {
      // A switch prefix opens the second menu locally; forwarding it would
      // leave a pending prefix on the server and desync the accept flow.
      quickPick.value = "";
      openSwitchMenu(state);
      return;
    }
    const steps = routeTyped(value);
    // Clearing the input raises one empty change event, which is ignored.
    quickPick.value = "";
    queueSteps(state, steps);
  });

  quickPick.onDidAccept(() => {
    const picked = quickPick.selectedItems && quickPick.selectedItems[0];
    if (!picked || !picked.key) {
      return;
    }
    if (picked.itemKind === "switches") {
      openSwitchMenu(state);
      return;
    }
    // A selectable menu row always carries its activation steps on the wire.
    queueSteps(state, /** @type {string[]} */ (picked.activationSteps));
  });

  quickPick.onDidHide(() => {
    if (state.quickPickHiding || state.switchOpen) {
      // The submenu hides the main picker while it is open; that is not a
      // cancel, so the server menu stays.
      return;
    }
    state.quickPickHiding = true;
    // Escape in the QuickPick never reaches a keybinding; tell the server to
    // pop the menu so the view stack stays in sync.
    queueSteps(state, ["Escape"]);
  });

  quickPick.show();
  activateView(state);
}

/**
 * Show the switch submenu as a second QuickPick.
 *
 * Accepting a switch row sends its full server activation steps and keeps the
 * submenu open so switches toggle as before. Dismissing the submenu returns
 * to the main menu without popping the server menu.
 *
 * @param {object} state
 */
function openSwitchMenu(state) {
  if (!state.quickPick) {
    return;
  }
  if (state.switchPick) {
    updateSwitchPick(state);
    state.switchOpen = true;
    state.switchPick.show();
    return;
  }

  /** @type {vscode.QuickPick<MenuQuickPickItem>} */
  const switchPick = vscode.window.createQuickPick();
  switchPick.title = `${state.menu ? state.menu.title : state.descriptor.title} Switches`;
  switchPick.placeholder = "Pick a switch";
  switchPick.matchOnDescription = true;
  switchPick.matchOnDetail = true;
  switchPick.items = switchMenuItems(state.menu);
  state.switchPick = switchPick;
  state.switchOpen = true;

  switchPick.onDidAccept(() => {
    const picked = switchPick.selectedItems && switchPick.selectedItems[0];
    if (picked && picked.key) {
      // A switch row always carries its full activation steps on the wire.
      queueSteps(state, /** @type {string[]} */ (picked.activationSteps));
    }
  });

  switchPick.onDidHide(() => {
    if (state.switchPickHiding) {
      return;
    }
    state.switchOpen = false;
    // Back to the main menu; the server menu stays open.
    if (state.quickPick && store.views.has(state.id)) {
      updateQuickPick(state);
      state.quickPick.show();
    }
  });

  switchPick.show();
}

/**
 * Refresh the QuickPick from the latest structured menu model.
 *
 * Both pickers stay fresh; when the menu no longer holds switches the
 * submenu closes back to the main menu.
 *
 * @param {object} state
 */
function updateQuickPick(state) {
  if (!state.quickPick) {
    return;
  }
  state.quickPick.title = state.menu ? state.menu.title : state.descriptor.title;
  state.quickPick.items = menuItems(state.menu);
  updateSwitchPick(state);
}

/**
 * Refresh the switch submenu from the latest structured menu model.
 *
 * @param {object} state
 */
function updateSwitchPick(state) {
  if (!state.switchPick) {
    return;
  }
  state.switchPick.title = `${state.menu ? state.menu.title : state.descriptor.title} Switches`;
  state.switchPick.items = switchMenuItems(state.menu);
}

/**
 * Convert one pure menu row to a VSCode QuickPick item.
 *
 * @param {import('./menu').QuickPickRow} row
 * @returns {MenuQuickPickItem}
 */
function menuRow(row) {
  if (row.kind === "separator") {
    return { label: row.label, kind: vscode.QuickPickItemKind.Separator };
  }
  return {
    label: row.label,
    description: row.description,
    detail: row.roadmapId ? `planned: ${row.roadmapId}` : row.reason,
    kind: vscode.QuickPickItemKind.Default,
    key: row.key,
    activationSteps: row.activationSteps,
    itemKind: row.itemKind,
    status: row.status,
  };
}

/**
 * Convert the pure menu rows to VSCode QuickPick items.
 *
 * @param {import('../types/protocol').Menu.Root|undefined} model
 * @returns {MenuQuickPickItem[]}
 */
function menuItems(model) {
  return quickPickItems(model).map(menuRow);
}

/**
 * Convert the pure switch rows to VSCode QuickPick items.
 *
 * @param {import('../types/protocol').Menu.Root|undefined} model
 * @returns {MenuQuickPickItem[]}
 */
function switchMenuItems(model) {
  return switchQuickPickItems(model).map(menuRow);
}

/**
 * Hide and dispose a menu QuickPick.
 *
 * @param {object} state
 */
function hideMenu(state) {
  if (state.switchPick) {
    state.switchPickHiding = true;
    state.switchPick.hide();
    state.switchPick.dispose();
    state.switchPick = undefined;
    state.switchPickHiding = false;
    state.switchOpen = false;
  }
  if (!state.quickPick) {
    return;
  }
  state.quickPickHiding = true;
  state.quickPick.hide();
  state.quickPick.dispose();
  state.quickPick = undefined;
  if (store.quickPickViewId === state.id) {
    store.quickPickViewId = undefined;
  }
}

/**
 * Serialise key steps for one view so order is preserved.
 *
 * @param {object} state
 * @param {string[]} steps
 */
function queueSteps(state, steps) {
  state.pressQueue = state.pressQueue
    .then(async () => {
      for (const step of steps) {
        if (!store.views.has(state.id)) {
          return;
        }
        await press(state.id, step, { cursor: { line: 0, column: 0 } });
        if (!store.views.has(state.id)) {
          return;
        }
      }
    })
    .catch((error) => {
      store.output.appendLine(`key failed: ${message(error)}`);
    });
}

exports.showMenu = showMenu;
exports.updateQuickPick = updateQuickPick;
exports.hideMenu = hideMenu;
exports.queueSteps = queueSteps;
