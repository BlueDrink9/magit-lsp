"use strict";

/**
 * Pure mapping between `view/pick` parameters and QuickPick items/answers.
 *
 * The extension owns the actual VSCode widget; this module only shapes data
 * so the mapping can be tested without an editor.
 */

/**
 * A non-selectable separator row for one item `group`.
 *
 * @typedef {{kind: 'separator', label: string}} SeparatorRow
 */

/**
 * One selectable pick row.
 *
 * @typedef {{
 *   kind: 'item',
 *   id: string,
 *   label: string,
 *   description?: string,
 *   detail?: string,
 *   picked: boolean,
 * }} ItemRow
 */

/** @typedef {SeparatorRow|ItemRow} PickRow */

/**
 * The item rows a pick offers, in display order, with preselection applied.
 *
 * @param {import('../types/protocol').ViewPickParams.Root} params `view/pick` params
 * @returns {ItemRow[]}
 */
function pickItems(params) {
  if (!params) {
    return [];
  }
  const preselection = params.preselection || [];
  return (params.items || []).map((item) => ({
    kind: "item",
    id: item.id,
    label: item.label,
    description: item.description,
    detail: item.detail,
    picked: preselection.includes(item.id),
  }));
}

/**
 * The rows a pick displays, in server order, with a separator above each
 * distinct `group`. Ungrouped picks map to their item rows unchanged.
 *
 * @param {import('../types/protocol').ViewPickParams.Root} params `view/pick` params
 * @returns {PickRow[]}
 */
function pickRows(params) {
  const rows = pickItems(params);
  const items = (params && params.items) || [];
  /** @type {PickRow[]} */
  const out = [];
  let current;
  items.forEach((item, index) => {
    const group = typeof item.group === "string" && item.group.length > 0 ? item.group : undefined;
    if (group !== undefined && group !== current) {
      out.push({ kind: "separator", label: group });
    }
    current = group;
    out.push(rows[index]);
  });
  return out;
}

/**
 * Shape the answer for one picked row, an array of rows, or a cancel.
 *
 * Separator rows carry no id and are never answerable; picking one cancels,
 * matching an absent answer.
 *
 * @param {import('../types/protocol').ViewPickParams.Root} params `view/pick` params
 * @param {any} picked one row, an array of rows, or undefined/null on cancel (VSCode widget result boundary)
 * @returns {{cancelled: boolean, selected: string[]}}
 */
function answerFor(params, picked) {
  if (picked === undefined || picked === null) {
    return { cancelled: true, selected: [] };
  }
  const rows = Array.isArray(picked) ? picked : [picked];
  const selected = rows.filter((row) => row && typeof row.id === "string").map((row) => row.id);
  if (!Array.isArray(picked) && selected.length === 0) {
    return { cancelled: true, selected: [] };
  }
  return { cancelled: false, selected };
}

module.exports = { pickItems, pickRows, answerFor };
