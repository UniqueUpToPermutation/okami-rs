//! Meshes (scenes.md S9): a generator's mesh output (a primitive, for
//! now; glTF later) compiles to a `.mesh` file that loads with a copy, no
//! parsing. Meshes have no source files of their own: a generator file
//! (`.gen.toml`) makes them, into `@meshes/<key>.mesh`, and this loads them.
//!
//! A mesh output's `value` is a primitive node:
//!
//! ```toml
//! [generators.crate.outputs.mesh]
//! value = { op = "cube", size = 0.8 }   # cube, quad, sphere or tube
//! ```
//!
//! | `op` | Inputs |
//! |---|---|
//! | `cube`, `quad` | `size` |
//! | `sphere` | `radius`, `segments` (32), `rings` (16) |
//! | `tube` (skinned, to `Skeleton::chain`) | `radius`, `length`, `joints`, `around` (12), `along` (16) |
//!
//! The compiled file is a header, then the vertex and index bytes as the
//! GPU takes them (the machine's byte order: little-endian on every
//! platform okami runs on):
//!
//! | Bytes | |
//! |---|---|
//! | 8 | `OKAMIMSH` |
//! | 4 | format version (3: levels of detail) |
//! | 4 | 0: static ([`Vertex`]), 1: skinned ([`SkinnedVertex`]) |
//! | 4, 4, 4 | vertex count, index count, how many coarser levels |
//! | 8 each | a coarser level: its index count, its error (`f32`) |
//! | ... | the vertices, then the indices (`u32`), then each coarser level's |

use serde::{Deserialize, Serialize};

use super::{ContentError, Importer, LoadContext};
use crate::{
    Mesh, MeshGeometry,
    mesh::{Coarser, MAX_LEVELS, MeshData, SkinnedMeshData, SkinnedVertex, Vertex},
};

/// Meshes: see the [module docs](self).
pub struct MeshImporter;

/// Nothing to set: the generator says everything.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MeshParams {}

/// A generator's mesh output: a primitive and its sizes
/// (docs/design/scene-generators.md).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "primitive", rename_all = "lowercase", deny_unknown_fields)]
pub enum MeshSource {
    Cube {
        size: f32,
    },
    Quad {
        size: f32,
    },
    Sphere {
        radius: f32,
        #[serde(default = "segments")]
        segments: u32,
        #[serde(default = "rings")]
        rings: u32,
    },
    Tube {
        radius: f32,
        length: f32,
        joints: usize,
        #[serde(default = "around")]
        around: u32,
        #[serde(default = "along")]
        along: u32,
    },
    Tuft {
        height: f32,
        width: f32,
        spread: f32,
        blades: u32,
        seed: f32,
    },
}

fn segments() -> u32 {
    32
}
fn rings() -> u32 {
    16
}
fn around() -> u32 {
    12
}
fn along() -> u32 {
    16
}

impl MeshSource {
    /// The primitives, as `primitive` names them: the op table's mesh ops.
    pub const PRIMITIVES: [&str; 5] = crate::graph::ops::MESH_PRIMITIVES;

    /// From a table (`primitive = "cube"`, its sizes).
    pub fn from_table(table: toml::Table) -> Result<MeshSource, String> {
        toml::Value::Table(table).try_into().map_err(|err: toml::de::Error| err.message().to_owned())
    }

    /// Primitive `primitive` (`sphere`) with `sizes` (each input's number,
    /// as a mesh graph's node computed it; a count a whole number).
    pub fn from_sizes(primitive: &str, sizes: &[(&str, f32)]) -> Result<MeshSource, String> {
        let mut table = toml::Table::new();
        table.insert("primitive".into(), toml::Value::String(primitive.to_owned()));
        for &(name, v) in sizes {
            let value = if v.fract() == 0.0 && v.abs() < 1e9 {
                toml::Value::Integer(v as i64)
            } else {
                toml::Value::Float(f64::from(v))
            };
            table.insert(name.to_owned(), value);
        }
        Self::from_table(table).map_err(|message| match message.contains("u32") || message.contains("usize") {
            true => format!("{message} (a count: a whole number, 0 or more)"),
            false => message,
        })
    }

    /// The mesh it describes.
    pub fn geometry(self) -> Result<MeshGeometry, ContentError> {
        let positive = |name: &str, v: f32| {
            if v > 0.0 && v.is_finite() { Ok(v) } else { Err(ContentError::Invalid(format!("{name} must be > 0"))) }
        };
        Ok(match self {
            Self::Cube { size } => MeshData::cube(positive("size", size)?).into(),
            Self::Quad { size } => MeshData::quad(positive("size", size)?).into(),
            Self::Sphere { radius, segments, rings } => {
                MeshData::uv_sphere(positive("radius", radius)?, segments.max(3), rings.max(2)).into()
            }
            Self::Tube { radius, length, joints, around, along } => {
                if joints == 0 {
                    return Err(ContentError::Invalid("joints must be > 0".into()));
                }
                let (radius, length) = (positive("radius", radius)?, positive("length", length)?);
                SkinnedMeshData::tube(radius, length, around, along, joints).into()
            }
            Self::Tuft { height, width, spread, blades, seed } => {
                if !(1..=1000).contains(&blades) || !(spread >= 0.0 && spread.is_finite()) {
                    return Err(ContentError::Invalid("blades must be 1 to 1000, spread 0 or more".into()));
                }
                MeshData::tuft(positive("height", height)?, positive("width", width)?, spread, blades, seed.to_bits()).into()
            }
        })
    }
}

