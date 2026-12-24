"use strict";
const test = require("node:test");
const assert = require("node:assert");
const { notifier } = require("../notify");

/** Timers run by hand. */
function fakeTimers() {
  let next = 0;
  const due = new Map();
  return {
    set: (fn) => (due.set(++next, fn), next),
    clear: (h) => due.delete(h),
    run() {
      const fns = [...due.values()];
      due.clear();
      fns.forEach((f) => f());
    },
  };
}

test("an error is shown once until it changes or settles", () => {
  const shown = [];
  const n = notifier((m) => shown.push(m), fakeTimers());
  n.error("a", "broken");
  n.error("a", "broken");
  assert.deepStrictEqual(shown, ["broken"]);
  n.error("a", "worse");
  n.error("b", "broken");
  assert.deepStrictEqual(shown, ["broken", "worse", "broken"]);
  n.settled("a");
  n.error("a", "worse");
  assert.deepStrictEqual(shown, ["broken", "worse", "broken", "worse"]);
});

test("a later error is shown only if nothing settles it first", () => {
  const shown = [];
  const timers = fakeTimers();
  const n = notifier((m) => shown.push(m), timers);
  n.later("scene", "half typed", 1000);
  n.settled("scene");
  timers.run();
  assert.deepStrictEqual(shown, [], "fixed in time: nothing");
  n.later("scene", "one", 1000);
  n.later("scene", "two", 1000);
  timers.run();
  assert.deepStrictEqual(shown, ["two"], "only the last one waiting");
});
