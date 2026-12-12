"use strict";

/** Convert a suite outcome into text-safe launcher result data. */
function suiteResult(error) {
  return error
    ? {
        status: 1,
        error: { message: String(error.message || error), stack: String(error.stack || "") },
      }
    : { status: 0, error: null };
}

/** Format a launcher failure with its original exception details. */
function failureText(result) {
  if (!result.error) return "";
  return `${result.error.message}\n${result.error.stack}`;
}

/** Wait briefly for killed editor-owned processes to disappear from process listings. */
async function waitForOwnedProcesses(listOwnedPids, timeoutMs = 2000, pollMs = 50) {
  const deadline = Date.now() + timeoutMs;
  let pids = listOwnedPids();
  while (pids.length > 0 && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, pollMs));
    pids = listOwnedPids();
  }
  return pids;
}

module.exports = { suiteResult, failureText, waitForOwnedProcesses };
