"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const { spawnSync } = require("node:child_process");
const vscode = require("./fake/vscode");

const { deriveContext, inactiveContext } = require("../lib/context");
const { applyRender } = require("../lib/render");
const { quickPickItems, switchQuickPickItems, routeTyped } = require("../lib/menu");
const { parseJsonc, mapFoldKeys, resolveKeybindingsPath } = require("../lib/foldkeys");
const { promptItems, answerFor: answerPrompt, customChoice } = require("../lib/prompt");
const { pickItems, pickRows, answerFor: answerPick } = require("../lib/pick");
const { isEditEffect, editingContext, draftAction } = require("../lib/edit");
const { mergeProfiles } = require("../lib/keybindings");
const promptVectors = require("../../../tests/data/client-contracts.json").prompts;
const pickVectors = require("../../../tests/data/client-contracts.json").picks;
const noVisionPolicy = require("./no-vision");
const { warning, resolveCommand, protocolError } = require("../lib/version");
const { createVersionFixture } = require("./e2e/version-fixture");
const { selectSuiteMode, withSuiteMode } = require("./e2e/focused-mode");
const { suiteResult, failureText, waitForOwnedProcesses } = require("./e2e/launcher-result");
const renderVectors = require("../../../tests/data/client-contracts.json").renders;
const advertisementVectors = require("../../../tests/data/client-contracts.json").advertisements;

const failures = [];
let passed = 0;
/**
 * Wall-clock duration of each executed test, printed after the suite result.
 * Instrumentation only: it changes no work.
 *
 * @type {[string, number][]}
 */
const timings = [];

/**
 * Run one named test and record its failure instead of stopping the suite.
 *
 * @param {string} name
 * @param {() => void} body
 */
function test(name, body) {
  const start = Date.now();
  try {
    body();
    passed += 1;
  } catch (error) {
    failures.push({ name, error });
  } finally {
    timings.push([name, Date.now() - start]);
  }
}

/** Print the ten slowest tests and suite phases, then the recorded total. */
function reportTimings() {
  const slowest = [...timings].sort((left, right) => right[1] - left[1]).slice(0, 10);
  let total = 0;
  for (const [, ms] of timings) total += ms;
  console.log("slowest tests (timing):");
  for (const [name, ms] of slowest) console.log(`${name}: ${ms}ms`);
  console.log(`timing total=${total}ms`);
}

