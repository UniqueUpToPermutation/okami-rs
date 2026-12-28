// A Transform track's parts at a time, as okami-animation plays them
// (crates/okami-animation/src/lib.rs, `Track::sample`: the same automatic
// slopes, and rotations on the sphere), so a key can be given the parts of
// the Transform that weren't changed. Both are tested against
// test/poses.scene.toml: change one, change the other.
// Rotations are quaternions [x, y, z, w].

/** @typedef {number[]} Quat */
/** @typedef {{ time: number, interpolation?: string, translation?: number[], rotation_degrees?: number[], scale?: number | number[] }} PoseKey */

/** @param {Quat} a @param {Quat} b */
const dot = (a, b) => a.reduce((sum, x, i) => sum + x * b[i], 0);

/** @param {Quat} a @param {Quat} b @returns {Quat} */
const mul = ([ax, ay, az, aw], [bx, by, bz, bw]) => [
  aw * bx + ax * bw + ay * bz - az * by,
  aw * by - ax * bz + ay * bw + az * bx,
  aw * bz + ax * by - ay * bx + az * bw,
  aw * bw - ax * bx - ay * by - az * bz,
];

/** @param {Quat} q @returns {Quat} */
const inverse = ([x, y, z, w]) => [-x, -y, -z, w];

/**
 * `q` or `-q`, whichever is nearer `to`; as it is when neither is (half a
 * turn): that way it goes as its degrees are written, and a key between
 * leaves turns the engine takes (at most 180° an axis).
 * @param {Quat} q @param {Quat} to @returns {Quat}
 */
const align = (q, to) => (dot(q, to) < -1e-5 ? q.map((x) => -x) : q);

/** Euler degrees (X, then Y, then Z) as a quaternion. @param {number[]} degrees @returns {Quat} */
function quat(degrees) {
  const [x, y, z] = degrees.map((d) => (d * Math.PI) / 360);
  return mul(mul([Math.sin(x), 0, 0, Math.cos(x)], [0, Math.sin(y), 0, Math.cos(y)]), [0, 0, Math.sin(z), Math.cos(z)]);
}

/** A quaternion as Euler degrees (X, then Y, then Z). @param {Quat} q @returns {number[]} */
function degrees(q) {
  const size = Math.hypot(...q) || 1;
  const [x, y, z, w] = q.map((v) => v / size);
  const sinY = Math.max(-1, Math.min(1, 2 * (x * z + w * y)));
  // Straight up or down X and Z turn about one axis: all of it X's.
  const angles =
    Math.abs(sinY) > 1 - 1e-9
      ? [Math.atan2(2 * (y * z + w * x), 1 - 2 * (x * x + z * z)), Math.asin(sinY), 0]
      : [Math.atan2(2 * (w * x - y * z), 1 - 2 * (x * x + y * y)), Math.asin(sinY), Math.atan2(2 * (w * z - x * y), 1 - 2 * (y * y + z * z))];
  return angles.map((a) => (a * 180) / Math.PI);
}

/** The short way from `a` to `b`. @param {Quat} a @param {Quat} b @param {number} s @returns {Quat} */
function slerp(a, b, s) {
  b = align(b, a);
  const angle = Math.acos(Math.max(-1, Math.min(1, dot(a, b))));
  const [u, v] = angle < 1e-5 ? [1 - s, s] : [Math.sin((1 - s) * angle) / Math.sin(angle), Math.sin(s * angle) / Math.sin(angle)];
  const out = a.map((x, i) => x * u + b[i] * v);
  const size = Math.hypot(...out);
  return out.map((x) => x / size);
}

/** Half a rotation's angle times its axis. @param {Quat} q @returns {number[]} */
function log([x, y, z, w]) {
  const s = Math.hypot(x, y, z);
  return s < 1e-7 ? [x, y, z] : [x, y, z].map((v) => (v * Math.atan2(s, w)) / s);
}

/** `log`'s inverse. @param {number[]} v @returns {Quat} */
function exp(v) {
  const a = Math.hypot(...v);
  return a < 1e-7 ? [...v, 1] : [...v.map((x) => (x * Math.sin(a)) / a), Math.cos(a)];
}

/**
 * Key `k`'s neighbours, `[time, value]` before and after; at the ends the
 * loop's other side when the part closes on itself over `cycle`, else null.
 * @param {[number, any][]} at @param {number} k @param {boolean} seamless
 */
