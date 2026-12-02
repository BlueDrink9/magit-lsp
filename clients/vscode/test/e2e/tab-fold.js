"use strict";

const assert = require("node:assert/strict");

/**
 * Press physical Tab on a focused status section and record what the isolated
 * editor host actually did.
 *
 * The first press runs with VS Code's Tab-focus mode seeded on
 * (`editor.action.toggleTabFocusMode`, the Ctrl+M command). That is the
 * condition the guarded manifest entry addresses: native Tab bindings carry
 * `!editorTabMovesFocus`, so magit's Tab fold entry must yield the key and
 * dispatch nothing. Without that guard the contributed entry claims Tab, folds
 * the section and sends `common.toggle-section`, which this run records and
 * rejects.
 *
 * The seed is then cleared and the same key pressed twice on a status section:
 * each press must dispatch exactly one `view/invoke common.toggle-section`, the
 * section text must change and then return to its original text. A programmatic
 * invoke is never substituted for the physical key.
 *
 * @param {object} context
 * @returns {Promise<object>} recorded probe evidence
 */
async function runTabProbe({
  vscode,
  fs,
  editor,
  requests,
  evidence,
  checkpoint,
  startKeyProbe,
  stopKeyProbe,
  key,
  focusStatus,
  settle,
  waitFor,
  contributed,
}) {
  const binding = contributed.keybindings.find(
    (candidate) =>
      candidate.key === "tab" &&
      candidate.args?.command === "common.toggle-section" &&
      candidate.when.includes("magit.active"),
  );
  const toggleRequests = (start) =>
    requests
      .slice(start)
      .filter(
        (request) =>
          request.method === "view/invoke" && request.params.command === "common.toggle-section",
      );
  const keyTraffic = (start) =>
    requests
      .slice(start)
      .filter((request) => request.method === "view/key")
      .map((request) => request.params);
  const sectionLine = () => {
    const lines = editor.document.getText().split("\n");
    const index = lines.findIndex((line) => /^Unstaged changes \(\d+\)$/.test(line));
    assert.notEqual(index, -1, "status text has no Unstaged changes section to fold");
    return { index, line: lines[index] };
  };

  /**
   * Focus, select the status section, press physical Tab once and record it.
   *
   * @param {string} label
   */
  const pressTab = async (label) => {
    await focusStatus();
    const section = sectionLine();
    editor.selection = new vscode.Selection(section.index, 0, section.index, 0);
    editor.revealRange(new vscode.Range(section.index, 0, section.index, 0));
    await settle(150);
    const textBefore = editor.document.getText();
    const before = requests.length;
    await startKeyProbe();
    await key("Tab");
    // Let key resolution finish before reading the probe; the render is still
    // awaited through `waitFor`, never through this pause.
    await settle(600);
    const events = stopKeyProbe();
    const toggles = toggleRequests(before);
    return {
      label,
      section: section.line,
      textBefore,
      textAfter: editor.document.getText(),
      toggles: toggles.length,
      toggleRequests: toggles.map((request) => request.params),
      keyTraffic: keyTraffic(before),
      keydownsReachingRenderer: events,
      checkpoint: checkpoint(`tab-fold-${label}.json`),
    };
  };

  const toggleTabFocusMode = async () => {
    await vscode.commands.executeCommand("editor.action.toggleTabFocusMode");
    // The command flips a workbench singleton that feeds the
    // `editorTabMovesFocus` context key; give that update a bounded moment.
    await settle(500);
  };

  let note = "";
  let seeded;
  let fold;
  let unfold;
  let foldedText;
  let reopenedText;
  try {
    await settle(300);
    // Seed the part-1 condition: in Tab-focus mode VS Code reserves Tab for
    // focus traversal, so the guarded entry must yield it.
    await toggleTabFocusMode();
    seeded = await pressTab("tab-focus-mode-on");
    // Clear the seed; the same physical key must then reach the server tree.
    await toggleTabFocusMode();
    fold = await pressTab("fold");
    await waitFor(
      () => editor.document.getText() !== fold.textBefore,
      "physical Tab folding the status section",
    );
    foldedText = editor.document.getText();
    const foldedCheckpoint = checkpoint("tab-fold-section-folded.json");
    unfold = await pressTab("unfold");
    await waitFor(
      () => editor.document.getText() === fold.textBefore,
      "physical Tab unfolding the status section",
    );
    reopenedText = editor.document.getText();
    fold.foldedText = foldedText;
    fold.foldedCheckpoint = foldedCheckpoint;
    unfold.reopenedText = reopenedText;
  } catch (error) {
    note = `Tab fold probe stopped: ${error && error.message}`;
  }

  const guardTerm = Boolean(binding && binding.when.includes("!editorTabMovesFocus"));
  const seededYielded = Boolean(
    seeded && seeded.toggles === 0 && seeded.textAfter === seeded.textBefore,
  );
  const twoToggles = Boolean(fold && unfold && fold.toggles === 1 && unfold.toggles === 1);
  const textRoundTrip = Boolean(
    fold &&
    foldedText !== undefined &&
    foldedText !== fold.textBefore &&
    reopenedText === fold.textBefore,
  );
  const passed =
    !note && Boolean(binding) && guardTerm && seededYielded && twoToggles && textRoundTrip;
  const summary = {
    status: passed ? "pass" : "fail",
    editorVersion: vscode.version,
    extensionVersion: require("../../package.json").version,
    binding,
    guardTerm,
    seeded: {
      setting: "editorTabMovesFocus (editor.action.toggleTabFocusMode)",
      attempt: seeded,
      yielded: seededYielded,
    },
    fold,
    unfold,
    twoToggles,
    textRoundTrip,
    note,
    checkpoints: [
      "tab-fold-tab-focus-mode-on.json",
      "tab-fold-fold.json",
      "tab-fold-section-folded.json",
      "tab-fold-unfold.json",
    ],
    evidencePath: `${evidence}/tab-fold-evidence.json`,
  };
  fs.writeFileSync(summary.evidencePath, JSON.stringify(summary, null, 2));

  assert.equal(note, "", `Tab fold probe did not complete: ${note}`);
  assert(binding, "the loaded manifest contributes no tab -> common.toggle-section binding");
  assert(
    guardTerm,
    `the contributed tab fold binding does not yield Tab focus mode: ${binding.when}`,
  );
  assert(
    seededYielded,
    "physical Tab in seeded Tab-focus mode dispatched or changed the section: " +
      JSON.stringify({
        toggles: seeded && seeded.toggles,
        toggleRequests: seeded && seeded.toggleRequests,
        textChanged: Boolean(seeded && seeded.textAfter !== seeded.textBefore),
        keydowns: seeded && seeded.keydownsReachingRenderer,
      }) +
      `; see ${summary.evidencePath}`,
  );
  assert(
    twoToggles,
    "two physical Tab presses did not dispatch exactly two common.toggle-section invokes: " +
      JSON.stringify({ fold: fold && fold.toggles, unfold: unfold && unfold.toggles }) +
      `; see ${summary.evidencePath}`,
  );
  assert(
    textRoundTrip,
    "two physical Tab presses did not fold then unfold the status section" +
      `; see ${summary.evidencePath}`,
  );
  console.log(`PASS native Tab fold/unfold and Tab-focus-mode yield: ${summary.evidencePath}`);
  return summary;
}

module.exports = { runTabProbe };