test("optional VSCode runner selects explicit and PATH editors in precedence order", () => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "vscode-editor-selection-"));
  const bin = path.join(directory, "bin");
  fs.mkdirSync(bin);
  const codium = path.join(bin, "codium");
  const code = path.join(bin, "code");
  const explicit = path.join(directory, "explicit-editor");
  for (const file of [codium, code, explicit]) {
    fs.writeFileSync(file, "");
    fs.chmodSync(file, 0o755);
  }
  const runner = path.join(__dirname, "e2e", "run.mjs");
  const select = (extra = {}) =>
    spawnSync(process.execPath, [runner, "--select-editor"], {
      encoding: "utf8",
      env: { ...process.env, PATH: bin, MAGIT_VSCODE_BIN: "", ...extra },
    });
  try {
    assert.equal(select({ MAGIT_VSCODE_BIN: explicit }).stdout.trim(), explicit);
    assert.equal(select().stdout.trim(), codium);
    fs.unlinkSync(codium);
    assert.equal(select().stdout.trim(), code);
    fs.unlinkSync(code);
    const absent = select();
    assert.equal(absent.status, 1);
    assert.equal(absent.stdout.trim(), "");
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("focused version warning runner fails when native prerequisites are missing", () => {
  const runner = path.join(__dirname, "e2e", "run.mjs");
  const result = spawnSync(process.execPath, [runner], {
    encoding: "utf8",
    env: { PATH: "", DISPLAY: "", MAGIT_VSCODE_BIN: "", MAGIT_VSCODE_VERSION_WARNING_ONLY: "1" },
  });
  assert.equal(result.status, 1);
  assert.match(result.stdout, /^FAIL e2e: no `code`\/`codium` binary found/m);
});

test("version warning target selects version suite branch instead of generic evidence", () => {
  const launchEnvironment = withSuiteMode({ MAGIT_VSCODE_VERSION_WARNING_ONLY: "1" });
  assert.equal(launchEnvironment.MAGIT_VSCODE_SUITE_MODE, "version");
  assert.equal(selectSuiteMode(launchEnvironment), "version");
  assert.notEqual(selectSuiteMode(launchEnvironment), "generic");
});

test("native launcher preserves suite exception and reports original failure details", () => {
  const error = new Error("suite exploded");
  const result = suiteResult(error);
  assert.equal(result.status, 1);
  assert.equal(result.error.message, "suite exploded");
  assert.match(result.error.stack, /suite exploded/);
  assert.match(failureText(result), /suite exploded/);
  assert.match(failureText(result), /Error: suite exploded/);
});

test("native artifact launcher exposes bounded owned-process cleanup", () => {
  assert.equal(typeof waitForOwnedProcesses, "function");
  const runner = fs.readFileSync(path.join(__dirname, "e2e", "run.mjs"), "utf8");
  assert.match(
    runner,
    /stopOwned\(directory\);\s*const remainingOwnedPids = focusedArtifact\s*\? await waitForOwnedProcesses\(\(\) => ownedPids\(directory\)\)/,
  );
  assert.match(runner, /remainingOwnedPids\.length === 0/);
  assert.match(runner, /result\.status === 0 && evidenceReady/);
});

test("mismatched extension fixture isolates manifest version, runtime and cleanup", () => {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "vscode-version-fixture-"));
  const sourceManifest = fs.readFileSync(path.join(__dirname, "..", "package.json"));
  const fixture = createVersionFixture(directory);
  try {
    const copiedManifest = JSON.parse(
      fs.readFileSync(path.join(fixture.extensionPath, "package.json"), "utf8"),
    );
    const original = JSON.parse(sourceManifest);
    assert.equal(copiedManifest.version, "9999.0.0");
    assert.equal(copiedManifest.name, original.name);
    assert.equal(copiedManifest.publisher, original.publisher);
    assert.equal(copiedManifest.main, original.main);
    assert.deepEqual(copiedManifest.contributes, original.contributes);
    assert.equal(fs.existsSync(path.join(fixture.extensionPath, "extension.js")), true);
    assert.equal(fs.existsSync(path.join(fixture.extensionPath, "lib", "session.js")), true);
    assert.equal(
      require.resolve("../types/shared-lists", {
        paths: [path.join(fixture.extensionPath, "lib")],
      }),
      path.join(fixture.extensionPath, "types", "shared-lists.js"),
    );
    assert.equal(
      require.resolve("jsonc-parser", { paths: [fixture.extensionPath] }),
      require.resolve("jsonc-parser", { paths: [path.join(__dirname, "..")] }),
    );
    assert.deepEqual(fs.readFileSync(path.join(__dirname, "..", "package.json")), sourceManifest);
  } finally {
    fixture.cleanup();
    assert.equal(fs.existsSync(fixture.extensionPath), false);
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("E2E extension identity follows the canonical package manifest", () => {
  const manifest = require("../package.json");
  const canonicalId = `${manifest.publisher}.${manifest.name}`;
  const e2e = (file) => fs.readFileSync(path.join(__dirname, "e2e", file), "utf8");
  const suite = e2e("suite.js");
  const cache = e2e("download-startup.js");
  const lifecycle = e2e("real-file-lifecycle.js");

  // One live constant, derived from the shipped manifest instead of hardcoded.
  assert.equal(
    require("./e2e/download-startup.js").EXTENSION_ID,
    canonicalId,
    "the cache-root constant equals the canonical publisher.name",
  );
  assert.equal(
    require("./e2e/download-startup.js").EXTENSION_STORAGE_ID,
    canonicalId.toLowerCase(),
    "the storage identity is the lowercased canonical ID",
  );
  for (const [name, source] of [
    ["suite.js", suite],
    ["download-startup.js", cache],
    ["real-file-lifecycle.js", lifecycle],
  ]) {
    assert(!source.includes("magit-lsp.magit-lsp"), `${name} still hardcodes the retired ID`);
  }

  // Every live lookup and cache-root assertion uses that same constant.
  for (const [name, source] of [
    ["suite.js", suite],
    ["real-file-lifecycle.js", lifecycle],
  ]) {
    assert(source.includes("getExtension(EXTENSION_ID)"), `${name}: lookup uses the canonical ID`);
  }
  assert.match(
    suite,
    /basename\(cacheRoot\),\s*\n\s*EXTENSION_STORAGE_ID,/,
    "cache basename assertion uses the storage ID",
  );
  assert(
    suite.includes("globalStorage/${EXTENSION_STORAGE_ID}"),
    "cacheLocation evidence uses the storage ID",
  );
  assert(
    cache.includes('path.join(directory, "user", "User", "globalStorage", EXTENSION_STORAGE_ID)'),
    "the seeded cache root is the profile globalStorage directory for the storage ID",
  );
  assert(
    cache.includes("EXTENSION_STORAGE_ID = EXTENSION_ID.toLowerCase()"),
    "the storage identity lowercases the canonical ID",
  );

  // The installed-VSIX path still loads the installed copy and records its id.
  assert(suite.includes("path.dirname(extension.extensionPath)"), "installed copy is located");
  assert(
    suite.includes("installedRoot,"),
    "installed copy is asserted against the isolated profile",
  );
  assert(
    suite.includes("extensionId: extension.id"),
    "installed-VSIX evidence records extension.id",
  );
  assert(suite.includes("sourceTreeLoaded: false"), "source tree is not the installed copy");
});

// lib/context.js -----------------------------------------------------------

test("a status descriptor derives the status scope", () => {
  const keys = deriveContext({ id: "v1", scope: "status", capture: false }, "interactive");
  assert.deepEqual(keys, {
    "magit.active": true,
    "magit.scope": "status",
    "magit.textMode": false,
    "magit.capture": false,
  });
});

test("a menu descriptor uses the shared menu scope and keeps capture", () => {
  const keys = deriveContext({ id: "v2", scope: "menu.commit", capture: true }, "interactive");
  assert.equal(keys["magit.scope"], "menu");
  assert.equal(keys["magit.capture"], true);
  assert.equal(keys["magit.textMode"], false);
});

test("text mode turns capture off", () => {
  const keys = deriveContext({ id: "v3", scope: "menu.rebase", capture: true }, "text");
  assert.equal(keys["magit.scope"], "menu");
  assert.equal(keys["magit.textMode"], true);
  assert.equal(keys["magit.capture"], false);
});

test("no descriptor means inactive", () => {
  assert.deepEqual(deriveContext(undefined, "interactive"), {
    "magit.active": false,
    "magit.scope": "",
    "magit.textMode": false,
    "magit.capture": false,
  });
  assert.equal(inactiveContext()["magit.active"], false);
});

// lib/render.js ------------------------------------------------------------

for (const vector of renderVectors) {
  test(`render contract: ${vector.name}`, () => {
    const result = applyRender(vector.initialLines, vector.initialVersion, vector.render);
    assert.deepEqual(result.lines, vector.expectedLines);
    assert.equal(result.version, vector.expectedVersion);
    assert.equal(
      result.status,
      vector.outcome === "resync"
        ? "resync"
        : vector.render.text
          ? "full"
          : vector.render.edits
            ? "edits"
            : "none",
    );
    if (vector.expectedMetadata) assert.equal(result.mode, vector.expectedMetadata.mode);
  });
}

// lib/menu.js --------------------------------------------------------------

const MENU_MODEL = {
  id: "commit",
  title: "Commit",
  groups: [
    {
      title: "Arguments",
      items: [
        {
          kind: "switch",
          key: "-a",
          flag: "--all",
          label: "Stage all modified and deleted files",
          on: true,
          activationSteps: ["-", "a"],
          status: { status: "implemented" },
        },
        {
          kind: "option",
          key: "=A",
          flag: "--author=",
          label: "Override the author",
          value: "Alice",
          reader: "text",
          status: { status: "implemented" },
        },
      ],
    },
    {
      title: "Create",
      items: [
        {
          kind: "action",
          key: "c",
          command: "commit.create",
          label: "Commit",
          status: { status: "implemented" },
        },
        {
          kind: "action",
          key: "e",
          command: "commit.extend",
          label: "Extend HEAD",
          status: { status: "planned", roadmapId: "R-4.1" },
        },
      ],
    },
  ],
  savedArgs: { switches: [], options: {} },
};

test("QuickPick rows follow the menu groups", () => {
  const rows = quickPickItems(MENU_MODEL);
  assert.equal(rows.length, 6);

  assert.equal(rows[0].kind, "separator");
  assert.equal(rows[0].label, "Arguments");

  // Switches live behind the second menu; the main menu keeps options.
  assert.equal(rows[1].key, "=A");
  assert.equal(rows[1].value, "Alice");
  assert.match(rows[1].description, /--author=/);

  assert.equal(rows[2].label, "Create");
  assert.equal(rows[3].key, "c");
  assert.equal(rows[3].status, "implemented");

  assert.equal(rows[4].key, "e");
  assert.equal(rows[4].status, "planned");
  assert.equal(rows[4].roadmapId, "R-4.1");
  assert.match(rows[4].description, /planned R-4\.1/);

  assert.equal(rows[5].kind, "item");
  assert.equal(rows[5].itemKind, "switches");
  assert.equal(rows[5].key, "-");
  assert.deepEqual(rows[5].activationSteps, []);
});

test("switch submenu lists every switch with its canonical steps", () => {
  const main = quickPickItems(MENU_MODEL);
  assert(!main.some((row) => row.kind === "item" && row.key === "-a"), "no switch row in main");

  const sub = switchQuickPickItems(MENU_MODEL);
  assert.equal(sub.length, 2);
  assert.equal(sub[0].kind, "separator");
  assert.equal(sub[0].label, "Arguments");
  assert.equal(sub[1].kind, "item");
  assert.equal(sub[1].key, "-a");
  assert.equal(sub[1].label, "-a  Stage all modified and deleted files");
  assert.match(sub[1].description, /--all/);
  assert.match(sub[1].description, /on/);
  assert.equal(sub[1].on, true);
  assert.deepEqual(sub[1].activationSteps, ["-", "a"]);
});

test("menus without switches have no switches entry or submenu rows", () => {
  const menu = {
    groups: [
      {
        title: "Create",
        items: [
          {
            kind: "action",
            key: "c",
            command: "commit.create",
            label: "Commit",
            status: { status: "implemented" },
          },
        ],
      },
    ],
  };
  assert(!quickPickItems(menu).some((row) => row.itemKind === "switches"));
  assert.deepEqual(switchQuickPickItems(menu), []);
  assert.deepEqual(switchQuickPickItems(undefined), []);
});

test("typed characters become canonical key steps", () => {
  assert.deepEqual(routeTyped("c"), ["c"]);
  assert.deepEqual(routeTyped("-a"), ["-", "a"]);
  assert.deepEqual(routeTyped("=A"), ["=", "A"]);
  assert.deepEqual(routeTyped("?"), ["?"]);
  assert.deepEqual(routeTyped(" "), ["Space"]);
  assert.deepEqual(routeTyped("+"), ["Plus"]);
  assert.deepEqual(routeTyped(undefined), []);
});

test("QuickPick rows preserve server activation steps for every canonical shape", () => {
  const cases = [
    ["-a", ["-", "a"]],
    ["=A", ["=", "A"]],
    ["g l", ["g", "l"]],
    ["ctrl+t", ["ctrl+t"]],
    ["Enter", ["Enter"]],
    ["G", ["G"]],
    ["Plus", ["Plus"]],
  ];
  for (const [key, activationSteps] of cases) {
    const item = {
      kind: "action",
      key,
      activationSteps,
      label: "Planned",
      status: { status: "planned", roadmapId: "R-4.1" },
    };
    const row = quickPickItems({ groups: [{ title: "Actions", items: [item] }] })[1];
    assert.equal(row.key, key);
    assert.equal(row.activationSteps, activationSteps, "no client parsing or conversion");
    assert.equal(row.status, "planned");
    assert.equal(row.roadmapId, "R-4.1");
  }
  assert.deepEqual(routeTyped("ctrl+t"), ["c", "t", "r", "l", "Plus", "t"]);
  assert.deepEqual(routeTyped("g l"), ["g", "Space", "l"]);
  assert.deepEqual(routeTyped("Enter"), ["E", "n", "t", "e", "r"]);
});

// lib/foldkeys.js ----------------------------------------------------------

test("generated and mirrored bindings require editor focus and exclude widgets", () => {
  const generated = require("../package.json").contributes.keybindings;
  const mirrored = mapFoldKeys([{ key: "ctrl+k ctrl+l", command: "editor.toggleFold" }]);
  for (const entry of [...generated, ...mirrored]) {
    const terms = entry.when.split(" && ");
    const required = [
      "editorTextFocus",
      "!quickInputVisible",
      "!suggestWidgetVisible",
      "!findWidgetVisible",
      "!renameInputVisible",
    ];
    // The global status-open shortcut works with no Magit view open.
    if (entry.command !== "magit.open") required.unshift("magit.active");
    for (const term of required) {
      assert(terms.includes(term), `${entry.key}: missing ${term}`);
    }
    // Test the focus gate independently of scope/profile/text-mode variants.
    const gate = (state) =>
      terms.every((term) => {
        if (
          term.startsWith("magit.scope") ||
          term.startsWith("magit.profile") ||
          term.includes("magit.textMode")
        )
          return true;
        return term.startsWith("!") ? !state[term.slice(1)] : !!state[term];
      });
    const status = { "magit.active": true, editorTextFocus: true };
    assert(gate(status));
    assert(!gate({ ...status, editorTextFocus: false }), "sidebar/terminal/input focus");
    for (const widget of [
      "quickInputVisible",
      "suggestWidgetVisible",
      "findWidgetVisible",
      "renameInputVisible",
    ]) {
      assert(!gate({ ...status, [widget]: true }), widget);
    }
  }
});

test("escape reaches Vim outside dismissable scopes", () => {
  const entries = require("../package.json").contributes.keybindings;
  const escapes = entries.filter(
    (entry) => entry.key === "escape" && entry.args?.command === "common.cancel",
  );
  // A focused Magit view in `scope`; no scope term means no scope is set.
  const applies = (entry, scope) => {
    const state = {
      "magit.active": true,
      editorTextFocus: true,
      "magit.scope": scope,
      "magit.textMode": false,
    };
    return entry.when.split(" && ").every((term) => {
      if (term.startsWith("magit.scope == ")) {
        return term.slice("magit.scope == ".length) === `'${scope}'`;
      }
      return term.startsWith("!") ? !state[term.slice(1)] : !!state[term];
    });
  };
  // Outside these scopes Escape must reach Vim mode and other extensions.
  for (const scope of ["status", "log", "process-log", undefined]) {
    const matches = escapes.filter((entry) => applies(entry, scope));
    assert.equal(matches.length, 0, `escape -> common.cancel in ${scope ?? "a scope-less view"}`);
  }
  // These scopes render dismissable content that `cancel` pops.
  for (const scope of ["menu", "select", "log.select", "rebase-todo"]) {
    const matches = escapes.filter((entry) => applies(entry, scope));
    assert.equal(matches.length, 1, `escape -> common.cancel in ${scope}`);
  }
});

test("canonical status Enter, fold and refresh bindings keep the focus gate", () => {
  const generated = require("../package.json").contributes.keybindings;
  // A shared binding is emitted once without a scope term; the rest stay scoped.
  const forStatus = (entry) =>
    !entry.when.includes("magit.scope ==") || entry.when.includes("magit.scope == 'status'");
  const required = [
    ["enter", "common.visit"],
    ["tab", "common.toggle-section"],
    ["g", "common.refresh"],
    ["f5", "common.refresh"],
  ];
  // Tab must yield to VS Code's Tab-focus accessibility mode like every native
  // Tab binding, or the fold entry competes with focus traversal.
  const extraTerms = { tab: ["!editorTabMovesFocus"] };
  for (const [key, command] of required) {
    const matches = generated.filter(
      (entry) =>
        entry.key === key && entry.args && entry.args.command === command && forStatus(entry),
    );
    assert.equal(matches.length, 1, `${key} -> ${command} for status`);
    const terms = matches[0].when.split(" && ");
    for (const term of [
      "magit.active",
      "editorTextFocus",
      "!quickInputVisible",
      "!suggestWidgetVisible",
      "!findWidgetVisible",
      "!renameInputVisible",
      "!magit.textMode",
      ...(extraTerms[key] || []),
    ]) {
      assert(terms.includes(term), `${key}: missing ${term}`);
    }
  }
});

test("profile context keeps z off open.stash under the Vim profile", () => {
  const entries = require("../package.json").contributes.keybindings;
  // A focused status view in each profile; the profile term is the context key
  // the extension sets at activation.
  const matches = (entry, profile) => {
    const state = {
      "magit.active": true,
      editorTextFocus: true,
      "magit.scope": "status",
      "magit.textMode": false,
      "magit.profile": profile,
    };
    return entry.when.split(" && ").every((term) => {
      if (term.startsWith("magit.scope == ")) {
        return term.slice("magit.scope == ".length) === "'status'";
      }
      if (term.startsWith("magit.profile == ")) {
        return term.slice("magit.profile == ".length) === `'${profile}'`;
      }
      return term.startsWith("!") ? !state[term.slice(1)] : !!state[term];
    });
  };
  const stash = (key, profile) =>
    entries.some(
      (entry) =>
        entry.key === key && entry.args?.command === "open.stash" && matches(entry, profile),
    );
  // Vim uses `z` as a fold prefix, so only `Z` opens the stash menu.
  assert.equal(stash("z", "vim"), false, "vim z must stay a fold prefix");
  assert.equal(stash("shift+z", "vim"), true, "vim Z opens the stash menu");
  // Standard keeps its canonical `z` binding and has no bare `Z` successor.
  assert.equal(stash("z", "standard"), true, "standard z opens the stash menu");
  assert.equal(stash("shift+z", "standard"), false, "standard binds no shift+z");
});

test("contributed keybindings merge the standard and vim server manifests", () => {
  const expected = mergeProfiles([
    {
      profile: "standard",
      entries: require("../../../tests/snapshots/keybindings-standard.json"),
    },
    {
      profile: "vim",
      entries: require("../../../tests/snapshots/keybindings-vim.json"),
    },
  ]);
  const contributed = require("../package.json").contributes.keybindings;
  const generated = contributed.filter((entry) => entry.command === "magit.invoke");
  assert.deepEqual(generated, expected, "committed bindings drift from the profile manifests");
  assert.equal(contributed.at(-1).command, "magit.open", "status-open shortcut stays last");
  assert.equal(
    contributed.length,
    expected.length + 1,
    "only the client-owned status-open shortcut is composed",
  );
});

test("generated bindings compact common keys and avoid denied workbench shortcuts", () => {
  const entries = require("../package.json").contributes.keybindings;
  for (const key of ["ctrl+p", "ctrl+shift+p", "ctrl+w", "ctrl+tab", "f1", "alt+tab"]) {
    assert.equal(
      entries.filter((entry) => entry.key === key).length,
      0,
      `${key} must not shadow a workbench command`,
    );
  }
  const common = entries.filter((entry) => !entry.when.includes("magit.scope =="));
  assert(common.length > 0, "no binding is shared by every scope");
  for (const entry of common) {
    assert.equal(
      entries.filter(
        (candidate) =>
          candidate.key === entry.key && candidate.args?.command === entry.args?.command,
      ).length,
      1,
      `${entry.key} -> ${entry.args?.command} is emitted only once`,
    );
    const terms = entry.when.split(" && ");
    // Every shared entry still excludes widget focus and, except the toggle,
    // text mode; only the scope term is dropped. The global status-open
    // shortcut also drops the `magit.active` term.
    const required = [
      "editorTextFocus",
      "!quickInputVisible",
      "!suggestWidgetVisible",
      "!findWidgetVisible",
      "!renameInputVisible",
    ];
    if (entry.command !== "magit.open") required.unshift("magit.active");
    for (const term of required) {
      assert(terms.includes(term), `${entry.key}: missing ${term}`);
    }
  }
  const toggle = entries.filter((entry) => entry.args?.command === "common.toggle-text-mode");
  assert.equal(toggle.length, 1, "the text-mode toggle is emitted once");
  assert(
    !toggle[0].when.includes("magit.scope ==") && !toggle[0].when.includes("magit.textMode"),
    "the toggle is active in both text modes and every scope",
  );
});

test("semantic-token types map to theme scopes", () => {
  const contributions = require("../package.json").contributes;
  const roles = require("../../../src/semantic_roles.json");
  const scopes = contributions.semanticTokenScopes.find((entry) => entry.language === "magit");
  assert(scopes, "package.json contributes no magit semanticTokenScopes");
  assert.deepEqual(
    contributions.semanticTokenTypes.map((entry) => entry.id),
    roles.map((role) => role.name),
  );
  for (const role of roles) {
    assert(
      Array.isArray(scopes.scopes[role.name]) && scopes.scopes[role.name].length > 0,
      role.name,
    );
    assert.deepEqual(scopes.scopes[role.name], [role.scope]);
  }
  assert.equal(
    contributions.configurationDefaults["[magit]"]["editor.semanticHighlighting.enabled"],
    true,
    "semantic highlighting is not enabled for the magit language",
  );
});

test("semantic adapter preserves canonical legend and token response", async () => {
  const { register } = require("../lib/semantic");
  vscode.__test.reset();
  const tokenTypes = require("../../../src/semantic_roles.json").map((role) => role.name);
  const data = [1, 2, 3, 4, 5];
  const client = {
    initializeResult: {
      capabilities: {
        semanticTokensProvider: {
          legend: { tokenTypes, tokenModifiers: ["planned", "staged"] },
        },
      },
    },
    async sendRequest() {
      return { data, resultId: "r1" };
    },
  };
  const subscriptions = [];
  register(vscode, client, () => ({ descriptor: { uri: "magit://view" } }), subscriptions);
  const { legend, provider } = require("./fake/vscode").__test.semanticProviders.at(-1);
  assert.deepEqual(legend.tokenTypes, tokenTypes);
  assert.deepEqual(legend.tokenModifiers, ["planned", "staged"]);
  const result = await provider.provideDocumentSemanticTokens({ uri: "magit://view" });
  assert.deepEqual([...result.data], data);
  assert.equal(result.resultId, "r1");
  assert.equal(subscriptions.length, 2);
  for (const subscription of subscriptions) subscription.dispose?.();
});

test("one generic dispatcher carries every contributed action binding", () => {
  const contributions = require("../package.json").contributes;
  const clientCommands = contributions.commands.map((entry) => entry.command).sort();
  assert.deepEqual(clientCommands, [
    "magit.cancelEdit",
    "magit.closeEdit",
    "magit.confirmEdit",
    "magit.installServer",
    "magit.invoke",
    "magit.key",
    "magit.mirrorFoldShortcuts",
    "magit.open",
    "magit.openConfig",
    "magit.serverInfo",
  ]);
  // No contributed VSCode command may be named after a server action; every
  // action binding goes through `magit.invoke` with a canonical server ID.
  for (const perAction of [
    "magit.refresh",
    "magit.toggle-fold",
    "magit.show-section",
    "magit.hide-section",
    "magit.stage",
  ]) {
    assert(!clientCommands.includes(perAction), perAction);
  }
  assert.equal(contributions.keybindings.length > 100, true);
  for (const binding of contributions.keybindings) {
    if (binding.command === "magit.open") {
      // The status-open shortcut is a client command, not a server action.
      assert.equal(binding.key, "alt+x g");
      continue;
    }
    assert.equal(binding.command, "magit.invoke", binding.key);
    assert.equal(typeof binding.args?.command, "string", binding.key);
    assert.match(binding.args.command, /^[a-z][a-z0-9-]*\.[a-z][a-z0-9-]*$/);
    assert(!clientCommands.includes(binding.args.command), binding.key);
  }
});

test("managed draft effects accept only the exact full-sync announcement", () => {
  const effect = {
    type: "editDocument",
    mode: "realFile",
    runId: "run-1",
    uri: "file:///repo/.git/COMMIT_EDITMSG",
    version: 1,
    text: "exact\r\n",
    kind: "commit-message",
  };
  assert(isEditEffect(effect));
  for (const invalid of [
    { ...effect, path: "/tmp/message" },
    { ...effect, mode: "unsupported" },
    { ...effect, uri: "magit-commit://other/message" },
    { ...effect, version: 2 },
    { ...effect, requestId: 4 },
  ])
    assert(!isEditEffect(invalid));
  assert.equal(editingContext(effect)["magit.active"], false, "native typing is not a view keymap");
  assert.equal(draftAction("common.quit"), "close");
  assert.equal(draftAction("commit-message.history-prev"), undefined);
  assert.equal(draftAction("commit-message.history-next"), undefined);
});

const KEYBINDINGS_JSONC = `[
  // Fold the region under the cursor.
  { "key": "ctrl+shift+[", "command": "editor.fold" },
  /* Unfold it again. */
  { "key": "ctrl+shift+]", "command": "editor.unfold", "when": "editorTextFocus" },
  { "key": "ctrl+k ctrl+l", "command": "editor.toggleFold" },
  { "key": "ctrl+k ctrl+0", "command": "editor.foldAll" },
  { "key": "ctrl+shift+p", "command": "workbench.action.showCommands" },
  {
    "key": "ctrl+shift+[",
    "command": "editor.foldRecursively",
    "mac": "cmd+alt+[",
    "args": { "note": "https://example.com // not a comment" }
  },
]`;

test("JSONC comments and trailing commas are stripped", () => {
  const parsed = parseJsonc(KEYBINDINGS_JSONC);
  assert.equal(parsed.length, 6);
  assert.equal(parsed[5].command, "editor.foldRecursively");
});

test("JSONC parser preserves comment-like escaped strings and rejects malformed input", () => {
  const parsed = parseJsonc(
    '[{"key":"x\\\"//text","command":"editor.fold","note":"/* text */",},]',
  );
  assert.equal(parsed[0].key, 'x"//text');
  assert.throws(() => parseJsonc('[{"command":]'), /Invalid JSONC.*line/);
});

test("native fold shortcuts map to magit.invoke entries", () => {
  const entries = mapFoldKeys(KEYBINDINGS_JSONC);
  assert.equal(entries.length, 5);

  assert.deepEqual(entries[0], {
    key: "ctrl+shift+[",
    command: "magit.invoke",
    args: { command: "common.hide-section" },
    when: "magit.active && !magit.textMode && editorTextFocus && !quickInputVisible && !suggestWidgetVisible && !findWidgetVisible && !renameInputVisible",
  });
  assert.equal(entries[1].args.command, "common.show-section");
  assert.equal(entries[2].args.command, "common.toggle-section");
  assert.equal(entries[3].args.command, "common.hide-all");

  // The workbench command is not a fold shortcut: order skips it.
  assert.equal(entries[4].key, "ctrl+shift+[");
  assert.deepEqual(entries[4].args, {
    command: "common.hide-section",
    args: { recursive: true },
  });
  assert.equal(entries[4].mac, "cmd+alt+[");
});

test("mirrored Tab fold shortcuts carry the Tab-focus-mode guard", () => {
  const [tab] = mapFoldKeys([{ key: "tab", command: "editor.toggleFold" }]);
  assert.equal(tab.args.command, "common.toggle-section");
  const terms = tab.when.split(" && ");
  for (const term of [
    "magit.active",
    "editorTextFocus",
    "!magit.textMode",
    "!editorTabMovesFocus",
  ]) {
    assert(terms.includes(term), `tab: missing ${term}`);
  }
  // Only Tab-key entries need the guard; other folded keys keep the base gate.
  const [chord] = mapFoldKeys([{ key: "ctrl+k ctrl+l", command: "editor.toggleFold" }]);
  assert(!chord.when.includes("!editorTabMovesFocus"));
});

test("fold levels become detail changes", () => {
  const entries = mapFoldKeys([{ key: "ctrl+k ctrl+1", command: "editor.foldLevel1" }]);
  assert.equal(entries.length, 1);
  assert.equal(entries[0].args.command, "common.less-detail");
});

test("mirrored fold shortcuts keep a user when clause under the magit guard", () => {
  const base =
    "magit.active && !magit.textMode && editorTextFocus && !quickInputVisible && !suggestWidgetVisible && !findWidgetVisible && !renameInputVisible";
  const entries = mapFoldKeys([
    { key: "ctrl+k ctrl+l", command: "editor.toggleFold", when: "vim.mode == 'Normal'" },
    { key: "ctrl+k ctrl+j", command: "editor.unfold", when: "editorLangId == 'rust'" },
    { key: "ctrl+k ctrl+k", command: "editor.fold" },
  ]);

  // A non-filetype clause (Vim normal mode) survives and stays magit-scoped.
  const vimTerms = entries[0].when.split(" && ");
  assert(vimTerms.includes("magit.active"));
  assert(vimTerms.includes("vim.mode == 'Normal'"));

  // A filetype clause cannot hold in a magit view, so only it is dropped.
  assert(!entries[1].when.includes("editorLangId"));
  assert(entries[1].when.split(" && ").includes("magit.active"));

  // An entry without `when` keeps the existing base guard verbatim.
  assert.equal(entries[2].when, base);
});

test("keybindings path resolves from the profile User directory with a configured override", () => {
  const storagePath = path.join("/home/u/.config/Code/User/globalStorage", "publisher.magit-lsp");
  // The profile anchor is `<userData>/User/globalStorage/<extension-id>`.
  assert.equal(
    resolveKeybindingsPath({ storagePath, platform: "linux", env: {}, home: "/home/u" }),
    path.join("/home/u/.config/Code/User", "keybindings.json"),
  );
  // A configured path still wins, even with a profile anchor available.
  assert.equal(
    resolveKeybindingsPath({
      configured: "/tmp/keys.json",
      storagePath,
      platform: "linux",
      env: {},
      home: "/home/u",
    }),
    "/tmp/keys.json",
  );
  // Without a profile anchor the existing platform defaults remain the fallback.
  assert.equal(
    resolveKeybindingsPath({ platform: "darwin", env: {}, home: "/Users/u" }),
    path.join("/Users/u", "Library", "Application Support", "Code", "User", "keybindings.json"),
  );
  assert.equal(
    resolveKeybindingsPath({
      platform: "linux",
      env: { XDG_CONFIG_HOME: "/xdg" },
      home: "/home/u",
    }),
    path.join("/xdg", "Code", "User", "keybindings.json"),
  );
  assert.equal(
    resolveKeybindingsPath({ platform: "win32", env: { APPDATA: "/roaming" }, home: "/home/u" }),
    path.join("/roaming", "Code", "User", "keybindings.json"),
  );
});

// lib/prompt.js ------------------------------------------------------------

test("shared prompt vectors preserve protocol answer semantics", () => {
  for (const vector of promptVectors) {
    const params = vector.params;
    let answer;
    if (params.kind === "confirm") {
      const items = promptItems(params);
      if (vector.focus) {
        assert.deepEqual(
          items.map((item) => item.label),
          vector.focus,
          vector.name,
        );
      }
      answer = answerPrompt(params, vector.response === null ? undefined : { id: vector.response });
    } else if (params.kind === "text") {
      answer = answerPrompt(params, vector.response);
    } else if (params.kind === "choice") {
      answer =
        vector.response === "__custom__"
          ? customChoice(vector.customResponse)
          : answerPrompt(params, vector.response === null ? undefined : { id: vector.response });
    } else {
      answer =
        vector.response === null
          ? { cancelled: true }
          : answerPrompt(
              params,
              vector.response.map((id) => ({ id })),
            );
    }
    assert.deepEqual(answer, vector.answer, vector.name);
  }
});

// lib/pick.js --------------------------------------------------------------

test("shared pick vectors answer view/pickRespond exactly", () => {
  for (const vector of pickVectors) {
    const params = vector.params;
    const items = pickItems(params);
    assert.deepEqual(
      items.map((item) => item.label),
      params.items.map((item) => item.label),
      vector.name,
    );
    if (vector.response === null) {
      assert.deepEqual(answerPick(params, undefined), vector.expected, vector.name);
      continue;
    }
    let picked = items[vector.response - 1];
    if (params.multi) {
      picked = [picked];
    }
    assert.deepEqual(answerPick(params, picked), vector.expected, vector.name);
  }
});

test("pick items carry preselection, description and detail", () => {
  const params = {
    items: [
      { id: "a", label: "A", description: "first", detail: "detail a" },
      { id: "b", label: "B" },
    ],
    preselection: ["b"],
  };
  assert.deepEqual(pickItems(params), [
    { kind: "item", id: "a", label: "A", description: "first", detail: "detail a", picked: false },
    { kind: "item", id: "b", label: "B", description: undefined, detail: undefined, picked: true },
  ]);
});

test("grouped pick items map to separators and members in server order", () => {
  const params = {
    pickId: "pick-grouped",
    prompt: "Select a revision",
    items: [
      { id: "main", label: "main", group: "heads" },
      { id: "feature", label: "feature", group: "heads" },
      { id: "v1.0", label: "v1.0", group: "tags" },
      { id: "origin/main", label: "origin/main", group: "remotes" },
    ],
    preselection: ["feature"],
  };
  const rows = pickRows(params);
  assert.deepEqual(
    rows.map((row) => (row.kind === "separator" ? `# ${row.label}` : row.label)),
    ["# heads", "main", "feature", "# tags", "v1.0", "# remotes", "origin/main"],
  );
  assert.deepEqual(rows[2], {
    kind: "item",
    id: "feature",
    label: "feature",
    description: undefined,
    detail: undefined,
    picked: true,
  });
  assert.deepEqual(answerPick(params, rows[2]), { cancelled: false, selected: ["feature"] });
  assert.deepEqual(answerPick(params, rows[0]), { cancelled: true, selected: [] });
});

test("cancelling a pick answers an empty selection", () => {
  assert.deepEqual(answerPick({}, undefined), { cancelled: true, selected: [] });
  assert.deepEqual(answerPick({}, null), { cancelled: true, selected: [] });
});

test("a multi pick maps every picked row to its id", () => {
  assert.deepEqual(answerPick({ multi: true }, [{ id: "a" }, { id: "c" }]), {
    cancelled: false,
    selected: ["a", "c"],
  });
});

// summary ------------------------------------------------------------------

test("shared advertisement vectors drive the VSCode protocol admission validator", () => {
  for (const vector of advertisementVectors) {
    const diagnostic = protocolError(vector.result, vector.required);
    if (vector.accepted) {
      assert.equal(diagnostic, undefined, `${vector.name}: accepted advertisement is silent`);
      continue;
    }
    assert.equal(typeof diagnostic, "string", `${vector.name}: rejected advertisement is reported`);
    for (const fragment of vector.errorContains) {
      assert.equal(
        diagnostic.includes(fragment),
        true,
        `${vector.name}: diagnostic names ${JSON.stringify(fragment)}: ${diagnostic}`,
      );
    }
  }
});

test("startup version warnings distinguish matching, mismatched and missing metadata", () => {
  assert.equal(warning("1.2.3", "1.2.3", "/bin/magit-lsp"), undefined);
  assert.match(warning("1.2.3", "2.0.0", "/bin/magit-lsp"), /1\.2\.3.*2\.0\.0.*\/bin\/magit-lsp/);
  assert.match(warning("1.2.3", undefined, "/bin/magit-lsp"), /1\.2\.3.*unknown.*\/bin\/magit-lsp/);
});

test("PATH command resolution selects executable and preserves unresolved command", () => {
  const path = require("node:path");
  const executable = path.basename(process.execPath);
  assert.equal(
    resolveCommand(executable, { PATH: path.dirname(process.execPath) }),
    process.execPath,
  );
  assert.equal(resolveCommand("missing-tool", { PATH: "" }), "missing-tool");
});

test("Unix PATH resolution skips non-executables and returns absolute paths", () => {
  const fs = require("node:fs");
  const os = require("node:os");
  const path = require("node:path");
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "magit-version-"));
  try {
    const first = path.join(root, "first");
    const second = path.join(root, "second");
    fs.mkdirSync(first);
    fs.mkdirSync(second);
    fs.writeFileSync(path.join(first, "tool"), "");
    fs.writeFileSync(path.join(second, "tool"), "");
    fs.chmodSync(path.join(first, "tool"), 0o010);
    fs.chmodSync(path.join(second, "tool"), 0o755);
    assert.equal(
      resolveCommand("tool", { PATH: `${first}:${second}` }, "linux"),
      path.join(second, "tool"),
    );
    assert.equal(
      resolveCommand("tool", { PATH: path.relative(process.cwd(), second) }, "linux"),
      path.join(second, "tool"),
    );
    assert.equal(
      resolveCommand(path.join(first, "tool"), { PATH: "" }, "linux"),
      path.join(first, "tool"),
    );
    assert.equal(resolveCommand("unknown", { PATH: "" }, "linux"), "unknown");
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("Windows PATH resolution does not duplicate an existing PATHEXT suffix", () => {
  const fs = require("node:fs");
  const os = require("node:os");
  const path = require("node:path");
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "magit-version-win-"));
  try {
    fs.writeFileSync(path.join(root, "node.exe"), "");
    assert.equal(
      resolveCommand("node.EXE", { PATH: root, PATHEXT: ".EXE;.CMD" }, "win32"),
      path.join(root, "node.exe"),
    );
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("seeded-server process matcher follows symlinks and truncated ps lines", () => {
  const fs = require("node:fs");
  const os = require("node:os");
  const path = require("node:path");
  const match = require("./e2e/ps-match");
  const root = fs.mkdtempSync(path.join(os.tmpdir(), "magit-ps-match-"));
  try {
    const real = path.join(root, "magit-lsp");
    fs.writeFileSync(real, "#!/bin/sh\nexit 0\n");
    const link = path.join(root, "cache-link-magit-lsp");
    fs.symlinkSync(real, link);
    assert.equal(match.matchesExpected(link, real), true, "symlinked cache path matches");
    assert.equal(
      match.matchesExpected(`${real} --parent-pid 123`, real),
      true,
      "argv keeps the match",
    );
    assert.equal(match.matchesExpected("/other/magit-lsp", real), false, "other path stays zero");
    assert.equal(match.matchesExpected("", real), false, "empty line stays zero");
    const listing = match.listingOf(`  100 ${link}\n  101 /other/magit-lsp\n`);
    assert.equal(
      listing.filter((line) => match.matchesExpected(match.commandOf(line), real)).length,
      1,
      "exactly one symlinked line matches",
    );
    const failure = match.formatFailure(real, listing);
    assert.match(failure, new RegExp(real.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")));
    assert.match(failure, /ps listing:/);
  } finally {
    fs.rmSync(root, { recursive: true, force: true });
  }
});

test("executable VSCode e2e paths enforce no-vision policy", noVisionPolicy);

if (failures.length > 0) {
  for (const failure of failures) {
    console.error(`FAIL: ${failure.name}`);
    console.error(failure.error && failure.error.stack ? failure.error.stack : failure.error);
  }
  console.error(`\n${failures.length} failed, ${passed} passed`);
  process.exit(1);
}

const asyncStarted = Date.now();
require("./open.test")()
  .then(async () => {
    let observations = 0;
    const drained = await waitForOwnedProcesses(
      () => {
        observations += 1;
        return observations < 3 ? [3887] : [];
      },
      20,
      1,
    );
    assert.deepEqual(drained, []);
    assert.equal(observations, 3, "cleanup observes the post-kill process exit");
    const survivors = await waitForOwnedProcesses(() => [3887], 3, 1);
    assert.deepEqual(survivors, [3887], "a process that survives the deadline remains a failure");
    await require("./open.test").menuDocumentMode();
    await require("./open.test").protocolAdmission();
    await require("./open.test").serverStartup();
    await require("./open.test").serverCommands();
    timings.push(["open.test suite (async)", Date.now() - asyncStarted]);
    const downloadStarted = Date.now();
    passed += await require("./server-download.test")();
    timings.push(["server-download suite (async)", Date.now() - downloadStarted]);
    console.log(`ok ${passed} tests`);
    reportTimings();
  })
  .catch((error) => {
    console.error(error && error.stack ? error.stack : error);
    process.exitCode = 1;
  });
