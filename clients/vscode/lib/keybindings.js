"use strict";

/**
 * The VSCode context key the extension sets to the selected keymap profile.
 *
 * Generated bindings that only one profile owns are gated on this term, so the
 * static contribution cannot fire another profile's key while the server
 * resolves the selected profile separately.
 */
const PROFILE_CONTEXT = "magit.profile";

/**
 * Append a profile gate to one generated binding's `when` clause.
 *
 * @param {object} entry a generated `contributes.keybindings` entry
 * @param {string} profile the profile that owns the binding
 * @returns {object} a copy active only while `magit.profile` equals `profile`
 */
function withProfile(entry, profile) {
  return { ...entry, when: `${entry.when} && ${PROFILE_CONTEXT} == '${profile}'` };
}

/**
 * Merge per-profile binding lists into one `contributes.keybindings` array.
 *
 * A binding every profile carries unchanged is emitted once without a profile
 * term. A binding only one profile carries, or that another profile binds to a
 * different command, is emitted with that profile's gate. Entries keep profile
 * order and each profile's manifest order, so the standard list leads.
 *
 * @param {{profile: string, entries: object[]}[]} profiles generated per-profile lists, in profile order
 * @returns {object[]} the merged keybindings
 */
function mergeProfiles(profiles) {
  /** @type {Map<string, Set<string>>} entry identity -> owning profiles */
  const owners = new Map();
  for (const { profile, entries } of profiles) {
    for (const entry of entries) {
      const id = JSON.stringify(entry);
      const profilesForEntry = owners.get(id) || new Set();
      profilesForEntry.add(profile);
      owners.set(id, profilesForEntry);
    }
  }
  /** @type {Set<string>} */
  const emitted = new Set();
  /** @type {object[]} */
  const merged = [];
  for (const { profile, entries } of profiles) {
    for (const entry of entries) {
      const id = JSON.stringify(entry);
      if (emitted.has(id)) continue;
      emitted.add(id);
      merged.push(owners.get(id).size === 1 ? withProfile(entry, profile) : entry);
    }
  }
  return merged;
}

module.exports = { mergeProfiles };
