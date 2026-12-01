"use strict";

const fs = require("node:fs");
const path = require("node:path");

/**
 * Extract the command portion of one `ps -ww -eo pid=,args=` line.
 *
 * @param {string} line one raw ps output line
 * @returns {string} command portion without the leading pid
 */
function commandOf(line) {
  return line.trim().split(/\s+/).slice(1).join(" ");
}

/**
 * Resolve a path to its canonical form, falling back to the input.
 *
 * @param {string} file path to canonicalize
 * @returns {string} real path or the input when it cannot be resolved
 */
function canonical(file) {
  try {
    return fs.realpathSync(file);
  } catch {
    return file;
  }
}

/**
 * Report whether two paths name the same file by device and inode.
 *
 * @param {string} first one executable path
 * @param {string} second another executable path
 * @returns {boolean} true when both stat to the same file
 */
function sameFile(first, second) {
  try {
    const left = fs.statSync(first);
    const right = fs.statSync(second);
    return left.dev === right.dev && left.ino === right.ino;
  } catch {
    return false;
  }
}

/**
 * Report whether one ps command line names the expected server executable.
 *
 * The match stays exact: the command equals the expected path, equals it plus
 * appended arguments, or names the same file through a symlink or a truncated
 * `ps` line that keeps the executable prefix intact.
 *
 * @param {string} command command portion of one ps line
 * @param {string} expected expected executable path
 * @returns {boolean} true when the line names the expected executable
 */
function matchesExpected(command, expected) {
  if (!command || !expected) return false;
  if (command === expected || command.startsWith(`${expected} `)) return true;
  const argv = command.split(/\s+/)[0];
  if (!argv) return false;
  if (canonical(argv) === canonical(expected)) return true;
  return path.basename(argv) === path.basename(expected) && sameFile(argv, expected);
}

/**
 * Split raw `ps -ww -eo pid=,args=` output into trimmed non-empty lines.
 *
 * @param {string} output raw ps stdout
 * @returns {string[]} trimmed non-empty lines
 */
function listingOf(output) {
  return String(output)
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);
}

/**
 * Poll `list` until exactly one seeded-server line appears or time runs out.
 *
 * The caller keeps the exact-count assertions; this only refreshes the
 * snapshot so a slow exec does not read as a missing server.
 *
 * @param {object} options poll options
 * @param {() => string[]} options.list snapshot the current ps listing lines
 * @param {string} options.expected expected executable path
 * @param {number} [options.timeout] poll deadline in milliseconds
 * @param {number} [options.interval] delay between snapshots in milliseconds
 * @returns {Promise<{listing: string[], launched: string[]}>} latest listing and matches
 */
async function pollServerProcesses({ list, expected, timeout = 5000, interval = 100 }) {
  const deadline = Date.now() + timeout;
  let listing = list();
  let launched = listing.filter((line) => matchesExpected(commandOf(line), expected));
  while (launched.length !== 1 && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, interval));
    listing = list();
    launched = listing.filter((line) => matchesExpected(commandOf(line), expected));
  }
  return { listing, launched };
}

/**
 * Format a readable failure dump naming the expected path and the listing.
 *
 * @param {string} expected expected executable path
 * @param {string[]} listing latest ps listing lines
 * @returns {string} dump written to failure output
 */
function formatFailure(expected, listing) {
  return `expected server executable: ${expected}\nps listing:\n${listing.join("\n")}`;
}

module.exports = {
  commandOf,
  canonical,
  sameFile,
  matchesExpected,
  listingOf,
  pollServerProcesses,
  formatFailure,
};
