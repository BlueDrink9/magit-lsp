"use strict";

const os = require("node:os");
const path = require("node:path");

const jsonc = require("jsonc-parser");

/**
/**
 * Parse a `keybindings.json` string, accepting comments and trailing commas.
 *
 * @param {string} text
 * @returns {object[]}
 */
function parseJsonc(text) {
  const errors = [];
  const value = jsonc.parse(text, errors, { allowTrailingComma: true, disallowComments: false });
  if (errors.length) {
    const error = errors[0];
    const line = text.slice(0, error.offset).split("\n").length;
    throw new Error(
      `Invalid JSONC at line ${line}, offset ${error.offset}: ${jsonc.printParseErrorCode(error.error)}`,
    );
  }
  return value;
}

/**
 * The equivalent magit command for a VSCode fold command, if there is one.
 *
 * @param {string} command
 * @returns {{command: string, args?: object}|undefined}
 */
function mapFoldCommand(command) {
  if (typeof command !== "string") {
    return undefined;
  }
  if (FOLD_COMMANDS[command]) {
    return FOLD_COMMANDS[command];
  }
  if (command === "editor.toggleFold") {
    return { command: "common.toggle-section" };
  }
  if (command.startsWith("editor.unfold")) {
    return { command: "common.show-section" };
  }
  if (command.startsWith("editor.fold")) {
    return { command: "common.hide-section" };
  }
  return undefined;
}

/**
 * Clauses that a magit view can never satisfy: its document is a server-owned
 * virtual document, so a binding gated on a language or file resource would
 * never fire. Mirroring drops only these and keeps every other user clause
 * (Vim mode, focus, extension state) under the magit guard.
 */
const NON_VIEW_WHEN =
  /^(?:!?editorLangId|!?resourceLangId|!?resourceExtname|!?resourceFilename|!?resourceDirname|!?resourcePath|!?resourceScheme)\b/;

/**
 * Conjoin a user `when` clause under the generated magit guard.
 *
 * @param {unknown} when
 * @param {string} base
 * @returns {string}
 */
function mergeWhen(when, base) {
  if (typeof when !== "string" || when.trim() === "") {
    return base;
  }
  const terms = base.split(" && ");
  for (const clause of when.split(" && ")) {
    const term = clause.trim();
    if (!term || NON_VIEW_WHEN.test(term) || terms.includes(term)) {
      continue;
    }
    terms.push(term);
  }
  return terms.join(" && ");
}

/**
 * Resolve the user's `keybindings.json`.
 *
 * An explicit `configured` path always wins. Otherwise the current profile's
 * `User/` directory is derived from the extension's global storage path
 * (`<userData>/User/globalStorage/<extension-id>`), which also covers portable
 * and custom `--user-data-dir` layouts. The OS defaults remain the fallback
 * only when no storage path is available.
 *
 * @param {{configured?: string, storagePath?: string, platform?: string, env?: NodeJS.ProcessEnv, home?: string}} options
 * @returns {string}
 */
function resolveKeybindingsPath({ configured, storagePath, platform, env = {}, home }) {
  if (configured) {
    return configured;
  }
  if (storagePath) {
    // `<userData>/User/globalStorage/<extension-id>` -> `<userData>/User/keybindings.json`
    return path.join(path.dirname(path.dirname(storagePath)), "keybindings.json");
  }
  if (platform === "darwin") {
    return path.join(home, "Library", "Application Support", "Code", "User", "keybindings.json");
  }
  if (platform === "win32") {
    return path.join(
      env.APPDATA || path.join(home, "AppData", "Roaming"),
      "Code",
      "User",
      "keybindings.json",
    );
  }
  return path.join(
    env.XDG_CONFIG_HOME || path.join(home, ".config"),
    "Code",
    "User",
    "keybindings.json",
  );
}

/**
 * Map the user's native fold shortcuts to `magit.invoke` entries.
 *
 * The result can be pasted into `keybindings.json`; `when` is scoped to a
 * magit view so the entries never affect other editors.
 *
 * @param {string|object[]} input JSONC text or an already parsed keybinding list
 * @returns {object[]}
 */
function mapFoldKeys(input) {
  const entries = typeof input === "string" ? parseJsonc(input) : input;
  if (!Array.isArray(entries)) {
    return [];
  }

  const mapped = [];
  for (const entry of entries) {
    if (!entry || typeof entry !== "object") {
      continue;
    }
    const target = mapFoldCommand(entry.command);
    if (!target) {
      continue;
    }

    // Tab entries carry the same focus-mode guard as the generated default, so a
    // mirrored Tab never claims the key while VS Code reserves it for focus.
    const tabGuard =
      entry.key === "tab" || entry.key === "shift+tab" ? " && !editorTabMovesFocus" : "";
    const baseWhen = `magit.active && !magit.textMode && editorTextFocus && !quickInputVisible && !suggestWidgetVisible && !findWidgetVisible && !renameInputVisible${tabGuard}`;
    const result = {
      key: entry.key,
      command: "magit.invoke",
      args: { command: target.command },
      when: mergeWhen(entry.when, baseWhen),
    };
    if (target.args) {
      result.args.args = target.args;
    }
    // Keep platform-specific key overrides as VSCode's own schema expects.
    for (const platform of ["mac", "linux", "win"]) {
      if (typeof entry[platform] === "string") {
        result[platform] = entry[platform];
      }
    }
    mapped.push(result);
  }
  return mapped;
}

const FOLD_COMMANDS = {
  "editor.fold": { command: "common.hide-section" },
  "editor.foldRecursively": { command: "common.hide-section", args: { recursive: true } },
  "editor.foldAll": { command: "common.hide-all" },
  "editor.foldAllBlockComment": { command: "common.hide-all" },
  "editor.foldAllMarkerRegions": { command: "common.hide-all" },
  "editor.foldAllExcept": { command: "common.hide-all" },
  "editor.unfold": { command: "common.show-section" },
  "editor.unfoldRecursively": { command: "common.show-section", args: { recursive: true } },
  "editor.unfoldAll": { command: "common.show-all" },
  "editor.unfoldAllMarkerRegions": { command: "common.show-all" },
  "editor.unfoldAllExcept": { command: "common.show-all" },
  "editor.toggleFold": { command: "common.toggle-section" },
};

for (let level = 1; level <= 7; level += 1) {
  FOLD_COMMANDS[`editor.foldLevel${level}`] = { command: "common.less-detail" };
}

module.exports = {
  parseJsonc,
  mapFoldKeys,
  resolveKeybindingsPath,
};