const MAGIC: &[u8; 8] = b"OKAMIMSH";
/// 2: vertices have tangents; 3: levels of detail.
const FORMAT: u32 = 3;
const HEADER: usize = 8 + 5 * 4;

/// `geometry` as a `.mesh` file.
pub fn write_mesh(geometry: &MeshGeometry) -> Vec<u8> {
    let (kind, vertices, indices): (u32, &[u8], &[u32]) = match geometry {
        MeshGeometry::Static(m) => (0, bytemuck::cast_slice(&m.vertices), &m.indices),
        MeshGeometry::Skinned(m) => (1, bytemuck::cast_slice(&m.vertices), &m.indices),
    };
    let count = |n: usize| (n as u32).to_ne_bytes();
    let vertex_count = match geometry {
        MeshGeometry::Static(m) => m.vertices.len(),
        MeshGeometry::Skinned(m) => m.vertices.len(),
    };
    let mut out = Vec::with_capacity(HEADER + vertices.len() + indices.len() * 8);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&FORMAT.to_ne_bytes());
    out.extend_from_slice(&kind.to_ne_bytes());
    out.extend_from_slice(&count(vertex_count));
    out.extend_from_slice(&count(indices.len()));
    out.extend_from_slice(&count(geometry.coarser().len()));
    for level in geometry.coarser() {
        out.extend_from_slice(&count(level.indices.len()));
        out.extend_from_slice(&level.error.to_ne_bytes());
    }
    out.extend_from_slice(vertices);
    out.extend_from_slice(bytemuck::cast_slice(indices));
    for level in geometry.coarser() {
        out.extend_from_slice(bytemuck::cast_slice(&level.indices));
    }
    out
}

/// A `.mesh` file's geometry: checked, then copied out (the bytes needn't
/// be aligned).
pub fn read_mesh(bytes: &[u8]) -> Result<MeshGeometry, ContentError> {
    let bad = |why: &str| ContentError::Invalid(format!("not a mesh file: {why}"));
    if bytes.len() < HEADER || &bytes[..8] != MAGIC {
        return Err(bad("no OKAMIMSH header"));
    }
    let word = |i: usize| u32::from_ne_bytes(bytes[8 + 4 * i..12 + 4 * i].try_into().expect("four bytes"));
    let (format, kind, vertices, indices) = (word(0), word(1), word(2) as usize, word(3) as usize);
    if format != FORMAT {
        return Err(bad(&format!("format {format}, this build reads {FORMAT}: rebuild the content")));
    }
    let stride = match kind {
        0 => size_of::<Vertex>(),
        1 => size_of::<SkinnedVertex>(),
        _ => return Err(bad(&format!("kind {kind}"))),
    };
    let levels = word(4) as usize;
    if levels >= MAX_LEVELS || bytes.len() < HEADER + 8 * levels {
        return Err(bad("its levels of detail"));
    }
    let (table, body) = bytes[HEADER..].split_at(8 * levels);
    let table: Vec<[u32; 2]> = bytemuck::pod_collect_to_vec(table);
    let vertex_bytes = vertices.checked_mul(stride).ok_or_else(|| bad("too many vertices"))?;
    let index_bytes = indices.checked_mul(4).ok_or_else(|| bad("too many indices"))?;
    let coarser_bytes: u64 = table.iter().map(|[count, _]| u64::from(*count) * 4).sum();
    if (vertex_bytes as u64).checked_add(index_bytes as u64).and_then(|n| n.checked_add(coarser_bytes)) != Some(body.len() as u64) {
        return Err(bad("its length doesn't match its counts"));
    }
    let (vertex_part, index_part) = body.split_at(vertex_bytes);
    let (index_part, mut coarser_part) = index_part.split_at(index_bytes);
    let index_list: Vec<u32> = bytemuck::pod_collect_to_vec(index_part);
    let mut coarser = Vec::with_capacity(levels);
    for [count, error] in table {
        let (its, rest) = coarser_part.split_at(count as usize * 4);
        coarser.push(Coarser { indices: bytemuck::pod_collect_to_vec(its), error: f32::from_bits(error) });
        coarser_part = rest;
    }
    if !coarser.iter().all(|l| l.error.is_finite() && l.error >= 0.0) || !coarser.is_sorted_by(|a, b| a.error <= b.error) {
        return Err(bad("its levels' errors"));
    }
    let geometry: MeshGeometry = if kind == 0 {
        MeshData { vertices: bytemuck::pod_collect_to_vec(vertex_part), indices: index_list, coarser }.into()
    } else {
        SkinnedMeshData { vertices: bytemuck::pod_collect_to_vec(vertex_part), indices: index_list, coarser }.into()
    };
    geometry.check().map_err(|why| bad(&why))?;
    Ok(geometry)
}

