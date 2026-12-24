// Errors as VS Code notifications (the owner's choice: not in the views).
//
// `notifier(show, timers)` makes `error(key, message)` and
// `settled(key)`: a message is shown once per key until it changes, or the
// key settles (`settled`: it went right again, so the same error may be
// shown anew). `later(key, message, ms)` shows it only if it's still
// wrong after `ms` (a scene's text while it's being typed is wrong at
// almost every keystroke): `settled` before then and nothing is shown.
"use strict";

/**
 * @param {(message: string) => void} show
 * @param {{ set: (fn: () => void, ms: number) => any, clear: (handle: any) => void }} [timers]
 */
function notifier(show, timers = { set: setTimeout, clear: clearTimeout }) {
  /** The message last shown, by key. @type {Map<string, string>} */
  const shown = new Map();
  /** Messages waiting to be shown, by key. @type {Map<string, any>} */
  const waiting = new Map();
  /** @param {string} key */
  const cancel = (key) => {
    if (waiting.has(key)) timers.clear(waiting.get(key));
    waiting.delete(key);
  };
  /** @param {string} key @param {string} message */
  const error = (key, message) => {
    cancel(key);
    if (shown.get(key) === message) return;
    shown.set(key, message);
    show(message);
  };
  return {
    error,
    /** @param {string} key @param {string} message @param {number} ms */
    later(key, message, ms) {
      cancel(key);
      waiting.set(
        key,
        timers.set(() => {
          waiting.delete(key);
          error(key, message);
        }, ms),
      );
    },
    /** @param {string} key */
    settled(key) {
      cancel(key);
      shown.delete(key);
    },
  };
}

/** The extension's: shown as VS Code error notifications. */
let shared = null;
/** @returns {ReturnType<typeof notifier>} */
function errors() {
  if (!shared) {
    const vscode = require("vscode");
    shared = notifier((message) => {
      vscode.window.showErrorMessage(`okami: ${message}`);
    });
  }
  return shared;
}

module.exports = { notifier, errors };
