//! What a graph makes (`domain` in its file, docs/design/asset-graphs.md):
//! a shader for one of the renderer's passes (a material), or a texture or
//! a mesh, made when the content builds.

use std::fmt;

use crate::ShaderKind;

/// What a graph makes: see the [module docs](self).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Domain {
    /// A material: a shader for this pass, drawn every frame.
    Shader(ShaderKind),
    /// A texture: the graph run once per texel when the content builds,
    /// its output the texel's (a generator's texture output, split out).
    Texture,
    /// A mesh: the graph run once when the content builds, its output a
    /// mesh its primitives make (a generator's mesh output, split out).
    /// Not in [`ALL`](Self::ALL): no file says `domain = "geometry"`.
    Geometry,
    /// A brush set: its output's graph (a `brush_set` and its tileset), read when the
    /// content builds (docs/design/content-brushes.md). Not in
    /// [`ALL`](Self::ALL).
    Brushes,
    /// Entities: a prefab output's graph, run once when the content builds
    /// into a scene (docs/design/scene-generators.md). Not in
    /// [`ALL`](Self::ALL).
    Prefab,
    /// Particles: a `particles` output, moved by functions in WGSL, not
    /// nodes (docs/design/particles.md): its graph is empty. Not in
    /// [`ALL`](Self::ALL).
    Particles,
}

impl Domain {
    /// Every domain, in the order messages list them.
    pub const ALL: [Domain; 8] = [
        Self::Shader(ShaderKind::Mesh),
        Self::Shader(ShaderKind::Skinned),
        Self::Shader(ShaderKind::Sky),
        Self::Shader(ShaderKind::Sprite),
        Self::Shader(ShaderKind::Text),
        Self::Shader(ShaderKind::Terrain),
        Self::Shader(ShaderKind::Post),
        Self::Texture,
    ];

    /// As written in files: `"sprite"`, `"texture"`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Shader(kind) => kind.name(),
            Self::Texture => "texture",
            Self::Geometry => "geometry",
            Self::Brushes => "brushes",
            Self::Prefab => "prefab",
            Self::Particles => "particles",
        }
    }

    /// The pass it's a shader for (`None`: it isn't one).
    pub fn shader(self) -> Option<ShaderKind> {
        match self {
            Self::Shader(kind) => Some(kind),
            Self::Texture | Self::Geometry | Self::Brushes | Self::Prefab | Self::Particles => None,
        }
    }

    pub fn is_texture(self) -> bool {
        self == Self::Texture
    }

    /// A mesh output's graph.
    pub fn is_geometry(self) -> bool {
        self == Self::Geometry
    }

    /// A `brushes` output's graph.
    pub fn is_brushes(self) -> bool {
        self == Self::Brushes
    }

    /// A prefab output's graph.
    pub fn is_prefab(self) -> bool {
        self == Self::Prefab
    }

    /// Its output is one value of its own, named freely (a texture, a
    /// mesh, a brush set, a prefab), not a pass's (`color`, `opacity`).
    pub fn has_free_outputs(self) -> bool {
        matches!(self, Self::Texture | Self::Geometry | Self::Brushes | Self::Prefab)
    }

    /// A `particles` output's.
    pub fn is_particles(self) -> bool {
        self == Self::Particles
    }
}

impl From<ShaderKind> for Domain {
    fn from(kind: ShaderKind) -> Self {
        Self::Shader(kind)
    }
}

impl PartialEq<ShaderKind> for Domain {
    fn eq(&self, other: &ShaderKind) -> bool {
        *self == Domain::Shader(*other)
    }
}

impl fmt::Display for Domain {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl std::str::FromStr for Domain {
    type Err = ();

    fn from_str(s: &str) -> Result<Self, ()> {
        Self::ALL.into_iter().find(|d| d.name() == s).ok_or(())
    }
}

/// A texture graph's settings (`size`, `srgb`, `mips` in its file).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TextureSettings {
    /// Texels across and down.
    pub width: u32,
    pub height: u32,
    /// Its colours are sRGB (decoded when sampled); false for data
    /// (normal maps, masks, heights).
    pub srgb: bool,
    /// Generate the smaller levels.
    pub mips: bool,
}

impl Default for TextureSettings {
    fn default() -> Self {
        Self { width: 256, height: 256, srgb: true, mips: true }
    }
}

impl TextureSettings {
    /// The largest side a texture graph may ask for.
    pub const MAX_SIZE: u32 = 4096;

