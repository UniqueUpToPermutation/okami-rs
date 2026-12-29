// `npm test`: what an edit of a scene's text changed (sceneText.js,
// `componentEdits`): only components, or more.

const assert = require("node:assert");
const test = require("node:test");
const sceneText = require("../sceneText");

const SCENE = `# A camp.
[[entity]]
name = "fire"   # the big one
[entity.Transform]
translation = [0, 0.3, 0]
[entity.ParticleEmitter]
particles = "flame.particles.toml"
rate = 40.0

# The hut.
[[entity]]
name = "hut"
parent = "fire"
[entity.Transform]
[entity.CsgShape]
shape = { mesh = { vertices = [
  [0, 0, 0],
  [1, 0, 0],
] } }

[generators.x]
a = 1
`;
const edits = (/** @type {string} */ after, before = SCENE) => sceneText.componentEdits(before, after);

test("a value edited is its component, whole", () => {
  const after = sceneText.setComponentKey(SCENE, 0, "ParticleEmitter", "rate", 90);
  assert.ok(after);
  const value = 'particles = "flame.particles.toml"\nrate = 90';
  assert.deepStrictEqual(edits(/** @type {string} */ (after)), [{ entity: 0, component: "ParticleEmitter", value }]);
  // And undone.
  assert.strictEqual(edits(SCENE, /** @type {string} */ (after))?.[0].value, value.replace("90", "40.0"));
  const mesh = edits(SCENE.replace("[1, 0, 0]", "[2, 0, 0]"));
  assert.deepStrictEqual(mesh?.map((e) => [e.entity, e.component]), [[1, "CsgShape"]]);
});

test("components of several entities, added, taken away", () => {
  const moved = SCENE.replace("[0, 0.3, 0]", "[0, 1, 0]").replace("[entity.Transform]\n[entity.CsgShape]", "[entity.Transform]\nscale = 2\n[entity.CsgShape]");
  assert.deepStrictEqual(edits(moved), [
    { entity: 0, component: "Transform", value: "translation = [0, 1, 0]" },
    { entity: 1, component: "Transform", value: "scale = 2" },
  ]);
  const tables = SCENE.replace("rate = 40.0", "rate = 40.0\n[entity.ParticleEmitter.values]\nheat = 1\n[entity.Light]");
  assert.deepStrictEqual(edits(tables), [
    { entity: 0, component: "ParticleEmitter", value: 'particles = "flame.particles.toml"\nrate = 40.0\n[values]\nheat = 1' },
    { entity: 0, component: "Light", value: "" },
  ]);
  assert.deepStrictEqual(edits(SCENE, tables)?.[1], { entity: 0, component: "Light", value: null });
});

test("anything else isn't only components", () => {
  assert.deepStrictEqual(edits(SCENE.replace("# The hut.", "# The big hut.\n")), [], "a comment is nothing");
  for (const [from, to] of [
    ['name = "hut"', 'name = "house"'],
    ['parent = "fire"\n', ""],
    ["a = 1", "a = 2"],
    ["# The hut.", '[[entity]]\nname = "new"\n'],
    ["[generators.x]", '[[track]]\nentity = "fire"\n[generators.x]'],
    ["rate = 40.0", 'rate = 40.0\nnote = """\n# not a comment"""'],
  ]) {
    assert.strictEqual(edits(SCENE.replace(from, to)), null, to);
  }
});
