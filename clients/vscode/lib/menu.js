"use strict";

/**
 * A QuickPick separator row built from a menu group title.
 *
 * @typedef {{kind: 'separator', label: string}} SeparatorRow
 */

/**
 * One selectable menu row with the canonical key the server expects.
 *
 * @typedef {{
 *   kind: 'item',
 *   label: string,
 *   description: string,
 *   key: string,
 *   itemKind: string,
 *   status: string,
 *   roadmapId: string|undefined,
 *   reason: undefined,
 *   on: boolean|undefined,
 *   value: string|null|undefined,
 *   flag: string|undefined,
 *   command: string|undefined,
 *   activationSteps: string[],
 * }} ItemRow
 */

/** @typedef {SeparatorRow|ItemRow} QuickPickRow */

/**
 * The one-line description for a QuickPick row.
 *
 * @param {import('../types/protocol').Menu.SerializedItem} item a menu `Item`
 * @param {import('../types/protocol').Menu.MenuStatus} status
 * @returns {string}
 */
function describeItem(item, status) {
  const parts = [];
  if ("flag" in item && item.flag) {
    parts.push(item.flag);
  }
  if (item.kind === "switch") {
    parts.push(item.on ? "on" : "off");
  } else if (item.kind === "option" && item.value !== undefined && item.value !== null) {
    parts.push(item.value);
  }
  if (status.status === "planned") {
    parts.push(status.roadmapId ? `planned ${status.roadmapId}` : "planned");
  }
  return parts.join(" · ");
}

/**
 * Map one menu item to a QuickPick row.
 *
 * @param {import('../types/protocol').Menu.SerializedItem} item
 * @returns {ItemRow}
 */
function quickPickItem(item) {
  const status = item.status;
  return {
    kind: "item",
    label: `${item.key}  ${item.label}`,
    description: describeItem(item, status),
    key: item.key,
    itemKind: item.kind,
    status: status.status,
    roadmapId: "roadmapId" in status ? status.roadmapId : undefined,
    reason: undefined,
    on: item.kind === "switch" ? Boolean(item.on) : undefined,
    value: item.kind === "option" ? item.value : undefined,
    flag: "flag" in item ? item.flag : undefined,
    command: item.kind === "action" ? item.command : undefined,
    activationSteps: item.activationSteps,
  };
}

/**
 * Map the structured `Menu` model to main-menu QuickPick rows.
 *
 * Group titles become separators; options and actions become selectable rows
 * whose `key` is the canonical menu key the server expects. Switches live
 * behind a second menu (see `switchQuickPickItems`): when the model holds any
 * switch, exactly one `switches` entry row opens that second menu. Typed `-`
 * or `=` opens the second menu the same way.
 *
 * @param {import('../types/protocol').Menu.Root|undefined} menu
 * @returns {QuickPickRow[]}
 */
function quickPickItems(menu) {
  /** @type {QuickPickRow[]} */
  const rows = [];
  let switches = 0;
  for (const group of (menu && menu.groups) || []) {
    /** @type {QuickPickRow[]} */
    const kept = [];
    for (const item of group.items || []) {
      if (item.kind === "switch") {
        switches += 1;
        continue;
      }
      kept.push(quickPickItem(item));
    }
    if (kept.length > 0) {
      rows.push({ kind: "separator", label: group.title });
      rows.push(...kept);
    }
  }
  if (switches > 0) {
    rows.push({
      kind: "item",
      label: "-  Switches...",
      description: `${switches} switch${switches === 1 ? "" : "es"}`,
      key: "-",
      itemKind: "switches",
      status: "implemented",
      roadmapId: undefined,
      reason: undefined,
      on: undefined,
      value: undefined,
      flag: undefined,
      command: undefined,
      activationSteps: [],
    });
  }
  return rows;
}

/**
 * Map the structured `Menu` model to switch-submenu QuickPick rows.
 *
 * Every switch keeps its canonical key and full `activationSteps`; the caller
 * sends those steps verbatim so the server toggles as before.
 *
 * @param {import('../types/protocol').Menu.Root|undefined} menu
 * @returns {QuickPickRow[]}
 */
function switchQuickPickItems(menu) {
  /** @type {QuickPickRow[]} */
  const rows = [];
  for (const group of (menu && menu.groups) || []) {
    const switches = (group.items || []).filter((item) => item.kind === "switch");
    if (switches.length === 0) {
      continue;
    }
    rows.push({ kind: "separator", label: group.title });
    for (const item of switches) {
      rows.push(quickPickItem(item));
    }
  }
  return rows;
}

const SPECIAL_CHARS = {
  " ": "Space",
  "+": "Plus",
};

/**
 * The canonical key step for one typed character (§3.8).
 *
 * @param {string} character
 * @returns {string}
 */
function charToKey(character) {
  return SPECIAL_CHARS[character] || character;
}

/**
 * Turn typed QuickPick input into `view/key` steps.
 *
 * Menu keys are characters (`c`) or two-step prefixes (`-a`, `=A`), so each
 * typed character becomes its own key request and the server keeps the pending
 * prefix. The QuickPick input is cleared after forwarding.
 *
 * @param {string|undefined} value
 * @returns {string[]}
 */
function routeTyped(value) {
  if (typeof value !== "string") {
    return [];
  }
  return Array.from(value).map(charToKey);
}

module.exports = {
  quickPickItems,
  switchQuickPickItems,
  quickPickItem,
  routeTyped,
};