    /// These, with what `set` gives.
    pub fn with(self, set: TextureOverride) -> Self {
        let (width, height) = set.size.unwrap_or((self.width, self.height));
        Self { width, height, srgb: set.srgb.unwrap_or(self.srgb), mips: set.mips.unwrap_or(self.mips) }
    }
}

/// Some of a texture's settings (a texture graph's output's own, in
/// `[textures]`): what isn't given is the graph's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct TextureOverride {
    pub size: Option<(u32, u32)>,
    pub srgb: Option<bool>,
    pub mips: Option<bool>,
}

/// How big a texture graph's node's texture is (`resolution` on the node):
/// a size of its own, or relative to its first texture input's (the
/// graph's if it reads none) or to the graph's `size`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Resolution {
    /// Texels across and down (`256`, `[512, 256]`).
    Size(u32, u32),
    /// Its first texture input's size times this (`"input"`, `"input/2"`).
    Input(f32),
    /// The graph's `size` times this (`"graph"`, `"graph*2"`).
    Graph(f32),
}

impl Default for Resolution {
    fn default() -> Self {
        Self::Input(1.0)
    }
}

impl Resolution {
    /// What a node's `resolution` may be, for errors.
    pub const EXPECTED: &'static str =
        "a size (`256`, `[512, 256]`) or relative: `\"input\"`, `\"graph\"`, scaled (`\"input/2\"`, `\"graph*2\"`)";

    /// From the file: a whole number, `[width, height]`, or `"input"` /
    /// `"graph"` with an optional `*n` or `/n`.
    pub fn parse(value: &toml::Value) -> Result<Self, String> {
        let side = |v: &toml::Value| {
            v.as_integer().filter(|n| (1..=TextureSettings::MAX_SIZE as i64).contains(n)).map(|n| n as u32)
        };
        let bad = || format!("{} (sizes 1 to {})", Self::EXPECTED, TextureSettings::MAX_SIZE);
        match value {
            toml::Value::Integer(_) => side(value).map(|n| Self::Size(n, n)).ok_or_else(bad),
            toml::Value::Array(pair) if pair.len() == 2 => match (side(&pair[0]), side(&pair[1])) {
                (Some(w), Some(h)) => Ok(Self::Size(w, h)),
                _ => Err(bad()),
            },
            toml::Value::String(text) => {
                let (to, scale) = match text.find(['*', '/']) {
                    Some(at) => {
                        let n: f32 = text[at + 1..].trim().parse().map_err(|_| bad())?;
                        if !(n > 0.0 && n.is_finite()) {
                            return Err(bad());
                        }
                        (&text[..at], if text.as_bytes()[at] == b'*' { n } else { 1.0 / n })
                    }
                    None => (text.as_str(), 1.0),
                };
                match to.trim() {
                    "input" => Ok(Self::Input(scale)),
                    "graph" => Ok(Self::Graph(scale)),
                    _ => Err(bad()),
                }
            }
            _ => Err(bad()),
        }
    }

    /// The size it gives: `input` is the node's first texture input's
    /// (`None`: it reads none, so the graph's), `graph` the graph's.
    pub fn size(self, input: Option<(u32, u32)>, graph: (u32, u32)) -> (u32, u32) {
        let scaled = |(w, h): (u32, u32), s: f32| {
            let side = |n: u32| ((n as f32 * s).round() as u32).clamp(1, TextureSettings::MAX_SIZE);
            (side(w), side(h))
        };
        match self {
            Self::Size(w, h) => (w, h),
            Self::Input(s) => scaled(input.unwrap_or(graph), s),
            Self::Graph(s) => scaled(graph, s),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolutions_read_and_size() {
        let parse = |text: &str| Resolution::parse(&text.parse::<toml::Table>().unwrap()["r"]);
        assert_eq!(parse("r = 64"), Ok(Resolution::Size(64, 64)));
        assert_eq!(parse("r = [64, 32]"), Ok(Resolution::Size(64, 32)));
        assert_eq!(parse("r = \"input\""), Ok(Resolution::Input(1.0)));
        assert_eq!(parse("r = \"input/2\""), Ok(Resolution::Input(0.5)));
        assert_eq!(parse("r = \"graph*2\""), Ok(Resolution::Graph(2.0)));
        assert!(parse("r = 0").is_err() && parse("r = \"half\"").is_err() && parse("r = \"input/0\"").is_err());
        assert_eq!(Resolution::Input(0.5).size(Some((64, 32)), (256, 256)), (32, 16));
        assert_eq!(Resolution::Input(1.0).size(None, (256, 128)), (256, 128));
        assert_eq!(Resolution::Graph(100.0).size(None, (256, 256)), (4096, 4096), "at most MAX_SIZE");
    }
}