impl Importer for MeshImporter {
    type Params = MeshParams;
    type Asset = Mesh;

    const KIND: &'static str = "mesh";
    const CONFIG: &'static str = "meshes.toml";
    /// None: meshes are generators' outputs.
    const EXTENSIONS: &'static [&'static str] = &[];
    const OUTPUT: &'static str = "mesh";
    const VERSION: u32 = 4; // 2: vertices with tangents (the `.mesh` FORMAT); 3: the OKAMIMSH header; 4: levels of detail

    fn compile(_source: &[u8], _params: &MeshParams) -> Result<Vec<u8>, ContentError> {
        Err(ContentError::Invalid(
            "a mesh is a generator's output (a mesh node, `cube` or `sphere`, in a `.mesh.toml`)".into(),
        ))
    }

    fn load(compiled: &[u8], _cx: &LoadContext) -> Result<(Mesh, MeshGeometry), ContentError> {
        let geometry = read_mesh(compiled)?;
        Ok((geometry.front(), geometry))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A primitive (as a table), built and loaded as a generator's is.
    fn mesh(text: &str) -> Result<(Mesh, MeshGeometry), ContentError> {
        let source = MeshSource::from_table(text.parse().unwrap()).map_err(ContentError::Invalid)?;
        MeshImporter::load(&write_mesh(&source.geometry()?), &LoadContext::default())
    }

    #[test]
    fn primitives_compile_and_load_as_made_in_code() {
        let (front, geometry) = mesh("primitive = \"cube\"\nsize = 2.0").unwrap();
        assert_eq!(front, MeshGeometry::from(MeshData::cube(2.0)).front());
        let MeshGeometry::Static(m) = geometry else { panic!("static") };
        assert_eq!(m.vertices, MeshData::cube(2.0).vertices, "the same bytes");

        let (front, geometry) = mesh("primitive = \"tube\"\nradius = 0.2\nlength = 2.0\njoints = 4").unwrap();
        assert!(front.skinned);
        let MeshGeometry::Skinned(m) = geometry else { panic!("skinned") };
        assert_eq!(m.vertices, SkinnedMeshData::tube(0.2, 2.0, 12, 16, 4).vertices);

        assert!(mesh("primitive = \"sphere\"\nradius = 1.0").unwrap().0.vertices > 0);
    }

    #[test]
    fn levels_are_written_and_read() {
        let made = MeshGeometry::from(MeshData::uv_sphere(1.0, 64, 32)).with_levels();
        let bytes = write_mesh(&made);
        let (front, read) = MeshImporter::load(&bytes, &LoadContext::default()).unwrap();
        assert!(!made.coarser().is_empty());
        assert_eq!(read.coarser(), made.coarser());
        assert_eq!(front.levels.len(), 1 + made.coarser().len());
        assert_eq!(front.levels[0], crate::mesh::MeshLevel { indices: 0..front.indices, error: 0.0 });
        assert!(front.levels.windows(2).all(|l| l[0].indices.end == l[1].indices.start && l[0].error <= l[1].error));
        for end in [HEADER - 1, HEADER + 3, bytes.len() - 4] {
            assert!(read_mesh(&bytes[..end]).is_err());
        }
        let mut wrong = bytes.clone();
        wrong[HEADER + 4..HEADER + 8].copy_from_slice(&f32::NAN.to_ne_bytes());
        assert!(read_mesh(&wrong).unwrap_err().to_string().contains("errors"));
        wrong[24..28].copy_from_slice(&1000u32.to_ne_bytes());
        assert!(read_mesh(&wrong).is_err());
    }

    #[test]
    fn bad_sources_and_files_are_errors() {
        let err = |text: &str| mesh(text).unwrap_err().to_string();
        assert!(err("primitive = \"teapot\"").contains("teapot"));
        assert!(err("primitive = \"cube\"").contains("size"));
        assert!(err("primitive = \"cube\"\nsize = 1.0\ncolour = 1").contains("colour"));
        assert!(err("primitive = \"cube\"\nsize = -1.0").contains("> 0"));

        let mut file = write_mesh(&MeshData::quad(1.0).into());
        assert!(read_mesh(&file[..file.len() - 1]).unwrap_err().to_string().contains("length"));
        file[8] = 9;
        assert!(read_mesh(&file).unwrap_err().to_string().contains("rebuild"));
        assert!(read_mesh(b"PNG").is_err());
    }
}
