//! The built-in ops: their inputs, and the type each gives for the types it
//! gets (docs/design/materials.md §2.2). `for_each` and functions are
//! [`check`](super::check)'s; everything else is here.

use super::Type;

/// A built-in op: its name, its inputs (required, but those with a
/// [default](Self::defaults)), and how it types.
pub struct Op {
    pub name: &'static str,
    pub inputs: &'static [&'static str],
    rule: Rule,
    /// What it does, for the inspector and errors.
    pub doc: &'static str,
    /// The inputs that may be left out, and the number each is then (a
    /// mesh primitive's `segments`).
    pub defaults: &'static [(&'static str, f32)],
    /// What's written on the node beside its inputs: read as it is, never
    /// wired (a `tileset`'s `tiles`, an `entity`'s `components`).
    pub settings: &'static [&'static str],
}

/// What's wrong with a `got` where a `want` goes.
fn wanted(want: Type, got: Type) -> String {
    match (want, got) {
        (Type::Lines, Type::Prefab) => "lines (a `lines` node's, which takes them from a scene), not a prefab".into(),
        (Type::Lines, _) => format!("lines (a `lines` node's), not a {got}"),
        (_, Type::Lines) => format!("a {want}, not lines"),
        _ => format!("a {want}, not a {got}"),
    }
}

#[derive(Clone, Copy)]
enum Rule {
    /// Numeric inputs of one width (an `f32` widens): that type.
    Same,
    /// As `Same`, vectors only.
    SameVector,
    /// As `Same`, giving an `f32` (`dot`, `distance`, `length`).
    Reduce,
    /// Two `vec3`s: a `vec3`.
    Cross,
    /// `f32`s: the vector that wide.
    Construct,
    /// Two numeric values: one vector, their widths added (at most 4).
    Append,
    /// Two `f32`s: a `bool`.
    Compare,
    /// `bool`s: a `bool`.
    Logic,
    /// `if` a `bool`; `then` and `else` of one type: that type.
    Choice,
    /// A texture at a `vec2`: a `vec4`.
    Sample,
    /// A light and a `vec3` position: this type.
    Light(Type),
    /// A `vec2` on the picture so far: this type (a post material's).
    Picture(Type),
    /// No inputs: a value of the stage (`uv`, `time`).
    Stage(Type),
    /// A texture graph's op on a whole texture (asset-graphs.md): its
    /// first input numeric (`first`: that type), the others these types;
    /// it gives `result`, or its first input's type.
    Texture { first: Option<Type>, rest: &'static [Type], result: Option<Type> },
    /// One input, of any type: that type.
    Identity,
    /// `f32`s: a mesh (a mesh output's primitives, built when the content
    /// builds).
    Mesh,
    /// A texture and two `f32`s: a tileset (a `brush_set`'s, read
    /// when the content builds; docs/design/content-brushes.md).
    Tileset,
    /// A tileset: a brush set.
    Brushes,
    /// Inputs of these types: entities (a prefab output's, made when the
    /// content builds).
    Prefab(&'static [Type]),
    /// Inputs of these types: points and lines (read from a scene when the
    /// content builds).
    Lines(&'static [Type]),
    /// Points and lines, then `f32`s: a mesh along them.
    Along,
}

const fn op(name: &'static str, inputs: &'static [&'static str], rule: Rule, doc: &'static str) -> Op {
    Op { name, inputs, rule, doc, defaults: &[], settings: &[] }
}

/// An op read when the content builds, with settings written on it.
const fn made(
    name: &'static str,
    inputs: &'static [&'static str],
    rule: Rule,
    defaults: &'static [(&'static str, f32)],
    settings: &'static [&'static str],
    doc: &'static str,
) -> Op {
    Op { name, inputs, rule, doc, defaults, settings }
}

/// A mesh primitive: its sizes `f32`s, some with defaults.
const fn mesh(
    name: &'static str,
    inputs: &'static [&'static str],
    defaults: &'static [(&'static str, f32)],
    doc: &'static str,
) -> Op {
    Op { name, inputs, rule: Rule::Mesh, doc, defaults, settings: &[] }
}