function neighbours(at, k, seamless) {
  const last = at.length - 1;
  if (k > 0 && k < last) return [at[k - 1], at[k + 1]];
  if (!seamless) return null;
  const length = at[last][0];
  if (k === 0) return [[at[last - 1][0] - length, at[last - 1][1]], at[1]];
  return [at[last - 1], [at[1][0] + length, at[1][1]]];
}

/**
 * Part `part` of a Transform track's `keys` at `time` (wrapped, in an
 * animation looping every `cycle` seconds); a rotation in degrees.
 * Undefined if no key has it.
 * @param {PoseKey[]} keys @param {"translation" | "rotation_degrees" | "scale"} part
 * @param {number} time @param {number | null} [cycle] @returns {number | number[] | undefined}
 */
function samplePart(keys, part, time, cycle = null) {
  const turns = part === "rotation_degrees";
  const having = keys.filter((k) => k[part] !== undefined).sort((a, b) => a.time - b.time);
  if (!having.length) return undefined;
  if (cycle) time = ((time % cycle) + cycle) % cycle;
  const j = having.findIndex((k) => k.time > time);
  if (j === 0) return having[0][part];
  if (j < 0) return having[having.length - 1][part];
  const i = j - 1;
  const [a, b] = [having[i], having[j]];
  const how = a.interpolation ?? "bezier";
  if (how === "constant") return a[part];
  const h = b.time - a.time;
  const s = (time - a.time) / h;
  // Each key's value as a list: a rotation's quaternion, else its numbers.
  const one = typeof a[part] === "number";
  /** @type {[number, number[]][]} */
  const at = having.map((k) => {
    const v = /** @type {any} */ (k[part]);
    return [k.time, turns ? quat(v) : one ? [v] : v];
  });
  const [first, last] = [at[0], at[at.length - 1]];
  const closes = turns ? Math.abs(dot(first[1], last[1])) > 1 - 1e-6 : first[1].every((x, c) => x === last[1][c]);
  const seamless = cycle !== null && at.length >= 3 && first[0] === 0 && Math.abs(last[0] - cycle) < 1e-4 && closes;

  if (turns) {
    const from = at[i][1];
    const to = align(at[j][1], from);
    if (how === "linear") return degrees(slerp(from, to, s));
    /** Key `k`'s angular velocity (`Track::spin`). @param {number} k */
    const spin = (k) => {
      const near = neighbours(at, k, seamless);
      if (!near) return [0, 0, 0];
      const [t, q] = at[k];
      const [[tp, p], [tn, n]] = near;
      const left = log(mul(inverse(align(p, q)), q));
      const right = log(mul(inverse(q), align(n, q)));
      if (dot(left, right) <= 0) return [0, 0, 0];
      const m = left.map((x, c) => (x + right[c]) / (tn - tp));
      const limit = 3 * Math.min(Math.hypot(...left) / (t - tp), Math.hypot(...right) / (tn - t));
      const size = Math.hypot(...m);
      return size > limit ? m.map((x) => (x * limit) / size) : m;
    };
    const c1 = mul(from, exp(spin(i).map((x) => (x * h) / 3)));
    const c2 = mul(to, exp(spin(j).map((x) => (-x * h) / 3)));
    const [p01, p12, p23] = [slerp(from, c1, s), slerp(c1, c2, s), slerp(c2, to, s)];
    return degrees(slerp(slerp(p01, p12, s), slerp(p12, p23, s), s));
  }

  const [x, y] = [at[i][1], at[j][1]];
  /** Key `k`'s slope, for number `c` (`Track::slope`). @param {number} k @param {number} c */
  const slope = (k, c) => {
    const near = neighbours(at, k, seamless);
    if (!near) return 0;
    const [t, v] = at[k];
    const [[tp, p], [tn, n]] = near;
    const [left, right] = [(v[c] - p[c]) / (t - tp), (n[c] - v[c]) / (tn - t)];
    if (left * right <= 0) return 0;
    const limit = 3 * Math.min(Math.abs(left), Math.abs(right));
    return Math.max(-limit, Math.min(limit, (n[c] - p[c]) / (tn - tp)));
  };
  const [s2, s3] = [s * s, s * s * s];
  const out = x.map((v, c) =>
    how === "linear"
      ? v + (y[c] - v) * s
      : (2 * s3 - 3 * s2 + 1) * v + (s3 - 2 * s2 + s) * h * slope(i, c) + (3 * s2 - 2 * s3) * y[c] + (s3 - s2) * h * slope(j, c),
  );
  return one ? out[0] : out;
}

module.exports = { samplePart, quat, degrees };
