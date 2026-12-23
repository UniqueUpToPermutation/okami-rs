// @ts-check
// `npm test`: okami's icons in vscode-icons (iconTheme.js).
"use strict";

const test = require("node:test");
const assert = require("node:assert");
const fs = require("fs");
const os = require("os");
const path = require("path");
const { withAssociations, copyIcons, ICONS } = require("../iconTheme");

test("okami's associations are added once, the user's kept", () => {
  const mine = { icon: "my_thing", extensions: ["thing"], format: "svg" };
  const list = withAssociations([mine]);
  assert.ok(list);
  assert.deepStrictEqual(list[0], mine, "the user's kept first");
  assert.deepStrictEqual(list.map((a) => a.icon).slice(1), ICONS.map((i) => i.icon));
  assert.deepStrictEqual(list.find((a) => a.icon === "okami_scene"), { icon: "okami_scene", extensions: ["scene.toml"], format: "svg" });
  assert.strictEqual(withAssociations(list), null, "already there: nothing to change");
  assert.ok(withAssociations(undefined), "no setting yet");
});

test("the icons are copied as vscode-icons names them, once", () => {
  const parent = fs.mkdtempSync(path.join(os.tmpdir(), "okami-icons-test-"));
  const media = path.join(__dirname, "..", "media", "icons");
  assert.strictEqual(copyIcons(media, parent), true);
  const scene = path.join(parent, "vsicons-custom-icons", "file_type_okami_scene.svg");
  assert.deepStrictEqual(fs.readFileSync(scene), fs.readFileSync(path.join(media, "scene.svg")));
  assert.strictEqual(copyIcons(media, parent), false, "the same again: nothing written");
});