const X: &[&str] = &["x"];
const AB: &[&str] = &["a", "b"];

/// Every built-in op.
pub static OPS: &[Op] = &[
    // arithmetic, componentwise; an f32 widens to the other's vector
    op("add", AB, Rule::Same, "a + b"),
    op("sub", AB, Rule::Same, "a − b"),
    op("mul", AB, Rule::Same, "a × b, componentwise"),
    op("div", AB, Rule::Same, "a ÷ b, componentwise"),
    op("min", AB, Rule::Same, "the smaller, componentwise"),
    op("max", AB, Rule::Same, "the larger, componentwise"),
    op("pow", AB, Rule::Same, "a to the power b"),
    op("atan2", &["y", "x"], Rule::Same, "the angle of (x, y)"),
    op("step", &["edge", "x"], Rule::Same, "0 below edge, 1 from it"),
    op("smoothstep", &["low", "high", "x"], Rule::Same, "0 to 1, smoothly, as x goes from low to high"),
    op("clamp", &["x", "low", "high"], Rule::Same, "x kept between low and high"),
    op("mix", &["a", "b", "t"], Rule::Same, "a + (b − a) × t"),
    op("neg", X, Rule::Same, "−x"),
    op("abs", X, Rule::Same, "|x|"),
    op("sign", X, Rule::Same, "−1, 0 or 1"),
    op("floor", X, Rule::Same, "rounded down"),
    op("ceil", X, Rule::Same, "rounded up"),
    op("round", X, Rule::Same, "rounded to the nearest"),
    op("fract", X, Rule::Same, "x − floor(x)"),
    op("sqrt", X, Rule::Same, "√x"),
    op("exp", X, Rule::Same, "eˣ"),
    op("exp2", X, Rule::Same, "2ˣ"),
    op("log", X, Rule::Same, "ln x"),
    op("log2", X, Rule::Same, "log₂ x"),
    op("sin", X, Rule::Same, "sine (radians)"),
    op("cos", X, Rule::Same, "cosine (radians)"),
    op("tan", X, Rule::Same, "tangent (radians)"),
    op("saturate", X, Rule::Same, "x kept between 0 and 1"),
    // vectors
    op("normalize", X, Rule::SameVector, "x scaled to length 1"),
    op("reflect", &["incident", "normal"], Rule::SameVector, "incident reflected about normal"),
    op("dot", AB, Rule::Reduce, "a · b"),
    op("distance", AB, Rule::Reduce, "|a − b|"),
    op("length", X, Rule::Reduce, "|x|"),
    op("cross", AB, Rule::Cross, "a × b"),
    op("vec2", &["x", "y"], Rule::Construct, "a vec2 from two f32s"),
    op("vec3", &["x", "y", "z"], Rule::Construct, "a vec3 from three f32s"),
    op("vec4", &["x", "y", "z", "w"], Rule::Construct, "a vec4 from four f32s"),
    op("append", AB, Rule::Append, "a's components, then b's (vec3 and f32: a vec4)"),
    // comparisons and choice
    op("lt", AB, Rule::Compare, "a < b"),
    op("le", AB, Rule::Compare, "a ≤ b"),
    op("gt", AB, Rule::Compare, "a > b"),
    op("ge", AB, Rule::Compare, "a ≥ b"),
    op("eq", AB, Rule::Compare, "a = b"),
    op("ne", AB, Rule::Compare, "a ≠ b"),
    op("and", AB, Rule::Logic, "both"),
    op("or", AB, Rule::Logic, "either"),
    op("not", X, Rule::Logic, "the opposite"),
    op("select", &["if", "then", "else"], Rule::Choice, "then or else, both computed: for cheap choices per pixel"),
    op("branch", &["if", "then", "else"], Rule::Choice, "then or else, only the one taken computed (an `if`)"),
    // textures, lights
    op("sample", &["texture", "uv"], Rule::Sample, "the texture's colour at uv"),
    op("light_direction", &["light", "position"], Rule::Light(Type::Vec3), "from position towards the light, length 1"),
    op(
        "light_attenuation",
        &["light", "position"],
        Rule::Light(Type::F32),
        "how much of the light reaches position (1 for a directional one)",
    ),
    op(
        "env_brdf",
        &["n_dot_v", "roughness"],
        Rule::Construct,
        "how much a GGX surface reflects of light from everywhere: F0 × x + y (a table, by n·v and roughness)",
    ),
    // a post material's: the picture so far (render-stack.md §5)
    op("picture", &["uv"], Rule::Picture(Type::Vec4), "post: the picture so far at uv (`screen_uv`: this pixel), past its edges its edge"),
    op(
        "picture_distance",
        &["uv"],
        Rule::Picture(Type::F32),
        "post: how far in front of the camera what's seen at uv is (the camera's `far`, where nothing is)",
    ),
    // a texture graph's: on whole textures (asset-graphs.md)
    op(
        "lookup",
        &["x", "uv"],
        Rule::Texture { first: None, rest: &[Type::Vec2], result: None },
        "texture: x's texture read at uv (smoothly, wrapping), not where the texel is: to move, tile, turn or warp it",
    ),
    op(
        "blur",
        &["x", "radius"],
        Rule::Texture { first: None, rest: &[Type::F32], result: None },
        "texture: x's texture blurred; radius as a part of its width (0.01: 1%), wrapping",
    ),
    op(
        "autolevels",
        X,
        Rule::Texture { first: None, rest: &[], result: None },
        "texture: x's texture stretched so its lowest value is 0 and its highest 1 (each channel)",
    ),
    op(
        "height_normal",
        &["height", "strength"],
        Rule::Texture { first: Some(Type::F32), rest: &[Type::F32], result: Some(Type::Vec3) },
        "texture: the normal map of a height map, as a normal map stores it (0..1, green up); strength: how steep",
    ),
    // a mesh output's: primitives (import/mesh.rs builds them)
    mesh("cube", &["size"], &[], "mesh: a cube, size across, centred, its faces flat-shaded"),
    made(
        "tileset",
        &["texture", "columns", "rows"],
        Rule::Tileset,
        &[],
        &["tiles"],
        "brushes: the texture cut into columns × rows tiles, numbered from the top left, row by row; its `tiles` table gives tiles their brushes",
    ),
    made(
        "brush_set",
        &["tiles"],
        Rule::Brushes,
        &[],
        &["material"],
        "brushes: a tileset's brushes as a set a grid paints with, each tile drawn with `material`",
    ),
    // a prefab output's: entities (graph/prefab.rs makes them)
    made(
        "entity",
        &[],
        Rule::Prefab(&[]),
        &[],
        &["name", "components"],
        "prefab: one entity, with its `name` and `components`, as a scene's `[[entity]]`",
    ),
    made(
        "prefab",
        &[],
        Rule::Prefab(&[]),
        &[],
        &["path"],
        "prefab: the scene, prefab or glTF file at `path` (or another output, `#generator.output`), placed as it is",
    ),
    made(
        "scene",
        &[],
        Rule::Prefab(&[]),
        &[],
        &["path", "entity"],
        "prefab: the entities written in the scene at `path` (left out: the scene this is in), read here to work from (`prefab` places it whole); only `entity` and what's under it, if named",
    ),
    op("combine", AB, Rule::Prefab(&[Type::Prefab, Type::Prefab]), "prefab: the entities of both"),
    op(
        "attach",
        &["prefab", "to"],
        Rule::Prefab(&[Type::Prefab, Type::Prefab]),
        "prefab: `to`, with `prefab`'s entities made children of its first",
    ),
    made(
        "place",
        &["prefab", "at", "turn", "scale"],
        Rule::Prefab(&[Type::Prefab, Type::Vec3, Type::F32, Type::F32]),
        &[("turn", 0.0), ("scale", 1.0)],
        &[],
        "prefab: moved to `at`, turned about +y by `turn` degrees (0) and scaled (1), under an entity of its own",
    ),
    op(
        "repeat",
        &["prefab", "count", "step"],
        Rule::Prefab(&[Type::Prefab, Type::F32, Type::Vec3]),
        "prefab: `count` copies in a row, each `step` from the last",
    ),
    made(
        "scatter",
        &["prefab", "count", "area", "seed"],
        Rule::Prefab(&[Type::Prefab, Type::F32, Type::Vec3, Type::F32]),
        &[("seed", 0.0)],
        &[],
        "prefab: `count` copies in a box `area` big about the origin, each somewhere and turned some way of its own; another `seed`, another scatter",
    ),
    made(
        "on_points",
        &["prefab", "lines", "turn", "scale"],
        Rule::Prefab(&[Type::Prefab, Type::Lines, Type::F32, Type::F32]),
        &[("turn", 0.0), ("scale", 1.0)],
        &[],
        "prefab: a copy on each point, upright, its +x the way the lines go there, `turn` degrees from it (0), scaled (1); by the points' channels `rotation` and `scale` too",
    ),
    made(
        "on_lines",
        &["prefab", "lines", "length"],
        Rule::Prefab(&[Type::Prefab, Type::Lines, Type::F32]),
        &[("length", 1.0)],
        &[],
        "prefab: a copy on each line, in its middle, its +x along it and stretched from `length` long (1) to the line's",
    ),
    made(
        "with_billboard",
        &["prefab", "from", "size"],
        Rule::Prefab(&[Type::Prefab, Type::F32, Type::F32]),
        &[("size", 256.0)],
        &["views", "top"],
        "prefab: as it is up to `from` metres away, and from there on a flat card of it, drawn when the content builds in its materials: as many `views` round it as it says: its `front`, `four` (left out: these) or `eight`, and from above if `top`; each view `size` texels (256) along its longer side",
    ),
    // points and lines drawn in a scene (graph/lines.rs)
    op("lines", &["scene"], Rule::Lines(&[Type::Prefab]), "lines: the points and lines drawn in a scene (its `Points` and `EdgeTopology`), where they are in it"),
    op("numbered", &["lines", "number"], Rule::Lines(&[Type::Lines, Type::F32]), "lines: only the points and lines with that brush number"),
    op("curve", &["lines", "steps"], Rule::Lines(&[Type::Lines, Type::F32]), "lines: a smooth curve through the same points, each line in `steps` parts"),
    made(
        "resample",
        &["lines", "spacing", "corner"],
        Rule::Lines(&[Type::Lines, Type::F32, Type::F32]),
        &[("corner", 30.0)],
        &[],
        "lines: points about `spacing` apart along the lines, evenly from one corner to the next: turns of `corner` degrees (30) or more, which stay",
    ),
    made(
        "pipe",
        &["lines", "radius", "around"],
        Rule::Along,
        &[("around", 12.0)],
        &[],
        "mesh: a round pipe along the lines, with around (12) corners",
    ),
    op("ribbon", &["lines", "width"], Rule::Along, "mesh: a flat strip along the lines, facing up (a path, a road); uv.y 1 every `width`"),
    mesh("quad", &["size"], &[], "mesh: a square in the xy plane facing +z, size across, centred"),
    mesh(
        "sphere",
        &["radius", "segments", "rings"],
        &[("segments", 32.0), ("rings", 16.0)],
        "mesh: a sphere of radius, segments around (32) and rings from pole to pole (16)",
    ),
    mesh(
        "tube",
        &["radius", "length", "joints", "around", "along"],
        &[("around", 12.0), ("along", 16.0)],
        "mesh: a skinned tube along +y, length long, bent by joints bones (a chain), around (12) and along (16) vertices",
    ),
    mesh(
        "tuft",
        &["height", "width", "spread", "blades", "seed"],
        &[("width", 0.03), ("spread", 0.25), ("blades", 9.0), ("seed", 0.0)],
        "mesh: a tuft of grass standing on the origin: blades (9) up to height long and width (0.03) across, their tips as far as spread (0.25) out, lit as the ground is (normals up); uv.y 1 at the root, 0 at the tip; for a double-sided material",
    ),
    // naming a value (a function's inputs and outputs, once inlined)
    op("value", X, Rule::Identity, "x, as it is"),
    // the stage
    op("interpolate", &["value"], Rule::Same, "computed per vertex, interpolated across the triangle"),
    op("uv", &[], Rule::Stage(Type::Vec2), "the mesh's texture coordinates"),
    op("position", &[], Rule::Stage(Type::Vec3), "the vertex's position, in the object's space"),
    op("normal", &[], Rule::Stage(Type::Vec3), "the vertex's normal, in the object's space"),
    op("world_position", &[], Rule::Stage(Type::Vec3), "the position in the world"),
    op("world_normal", &[], Rule::Stage(Type::Vec3), "the normal in the world, length 1"),
    op("world_tangent", &[], Rule::Stage(Type::Vec3), "the tangent in the world, length 1"),
    op("world_bitangent", &[], Rule::Stage(Type::Vec3), "the bitangent in the world, length 1"),
    op("view_dir", &[], Rule::Stage(Type::Vec3), "from the point towards the camera, length 1"),
    op("camera_position", &[], Rule::Stage(Type::Vec3), "the camera's position in the world"),
    op("vertex_color", &[], Rule::Stage(Type::Vec4), "the draw's colour (or the vertex's)"),
    op("screen_uv", &[], Rule::Stage(Type::Vec2), "where on screen, 0 to 1 (fragment only)"),
    op("pixel", &[], Rule::Stage(Type::Vec2), "texture: the texel's coordinates, its centre (0.5, 0.5 for the first)"),
    op("texture_size", &[], Rule::Stage(Type::Vec2), "texture: texels across and down; post: the picture's pixels"),
    op("time", &[], Rule::Stage(Type::F32), "the scene's time, in seconds"),
    op("delta_time", &[], Rule::Stage(Type::F32), "the time since the last frame"),
    op("lights", &[], Rule::Stage(Type::Lights), "the scene's lights, for a for_each"),
    op("ambient", &[], Rule::Stage(Type::Vec3), "the scene's ambient light: from everywhere alike (its `Ambient`)"),
    // one domain's own
    op("sky_dir", &[], Rule::Stage(Type::Vec3), "sky: the direction looked along, length 1"),
    op("text_coverage", &[], Rule::Stage(Type::F32), "text: how much of the pixel the glyph covers, 0 to 1"),
    op(
        "text_distance",
        &[],
        Rule::Stage(Type::F32),
        "text: the distance to the glyph's edge, in screen pixels (inside > 0)",
    ),
    op("glyph_index", &[], Rule::Stage(Type::F32), "text: which character of the string, from 0"),
    op(
        "text_reach",
        &[],
        Rule::Stage(Type::F32),
        "text: how far past the glyph's edge its atlas knows the distance, in screen pixels (≥ 0)",
    ),
    op("front_facing", &[], Rule::Stage(Type::Bool), "whether the front of the surface is seen (fragment only)"),
];

/// What's wrong with `op`, which [reads the picture](Op::reads_picture),
/// anywhere but in a post material.
pub(crate) fn no_picture(op: &str) -> String {
    format!("`{op}` reads the picture so far: only a material of the `post` domain (an effect) can")
}

/// The ops making a mesh (a mesh output's primitives).
pub const MESH_PRIMITIVES: [&str; 5] = ["cube", "quad", "sphere", "tube", "tuft"];

/// The ops making a mesh along lines.
pub const MESHES_ALONG: [&str; 2] = ["pipe", "ribbon"];

/// The ops making a prefab.
pub const PREFAB_OPS: [&str; 11] =
    ["entity", "prefab", "scene", "combine", "attach", "place", "repeat", "scatter", "on_points", "on_lines", "with_billboard"];

/// The built-in op named `name`.
pub fn builtin(name: &str) -> Option<&'static Op> {
    OPS.iter().find(|op| op.name == name)
}

/// The type of a stage input named `name` (`"uv"`, `"time"`), which a
/// reference may name directly: a built-in op with no inputs.
pub fn stage_input(name: &str) -> Option<Type> {
    match builtin(name)?.rule {
        Rule::Stage(ty) => Some(ty),
        _ => None,
    }
}

/// The fields of a light (`item.color`).
pub fn light_field(name: &str) -> Option<Type> {
    match name {
        "color" | "position" | "direction" => Some(Type::Vec3),
        "intensity" | "range" => Some(Type::F32),
        _ => None,
    }
}

/// A type error: the input it's about (if one), and what's wrong.
pub type OpError = (Option<&'static str>, String);

impl Op {
    /// It works on a whole texture (a texture graph's own nodes only).
    pub fn whole_texture(&self) -> bool {
        matches!(self.rule, Rule::Texture { .. })
    }

    /// It reads the picture so far (a post material's only).
    pub fn reads_picture(&self) -> bool {
        matches!(self.rule, Rule::Picture(_))
    }

    /// It makes a mesh (a mesh output's own nodes only).
    pub fn makes_mesh(&self) -> bool {
        matches!(self.rule, Rule::Mesh | Rule::Along)
    }

    /// It makes its mesh along lines.
    pub fn makes_mesh_along(&self) -> bool {
        matches!(self.rule, Rule::Along)
    }

    /// It makes points and lines.
    pub fn makes_lines(&self) -> bool {
        matches!(self.rule, Rule::Lines(_))
    }

    /// It makes entities (a prefab output's own nodes only).
    pub fn makes_prefab(&self) -> bool {
        matches!(self.rule, Rule::Prefab(_))
    }

    /// What it makes, if it's made when the content builds and only in a
    /// graph making that: a mesh, a tileset, a brush set, a prefab.
    pub fn makes(&self) -> Option<Type> {
        match self.rule {
            Rule::Mesh | Rule::Along => Some(Type::Mesh),
            Rule::Lines(_) => Some(Type::Lines),
            Rule::Tileset => Some(Type::Tileset),
            Rule::Brushes => Some(Type::Brushes),
            Rule::Prefab(_) => Some(Type::Prefab),
            _ => None,
        }
    }

    /// The number input `input` is when it's left out (`None`: it must be
    /// given).
    pub fn default_of(&self, input: &str) -> Option<f32> {
        self.defaults.iter().find(|(name, _)| *name == input).map(|(_, v)| *v)
    }

    /// The type this op gives for `inputs` (its own, in [`Op::inputs`]'s
    /// order).
    pub fn type_of(&self, inputs: &[Type]) -> Result<Type, OpError> {
        let named = || self.inputs.iter().copied().zip(inputs.iter().copied());
        match self.rule {
            Rule::Stage(ty) => Ok(ty),
            Rule::Picture(ty) => {
                expect_all(named(), Type::Vec2)?;
                Ok(ty)
            }
            Rule::Identity => Ok(inputs[0]),
            Rule::Mesh => {
                expect_all(named(), Type::F32)?;
                Ok(Type::Mesh)
            }
            Rule::Tileset => {
                if inputs[0] != Type::Texture {
                    return Err((Some(self.inputs[0]), format!("a texture, not {}", inputs[0])));
                }
                expect_all(named().skip(1), Type::F32)?;
                Ok(Type::Tileset)
            }
            Rule::Brushes => match inputs[0] {
                Type::Tileset => Ok(Type::Brushes),
                other => Err((Some(self.inputs[0]), format!("a tileset (a `tileset` node), not a {other}"))),
            },
            Rule::Prefab(types) | Rule::Lines(types) => {
                for ((name, ty), want) in named().zip(types) {
                    if ty != *want {
                        return Err((Some(name), wanted(*want, ty)));
                    }
                }
                Ok(if matches!(self.rule, Rule::Lines(_)) { Type::Lines } else { Type::Prefab })
            }
            Rule::Along => {
                if inputs[0] != Type::Lines {
                    return Err((Some(self.inputs[0]), wanted(Type::Lines, inputs[0])));
                }
                expect_all(named().skip(1), Type::F32)?;
                Ok(Type::Mesh)
            }
            Rule::Texture { first, rest, result } => {
                let x = inputs[0];
                match first {
                    Some(want) if x != want => return Err((Some(self.inputs[0]), format!("a {want}, not {x}"))),
                    None if !x.is_numeric() => return Err((Some(self.inputs[0]), format!("a number or vector, not {x}"))),
                    _ => {}
                }
                for ((name, ty), want) in named().skip(1).zip(rest) {
                    if ty != *want {
                        return Err((Some(name), format!("a {want}, not {ty}")));
                    }
                }
                Ok(result.unwrap_or(x))
            }
            Rule::Same => same(named()),
            Rule::SameVector => {
                let ty = same(named())?;
                if ty.is_vector() { Ok(ty) } else { Err((None, format!("`{}` is for vectors, not {ty}", self.name))) }
            }
            Rule::Reduce => same(named()).map(|_| Type::F32),
            Rule::Cross => {
                expect_all(named(), Type::Vec3)?;
                Ok(Type::Vec3)
            }
            Rule::Construct => {
                expect_all(named(), Type::F32)?;
                Ok(Type::float(inputs.len()).expect("vec2..vec4"))
            }
            Rule::Append => {
                let mut width = 0;
                for (name, ty) in named() {
                    width += ty.width().ok_or_else(|| (Some(name), format!("a number or vector, not {ty}")))?;
                }
                Type::float(width).filter(|_| width > 1).ok_or((None, format!("{width} components: at most 4")))
            }
            Rule::Compare => {
                expect_all(named(), Type::F32)?;
                Ok(Type::Bool)
            }
            Rule::Logic => {
                expect_all(named(), Type::Bool)?;
                Ok(Type::Bool)
            }
            Rule::Choice => {
                let (condition, then, otherwise) = (inputs[0], inputs[1], inputs[2]);
                if condition != Type::Bool {
                    return Err((Some("if"), format!("a bool, not {condition}")));
                }
                if then.is_numeric() && otherwise.is_numeric() {
                    same([("then", then), ("else", otherwise)].into_iter())
                } else if then == otherwise && matches!(then, Type::Bool) {
                    Ok(then)
                } else {
                    Err((Some("else"), format!("{otherwise}, but then is {then}")))
                }
            }
            Rule::Sample => {
                if inputs[0] != Type::Texture {
                    return Err((Some("texture"), format!("a texture parameter, not {}", inputs[0])));
                }
                if inputs[1] != Type::Vec2 {
                    return Err((Some("uv"), format!("a vec2, not {}", inputs[1])));
                }
                Ok(Type::Vec4)
            }
            Rule::Light(ty) => {
                if inputs[0] != Type::Light {
                    return Err((
                        Some("light"),
                        format!("a light (`item` in a for_each over lights), not {}", inputs[0]),
                    ));
                }
                if inputs[1] != Type::Vec3 {
                    return Err((Some("position"), format!("a vec3, not {}", inputs[1])));
                }
                Ok(ty)
            }
        }
    }
}

/// Numeric inputs of one width (an `f32` widens to the vectors'): that type.
fn same(inputs: impl Iterator<Item = (&'static str, Type)> + Clone) -> Result<Type, OpError> {
    let mut width = 1;
    for (name, ty) in inputs.clone() {
        match ty.width() {
            Some(w) => width = width.max(w),
            None => return Err((Some(name), format!("a number or vector, not {ty}"))),
        }
    }
    for (name, ty) in inputs {
        if ty.width().is_some_and(|w| w != 1 && w != width) {
            let wide = Type::float(width).expect("1..=4");
            return Err((Some(name), format!("{ty} doesn't go with {wide}")));
        }
    }
    Ok(Type::float(width).expect("1..=4"))
}

fn expect_all(inputs: impl Iterator<Item = (&'static str, Type)>, want: Type) -> Result<(), OpError> {
    for (name, ty) in inputs {
        if ty != want {
            return Err((Some(name), format!("a {want}, not {ty}")));
        }
    }
    Ok(())
}
