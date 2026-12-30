//! The grid: [`VoxelCells`] (a sparse map of chunks of `u32`s, unbounded),
//! and the [`Grid`] components, [`VoxelGrid`] and
//! [`PixelGrid`] (docs/design/brushes.md §2, docs/design/2d.md).

use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    sync::Arc,
};

use std::marker::PhantomData;

use base64::Engine as _;
use glam::{IVec2, IVec3, UVec2, UVec3, Vec2, Vec3};
use okami_ecs::Component;
use serde::{Deserialize, Serialize};

use okami_geometry::ChannelValue;

use super::channel::{BRUSH, ChannelFile, GridChannel, GridChannels, changed_cells};
use super::{BrushSet, Dim, Pixels, Voxels};

/// A chunk's size in cells, at most, per axis (a chunk is allocated
/// whole: 256³ is 64 MiB).
pub const MAX_CHUNK: u32 = 256;

/// The cells' binary form's version ([`VoxelCells::encode`]).
const VERSION: u8 = 1;

/// One chunk: its cells' palette numbers (0: empty), x fastest, then y,
/// then z; and how many are painted (none: the chunk is dropped).
#[derive(Debug, Clone, PartialEq)]
struct Chunk {
    cells: Box<[u32]>,
    painted: u32,
}

/// A grid's cells: palette numbers by cell coordinate (any, negative too),
/// 0 empty. Kept as a sparse map of chunks (the grid's chunk size): a
/// chunk is made when a cell in it is painted and dropped when its last
/// is erased, so painting may go on in any direction. Cloning shares the
/// chunks (an `Arc` each): a changed chunk is copied, the rest stay
/// shared, so snapshots are cheap.
#[derive(Debug, Clone, PartialEq)]
pub struct VoxelCells {
    size: UVec3,
    chunks: HashMap<IVec3, Arc<Chunk>>,
}

impl Default for VoxelCells {
    fn default() -> Self {
        Self::new(UVec3::splat(16))
    }
}

impl VoxelCells {
    /// Empty, its chunks `size` cells (each axis 1 to [`MAX_CHUNK`]).
    pub fn new(size: UVec3) -> Self {
        Self { size: size.clamp(UVec3::ONE, UVec3::splat(MAX_CHUNK)), chunks: HashMap::new() }
    }

    /// A chunk's size in cells.
    pub fn chunk_size(&self) -> UVec3 {
        self.size
    }

    /// The chunk `cell` is in.
    pub fn chunk_of(&self, cell: IVec3) -> IVec3 {
        cell.div_euclid(self.size.as_ivec3())
    }

    /// The first cell of `chunk` (its other cells: up to `chunk_size` more).
    pub fn chunk_min(&self, chunk: IVec3) -> IVec3 {
        chunk * self.size.as_ivec3()
    }

    fn index(&self, cell: IVec3) -> (IVec3, usize) {
        let size = self.size.as_ivec3();
        let local = cell.rem_euclid(size);
        (cell.div_euclid(size), (local.x + size.x * (local.y + size.y * local.z)) as usize)
    }

    fn cell_at(&self, chunk: IVec3, index: usize) -> IVec3 {
        let size = self.size.as_ivec3();
        let i = index as i32;
        self.chunk_min(chunk) + IVec3::new(i % size.x, (i / size.x) % size.y, i / (size.x * size.y))
    }

    /// `cell`'s palette number (0: empty).
    pub fn get(&self, cell: IVec3) -> u32 {
        let (chunk, i) = self.index(cell);
        self.chunks.get(&chunk).map_or(0, |c| c.cells[i])
    }

    /// Paint `cell` with `id` (0: erase): what it was.
    pub fn set(&mut self, cell: IVec3, id: u32) -> u32 {
        let (key, i) = self.index(cell);
        let volume = self.size.element_product() as usize;
        let chunk = match self.chunks.get_mut(&key) {
            Some(chunk) => chunk,
            None if id == 0 => return 0,
            None => self.chunks.entry(key).or_insert_with(|| Arc::new(Chunk { cells: vec![0; volume].into(), painted: 0 })),
        };
        let was = chunk.cells[i];
        if was == id {
            return was;
        }
        let chunk = Arc::make_mut(chunk);
        chunk.cells[i] = id;
        match (was, id) {
            (0, _) => chunk.painted += 1,
            (_, 0) => chunk.painted -= 1,
            _ => {}
        }
        if chunk.painted == 0 {
            self.chunks.remove(&key);
        }
        was
    }

    /// The chunks that have a painted cell, in coordinate order.
    pub fn chunks(&self) -> Vec<IVec3> {
        let mut keys: Vec<IVec3> = self.chunks.keys().copied().collect();
        keys.sort_by_key(|k| k.to_array());
        keys
    }

    /// Whether `chunk` has a painted cell.
    pub fn has_chunk(&self, chunk: IVec3) -> bool {
        self.chunks.contains_key(&chunk)
    }

    /// `chunk`'s painted cells and their numbers.
    pub fn chunk_cells(&self, chunk: IVec3) -> impl Iterator<Item = (IVec3, u32)> + '_ {
        let cells = self.chunks.get(&chunk).map(|c| &c.cells[..]).unwrap_or(&[]);
        cells.iter().enumerate().filter(|(_, id)| **id != 0).map(move |(i, id)| (self.cell_at(chunk, i), *id))
    }

    /// Every painted cell and its number, chunk by chunk in coordinate order.
    pub fn painted(&self) -> impl Iterator<Item = (IVec3, u32)> + '_ {
        self.chunks().into_iter().flat_map(move |chunk| self.chunk_cells(chunk).collect::<Vec<_>>())
    }

    /// How many cells are painted.
    pub fn len(&self) -> usize {
        self.chunks.values().map(|c| c.painted as usize).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// The same cells in chunks of `size`.
    pub fn rechunked(&self, size: UVec3) -> Self {
        let mut out = Self::new(size);
        for (cell, id) in self.painted() {
            out.set(cell, id);
        }
        out
    }

    /// Every cell whose number differs from `before`'s: (cell, was, now),
    /// in coordinate order. Chunks both share (the same `Arc`) are skipped.
    pub fn changes_from(&self, before: &VoxelCells) -> Vec<(IVec3, u32, u32)> {
        let mut out = Vec::new();
        if self.size == before.size {
            let mut keys: Vec<IVec3> = self.chunks.keys().chain(before.chunks.keys()).copied().collect();
            keys.sort_by_key(|k| k.to_array());
            keys.dedup();
            let volume = self.size.element_product() as usize;
            for key in keys {
                let (now, was) = (self.chunks.get(&key), before.chunks.get(&key));
                if let (Some(a), Some(b)) = (now, was)
                    && Arc::ptr_eq(a, b)
                {
                    continue;
                }
                for i in 0..volume {
                    let (n, w) = (now.map_or(0, |c| c.cells[i]), was.map_or(0, |c| c.cells[i]));
                    if n != w {
                        out.push((self.cell_at(key, i), w, n));
                    }
                }
            }
        } else {
            let was: HashMap<IVec3, u32> = before.painted().collect();
            let now: HashMap<IVec3, u32> = self.painted().collect();
            for (&cell, &n) in &now {
                let w = was.get(&cell).copied().unwrap_or(0);
                if n != w {
                    out.push((cell, w, n));
                }
            }
            for (&cell, &w) in &was {
                if !now.contains_key(&cell) {
                    out.push((cell, w, 0));
                }
            }
        }
        out.sort_by_key(|(cell, ..)| cell.to_array());
        out
    }

    /// The binary form, base64 (design/brushes.md §2): a version byte, the
    /// chunk size (three `u32`s), the number of chunks, then each chunk in
    /// coordinate order: its coordinate (three `i32`s), its number of runs,
    /// and the runs (`count`, `id`: `u32`s), x fastest. Little-endian. The
    /// same cells always give the same text; none give `""`.
    pub fn encode(&self) -> String {
        if self.is_empty() {
            return String::new();
        }
        let mut bytes = vec![VERSION];
        let put = |bytes: &mut Vec<u8>, v: u32| bytes.extend_from_slice(&v.to_le_bytes());
        for v in self.size.to_array() {
            put(&mut bytes, v);
        }
        let keys = self.chunks();
        put(&mut bytes, keys.len() as u32);
        for key in keys {
            for v in key.to_array() {
                bytes.extend_from_slice(&v.to_le_bytes());
            }
            let mut runs: Vec<(u32, u32)> = Vec::new();
            for &id in self.chunks[&key].cells.iter() {
                match runs.last_mut() {
                    Some((count, last)) if *last == id => *count += 1,
                    _ => runs.push((1, id)),
                }
            }
            put(&mut bytes, runs.len() as u32);
            for (count, id) in runs {
                put(&mut bytes, count);
                put(&mut bytes, id);
            }
        }
        base64::engine::general_purpose::STANDARD.encode(bytes)
    }

    /// Read [`encode`](Self::encode)'s text into chunks of `size` (the
    /// text's own chunk size if they differ: re-chunked). A broken text,
    /// or one of a newer version, is an error, never a panic.
    pub fn decode(text: &str, size: UVec3) -> Result<Self, String> {
        let text = text.trim();
        if text.is_empty() {
            return Ok(Self::new(size));
        }
        let bytes = base64::engine::general_purpose::STANDARD.decode(text).map_err(|e| format!("cells: not base64 ({e})"))?;
        let mut r = Reader { bytes: &bytes, at: 0 };
        let version = r.take(1)?[0];
        if version != VERSION {
            return Err(format!("cells: version {version} (this program reads {VERSION})"));
        }
        let own = UVec3::new(r.u32()?, r.u32()?, r.u32()?);
        if own.min_element() == 0 || own.max_element() > MAX_CHUNK {
            return Err(format!("cells: a chunk of {own} cells"));
        }
        let mut cells = Self::new(own);
        let volume = own.element_product() as usize;
        let chunks = r.u32()?;
        for _ in 0..chunks {
            let coord = IVec3::new(r.u32()? as i32, r.u32()? as i32, r.u32()? as i32);
            let runs = r.u32()?;
            let mut data = Vec::with_capacity(volume);
            for _ in 0..runs {
                let (count, id) = (r.u32()? as usize, r.u32()?);
                if data.len() + count > volume {
                    return Err("cells: a chunk's runs overflow it".into());
                }
                data.resize(data.len() + count, id);
            }
            if data.len() != volume {
                return Err("cells: a chunk's runs don't fill it".into());
            }
            let painted = data.iter().filter(|id| **id != 0).count() as u32;
            if painted > 0 {
                cells.chunks.insert(coord, Arc::new(Chunk { cells: data.into(), painted }));
            }
        }
        let size = size.clamp(UVec3::ONE, UVec3::splat(MAX_CHUNK));
        Ok(if size == own { cells } else { cells.rechunked(size) })
    }
}

/// Reads [`VoxelCells::decode`]'s bytes, never past their end.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let slice = self.bytes.get(self.at..self.at + n).ok_or("cells: cut short")?;
        self.at += n;
        Ok(slice)
    }

    fn u32(&mut self) -> Result<u32, String> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
}

/// A grid of brushes (design/brushes.md, design/2d.md): cells painted with
/// palette numbers, each a brush of its number's type. [`VoxelGrid`] (3D,
/// cells `IVec3`) and [`PixelGrid`] (2D, cells `IVec2` in the entity's XY
/// plane) are its two dimensions. The entity's transform places cell 0's
/// corner; a cell is `cell` in size, along +x +y (+z).
///
/// In a scene file:
///
/// ```toml
/// [entity.VoxelGrid]
/// cell = [1.0, 1.0, 1.0]     # a cell's size, per axis
/// chunk = [32, 8, 32]        # a chunk's size in cells (each axis at most 256)
/// palette = { 1 = "wall", 2 = "crate" }
/// cells = "AQ…"              # binary, base64 (VoxelCells::encode): written by tools
/// sets = ["maze"]            # the brush sets the editor paints it with (none: every brush)
///
/// [entity.PixelGrid]         # the same, two numbers where VoxelGrid has three
/// cell = [1.0, 1.0]
/// chunk = [32, 32]
/// channels.height = { type = "f32", values = ["AQ…"] }   # other values by cell, if any
/// ```
///
/// Cloning is cheap (the palette and the cells are shared).
pub struct Grid<D: Dim> {
    /// A cell's size, as kept (a pixel's depth is 1): see [`cell_size`](Self::cell_size).
    pub cell: Vec3,
    /// Its brush set.
    pub palette: Arc<BrushSet>,
    /// Kept as 3D cells: a pixel grid's are at z = 0, its chunks one deep.
    pub cells: Arc<VoxelCells>,
    /// Its other channels: values by cell beside `cells`' brush numbers
    /// ([`value`](Self::value), [`set_value`](Self::set_value)).
    pub channels: Arc<GridChannels>,
    /// The brush sets (`BrushType::set`) the scene editor paints it with:
    /// its palette shows theirs, and it paints no other. None: every
    /// brush. An editing aid: the game may paint any cell (`SignalMail::paint`).
    pub sets: Vec<String>,
    pub _dim: PhantomData<fn() -> D>,
}

/// A 3D grid of voxel brushes.
pub type VoxelGrid = Grid<Voxels>;
/// A 2D grid of pixel brushes (docs/design/2d.md).
pub type PixelGrid = Grid<Pixels>;

// By hand, not derived: a derive would ask `D` itself to be Clone, Debug…
impl<D: Dim> Clone for Grid<D> {
    fn clone(&self) -> Self {
        Self { cell: self.cell, palette: self.palette.clone(), cells: self.cells.clone(), channels: self.channels.clone(), sets: self.sets.clone(), _dim: PhantomData }
    }
}

impl<D: Dim> PartialEq for Grid<D> {
    fn eq(&self, other: &Self) -> bool {
        self.cell == other.cell
            && self.palette == other.palette
            && self.cells == other.cells
            && self.channels == other.channels
            && self.sets == other.sets
    }
}

impl<D: Dim> std::fmt::Debug for Grid<D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct(D::COMPONENT)
            .field("cell", &self.cell)
            .field("palette", &self.palette)
            .field("cells", &self.cells.len())
            .field("channels", &self.channels.iter().map(|(name, c)| (name, c.kind())).collect::<Vec<_>>())
            .field("sets", &self.sets)
            .finish()
    }
}

impl Default for VoxelGrid {
    fn default() -> Self {
        Self::new(Vec3::ONE, UVec3::splat(16))
    }
}

impl Default for PixelGrid {
    fn default() -> Self {
        Self::new(Vec2::ONE, UVec2::splat(32))
    }
}

impl<D: Dim> Component for Grid<D> {}

impl VoxelGrid {
    /// Empty: cells of `cell`, chunks of `chunk` cells.
    pub fn new(cell: Vec3, chunk: UVec3) -> Self {
        Self::kept(cell, chunk)
    }

    /// The first painted cell along the ray from `origin` along `direction`
    /// (the grid's entity's space; `t` in `direction`'s lengths), within
    /// `max_cells` cells crossed: a 3D DDA (Amanatides & Woo), from cell to
    /// cell across the nearest boundary. `normal`: the face it entered by
    /// (zero if the ray starts inside it).
    pub fn raycast(&self, origin: Vec3, direction: Vec3, max_cells: u32) -> Option<VoxelHit> {
        let (p, d) = (origin / self.cell, direction / self.cell);
        if !p.is_finite() || !d.is_finite() || d == Vec3::ZERO {
            return None;
        }
        let mut cell = p.floor().as_ivec3();
        let step = IVec3::new(sign(d.x), sign(d.y), sign(d.z));
        // How far along the ray the next boundary is on each axis, and the
        // distance between boundaries.
        let boundary = |axis: usize| -> f32 {
            match step[axis] {
                1 => (cell[axis] as f32 + 1.0 - p[axis]) / d[axis],
                -1 => (cell[axis] as f32 - p[axis]) / d[axis],
                _ => f32::INFINITY,
            }
        };
        let mut next = Vec3::new(boundary(0), boundary(1), boundary(2));
        let delta = Vec3::new(1.0 / d.x.abs(), 1.0 / d.y.abs(), 1.0 / d.z.abs());
        let (mut normal, mut t) = (IVec3::ZERO, 0.0);
        for _ in 0..max_cells {
            if self.cells.get(cell) != 0 {
                return Some(VoxelHit { cell, normal, t });
            }
            let axis = if next.x <= next.y && next.x <= next.z { 0 } else if next.y <= next.z { 1 } else { 2 };
            t = next[axis];
            cell[axis] += step[axis];
            next[axis] += delta[axis];
            normal = IVec3::ZERO;
            normal[axis] = -step[axis];
        }
        None
    }

    /// Where the ray from `origin` along `direction` meets the grid's floor
    /// (the bottom of layer 0, y = 0 in its space) ahead: the cell of layer
    /// 0 there, and how far (`t`). Painting on an empty grid starts here.
    pub fn floor_cell(&self, origin: Vec3, direction: Vec3) -> Option<(IVec3, f32)> {
        let t = -origin.y / direction.y;
        let at = (origin + direction * t) / self.cell;
        (t > 0.0 && at.is_finite()).then(|| (IVec3::new(at.x.floor() as i32, 0, at.z.floor() as i32), t))
    }
}

impl PixelGrid {
    /// Empty: cells of `cell`, chunks of `chunk` cells.
    pub fn new(cell: Vec2, chunk: UVec2) -> Self {
        Self::kept(cell.extend(1.0), chunk.extend(1))
    }

    /// Where the ray from `origin` along `direction` (the grid's entity's
    /// space) meets the grid's plane (z = 0), ahead: the cell there, and
    /// how far (`t`, in `direction`'s lengths). Painting picks cells so.
    pub fn plane_cell(&self, origin: Vec3, direction: Vec3) -> Option<(IVec2, f32)> {
        let t = -origin.z / direction.z;
        let at = (origin + direction * t) / self.cell;
        (t > 0.0 && at.is_finite()).then(|| (IVec2::new(at.x.floor() as i32, at.y.floor() as i32), t))
    }
}

impl<D: Dim> Grid<D> {
    /// Empty, from the kept forms of its sizes.
    fn kept(cell: Vec3, chunk: UVec3) -> Self {
        Self { cell, palette: Arc::default(), cells: Arc::new(VoxelCells::new(chunk)), channels: Arc::default(), sets: Vec::new(), _dim: PhantomData }
    }

    /// A cell's size.
    pub fn cell_size(&self) -> D::Size {
        D::size_from3(self.cell)
    }

    /// Painted in the editor with the brushes of `set` (and any others given).
    pub fn with_set(mut self, set: &str) -> Self {
        if !self.sets.iter().any(|s| s == set) {
            self.sets.push(set.to_owned());
        }
        self
    }

    /// Whether the editor may paint it with `kind`, in the sets `kind_sets`
    /// (its brush type's): yes if the grid names no sets or shares one.
    pub fn allows(&self, kind_sets: &[String]) -> bool {
        self.sets.is_empty() || self.sets.iter().any(|s| kind_sets.contains(s))
    }

    /// With `kind` as number `id`.
    pub fn with_kind(mut self, id: u32, kind: &str) -> Self {
        Arc::make_mut(&mut self.palette).set(id, kind);
        self
    }

    /// Paint `cell` with `id` (0: erase).
    pub fn paint(&mut self, cell: D::Cell, id: u32) -> &mut Self {
        Arc::make_mut(&mut self.cells).set(D::to3(cell), id);
        self
    }

    /// `cell`'s palette number (0: empty).
    pub fn get(&self, cell: D::Cell) -> u32 {
        self.cells.get(D::to3(cell))
    }

    /// `cell`'s value in the channel `name` (0 where none was given); none
    /// if there's no such channel, or it's of another type. `brush` is the
    /// palette numbers, a `u32` channel.
    pub fn value<T: ChannelValue>(&self, name: &str, cell: D::Cell) -> Option<T> {
        if name == BRUSH {
            return (T::KIND == u32::KIND).then(|| T::from_words([self.get(cell), 0, 0, 0]));
        }
        self.channels.get(name)?.get(D::to3(cell))
    }

    /// Give `cell` a value in the channel `name`, made if it's new. Its brush
    /// and those near it run again, as when it's painted. Refused (`false`) if
    /// the channel is of another type.
    pub fn set_value<T: ChannelValue>(&mut self, name: &str, cell: D::Cell, value: T) -> bool {
        if name == BRUSH {
            let fits = T::KIND == u32::KIND;
            if fits {
                self.paint(cell, value.to_words()[0]);
            }
            return fits;
        }
        match self.channels.get(name).map(|channel| channel.get::<T>(D::to3(cell))) {
            Some(None) => return false,
            // As it was: the channels stay shared.
            Some(Some(was)) if was.to_words() == value.to_words() => return true,
            _ => {}
        }
        let chunk = self.cells.chunk_size();
        let channels = Arc::make_mut(&mut self.channels);
        channels.entry(name.into()).or_insert_with(|| GridChannel::new(T::KIND, chunk)).set(D::to3(cell), value)
    }

    /// The chunks with a painted cell or a value in a channel, in coordinate order.
    pub fn chunks(&self) -> Vec<IVec3> {
        let mut chunks = self.cells.chunks();
        chunks.extend(self.channels.values().flat_map(GridChannel::chunks));
        chunks.sort_by_key(|c| c.to_array());
        chunks.dedup();
        chunks
    }

    /// The cells whose value in some channel (but `brush`) was another in `before`.
    pub(super) fn values_changed_from(&self, before: &Self) -> BTreeSet<[i32; 3]> {
        changed_cells(&before.channels, &self.channels)
    }

    /// The type painted at `cell`, if any.
    pub fn kind_at(&self, cell: D::Cell) -> Option<&Arc<str>> {
        self.palette.kind(self.get(cell))
    }

    /// Every painted cell and its number, chunk by chunk.
    pub fn painted(&self) -> impl Iterator<Item = (D::Cell, u32)> + '_ {
        self.cells.painted().map(|(c, id)| (D::from3(c), id))
    }

    /// Where `cell`'s corner is, in the grid's entity's space.
    pub fn corner(&self, cell: D::Cell) -> Vec3 {
        D::to3(cell).as_vec3() * self.cell
    }

    /// Where `cell`'s middle is, in the grid's entity's space (a pixel's:
    /// on the plane, z = 0).
    pub fn centre(&self, cell: D::Cell) -> Vec3 {
        let mut at = (D::to3(cell).as_vec3() + 0.5) * self.cell;
        if D::AXES == 2 {
            at.z = 0.0;
        }
        at
    }

    /// `kind`'s number in the palette, given the next free one if it has
    /// none yet.
    pub fn id_for(&mut self, kind: &str) -> u32 {
        if let Some(id) = self.palette.id_of(kind) {
            return id;
        }
        let id = self.palette.iter().map(|(id, _)| id).max().unwrap_or(0) + 1;
        Arc::make_mut(&mut self.palette).set(id, kind);
        id
    }

    /// Its cells as its file writes them (`cells = "..."`'s string).
    pub fn cells_text(&self) -> String {
        self.cells.encode()
    }

    /// Its palette as its file writes it, an inline table: `{ 1 = "block" }`.
    pub fn palette_text(&self) -> String {
        let kinds: Vec<String> = self.palette.iter().map(|(id, kind)| format!("{id} = {}", toml::Value::from(kind.to_string()))).collect();
        if kinds.is_empty() { "{}".to_owned() } else { format!("{{ {} }}", kinds.join(", ")) }
    }
}

/// What [`VoxelGrid::raycast`] hit: a painted cell, the face the ray came
/// in by (its outward normal; zero if it started inside), how far.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VoxelHit {
    pub cell: IVec3,
    pub normal: IVec3,
    pub t: f32,
}

fn sign(x: f32) -> i32 {
    if x > 0.0 {
        1
    } else if x < 0.0 {
        -1
    } else {
        0
    }
}

/// A [`Grid`] as a file writes it: `cell` and `chunk` have as many numbers
/// as the grid has axes (unset: 1s, and 16 or 32 per axis).
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct GridFile {
    #[serde(default)]
    cell: Option<Vec<f32>>,
    #[serde(default)]
    chunk: Option<Vec<u32>>,
    #[serde(default)]
    palette: BTreeMap<String, String>,
    #[serde(default)]
    cells: String,
    /// Not written when there are none: most grids.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    channels: BTreeMap<String, ChannelFile>,
    /// Always written, so Properties offers it (an empty list: every brush).
    #[serde(default)]
    sets: Vec<String>,
}

impl<D: Dim> Grid<D> {
    fn from_file(file: GridFile) -> Result<Self, String> {
        let axes = D::AXES;
        let numbers = |name: &str, given: Option<usize>| match given {
            Some(n) if n != axes => Err(format!("{name}: {n} numbers (a {} has {axes})", D::COMPONENT)),
            _ => Ok(()),
        };
        numbers("cell", file.cell.as_ref().map(Vec::len))?;
        numbers("chunk", file.chunk.as_ref().map(Vec::len))?;
        let mut cell = [1.0f32; 3];
        for (i, v) in file.cell.iter().flatten().enumerate() {
            cell[i] = *v;
        }
        let cell = Vec3::from_array(cell);
        if !cell.is_finite() || cell.min_element() <= 0.0 {
            return Err(format!("cell: {cell} (each part above 0)"));
        }
        let mut chunk = if axes == 2 { [32, 32, 1] } else { [16; 3] };
        for (i, v) in file.chunk.iter().flatten().enumerate() {
            chunk[i] = *v;
        }
        let chunk = D::chunk3(chunk);
        if chunk.min_element() == 0 || chunk.max_element() > MAX_CHUNK {
            return Err(format!("chunk: {chunk} (each part 1 to {MAX_CHUNK})"));
        }
        let mut palette = BrushSet::new();
        for (id, kind) in &file.palette {
            match id.parse::<u32>() {
                Ok(0) | Err(_) => return Err(format!("palette: `{id}` isn't a number above 0")),
                Ok(id) => palette.set(id, kind),
            }
        }
        let cells = VoxelCells::decode(&file.cells, chunk)?;
        if axes == 2 && cells.painted().any(|(c, _)| c.z != 0) {
            return Err("cells: a pixel grid's cells are all at z = 0".into());
        }
        let mut channels = GridChannels::new();
        for (name, channel) in &file.channels {
            let channel = channel.read(name, chunk)?;
            if axes == 2 && channel.cells().any(|c| c.z != 0) {
                return Err(format!("channels: `{name}`: a pixel grid's cells are all at z = 0"));
            }
            channels.insert(name.as_str().into(), channel);
        }
        Ok(Self { cell, palette: Arc::new(palette), cells: Arc::new(cells), channels: Arc::new(channels), sets: file.sets, _dim: PhantomData })
    }

    fn to_file(&self) -> GridFile {
        let axes = D::AXES;
        GridFile {
            cell: Some(self.cell.to_array()[..axes].to_vec()),
            chunk: Some(self.cells.chunk_size().to_array()[..axes].to_vec()),
            palette: self.palette.iter().map(|(id, kind)| (id.to_string(), kind.to_string())).collect(),
            cells: self.cells.encode(),
            channels: self.channels.iter().map(|(name, channel)| (name.to_string(), ChannelFile::of(channel))).collect(),
            sets: self.sets.clone(),
        }
    }
}

impl<D: Dim> Serialize for Grid<D> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.to_file().serialize(serializer)
    }
}

impl<'de, D: Dim> Deserialize<'de> for Grid<D> {
    fn deserialize<De: serde::Deserializer<'de>>(deserializer: De) -> Result<Self, De::Error> {
        Self::from_file(GridFile::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ray_finds_the_first_painted_cell_and_the_face_it_came_in_by() {
        let mut grid = VoxelGrid::new(Vec3::ONE, UVec3::splat(8));
        grid.paint(IVec3::new(3, 0, 0), 1).paint(IVec3::new(5, 0, 0), 1).paint(IVec3::new(-2, 4, 9), 1);
        // Along +X from the left: cell 3, in by its -X face, 2.5 along.
        let hit = grid.raycast(Vec3::new(0.5, 0.5, 0.5), Vec3::X, 64).expect("a hit");
        assert_eq!((hit.cell, hit.normal), (IVec3::new(3, 0, 0), IVec3::NEG_X));
        assert!((hit.t - 2.5).abs() < 1e-5, "{}", hit.t);
        // From the right, along -X: cell 5 first, by its +X face.
        let hit = grid.raycast(Vec3::new(9.5, 0.5, 0.5), Vec3::NEG_X, 64).unwrap();
        assert_eq!((hit.cell, hit.normal), (IVec3::new(5, 0, 0), IVec3::X));
        // Down onto it from above, slanted: by its top.
        let hit = grid.raycast(Vec3::new(3.2, 6.0, 0.6), Vec3::new(0.05, -1.0, -0.05), 64).unwrap();
        assert_eq!((hit.cell, hit.normal), (IVec3::new(3, 0, 0), IVec3::Y));
        // In negative cells, any direction, larger cells: the far one found.
        let big = VoxelGrid { cell: Vec3::splat(2.0), ..grid.clone() };
        let hit = big.raycast(Vec3::new(-3.0, 9.0, 30.0), Vec3::new(0.0, 0.0, -1.0), 64).unwrap();
        assert_eq!((hit.cell, hit.normal), (IVec3::new(-2, 4, 9), IVec3::Z));
        assert!((hit.t - 10.0).abs() < 1e-4, "{}", hit.t);
        // Started inside: no face.
        assert_eq!(grid.raycast(Vec3::new(3.5, 0.5, 0.5), Vec3::Y, 8).unwrap().normal, IVec3::ZERO);
        // Nothing that way, or too far.
        assert_eq!(grid.raycast(Vec3::new(0.5, 0.5, 0.5), Vec3::NEG_X, 64), None);
        assert_eq!(grid.raycast(Vec3::new(0.5, 0.5, 0.5), Vec3::X, 2), None);
        assert_eq!(grid.raycast(Vec3::ZERO, Vec3::ZERO, 64), None);
        // The floor under a ray from above.
        assert_eq!(grid.floor_cell(Vec3::new(1.5, 4.0, -2.5), Vec3::new(0.0, -2.0, 0.0)), Some((IVec3::new(1, 0, -3), 2.0)));
        assert_eq!(grid.floor_cell(Vec3::new(1.5, 4.0, -2.5), Vec3::Y), None, "looking up");
    }

    #[test]
    fn a_new_kind_gets_the_next_number_and_the_palette_reads_as_a_file_writes_it() {
        let mut grid = VoxelGrid::new(Vec3::ONE, UVec3::splat(8)).with_kind(1, "block").with_kind(4, "wall");
        assert_eq!(grid.id_for("wall"), 4);
        assert_eq!(grid.id_for("crate"), 5);
        assert_eq!(grid.palette_text(), r#"{ 1 = "block", 4 = "wall", 5 = "crate" }"#);
        grid.paint(IVec3::ONE, 5);
        let text = format!("palette = {}\ncells = \"{}\"\n", grid.palette_text(), grid.cells_text());
        let read: VoxelGrid = toml::from_str(&format!("chunk = [8, 8, 8]\n{text}")).unwrap();
        assert_eq!(read.kind_at(IVec3::ONE).map(|k| &**k), Some("crate"));
    }

    #[test]
    fn cells_paint_anywhere_and_chunks_come_and_go() {
        let mut cells = VoxelCells::new(UVec3::new(4, 2, 4));
        assert_eq!(cells.set(IVec3::new(-5, 3, 100), 7), 0);
        assert_eq!(cells.get(IVec3::new(-5, 3, 100)), 7);
        assert_eq!(cells.chunk_of(IVec3::new(-5, 3, 100)), IVec3::new(-2, 1, 25));
        assert_eq!(cells.chunks().len(), 1);
        cells.set(IVec3::new(-5, 3, 100), 0);
        assert!(cells.is_empty(), "its last cell erased, the chunk goes");
        assert_eq!(cells.set(IVec3::ZERO, 0), 0, "erasing nothing makes no chunk");
        assert!(cells.is_empty());
    }

    #[test]
    fn the_binary_form_reads_back_and_is_the_same_for_the_same_cells() {
        let mut a = VoxelCells::new(UVec3::new(8, 4, 8));
        for x in -3..20 {
            a.set(IVec3::new(x, 0, 2), 1);
        }
        a.set(IVec3::new(5, -1, -9), 3);
        let text = a.encode();
        let b = VoxelCells::decode(&text, UVec3::new(8, 4, 8)).unwrap();
        assert_eq!(a, b);
        assert_eq!(b.encode(), text, "stable");
        // Another chunk size: the same cells, re-chunked.
        let c = VoxelCells::decode(&text, UVec3::new(3, 3, 3)).unwrap();
        assert_eq!(c.painted().collect::<HashMap<_, _>>(), a.painted().collect::<HashMap<_, _>>());
        assert_eq!(VoxelCells::decode("", UVec3::ONE).unwrap().len(), 0);
        // Broken: errors, not panics.
        assert!(VoxelCells::decode("not base64!", UVec3::ONE).is_err());
        assert!(VoxelCells::decode(&text[..text.len() / 2], UVec3::ONE).is_err());
        let newer = base64::engine::general_purpose::STANDARD.encode([9u8]);
        assert!(VoxelCells::decode(&newer, UVec3::ONE).unwrap_err().contains("version 9"));
    }

    #[test]
    fn changes_list_what_differs_and_skip_shared_chunks() {
        let mut a = VoxelCells::new(UVec3::splat(4));
        a.set(IVec3::new(0, 0, 0), 1);
        a.set(IVec3::new(9, 0, 0), 2);
        let mut b = a.clone();
        b.set(IVec3::new(1, 0, 0), 1);
        b.set(IVec3::new(9, 0, 0), 0);
        assert_eq!(b.changes_from(&a), [(IVec3::new(1, 0, 0), 0, 1), (IVec3::new(9, 0, 0), 2, 0)]);
        assert!(a.changes_from(&a.clone()).is_empty());
        let other = b.rechunked(UVec3::splat(3));
        assert!(other.changes_from(&b).is_empty(), "another chunk size, the same cells");
    }

    #[test]
    fn a_grid_reads_and_writes_as_a_file_does() {
        let grid = VoxelGrid::new(Vec3::new(1.0, 0.5, 1.0), UVec3::new(32, 8, 32)).with_kind(1, "wall").with_kind(2, "crate");
        let mut grid = grid;
        grid.paint(IVec3::new(2, 0, 3), 2);
        let text = toml::to_string(&grid).unwrap();
        let back: VoxelGrid = toml::from_str(&text).unwrap();
        assert_eq!(back, grid, "{text}");
        assert_eq!(back.kind_at(IVec3::new(2, 0, 3)).map(|k| &**k), Some("crate"));
        let bad: Result<VoxelGrid, _> = toml::from_str("palette = { 0 = \"wall\" }");
        assert!(bad.is_err());
        let bad: Result<VoxelGrid, _> = toml::from_str("chunk = [0, 1, 1]");
        assert!(bad.is_err());
    }
    #[test]
    fn channels_read_and_write_as_a_file_does_and_are_rechunked() {
        let mut grid = VoxelGrid::new(Vec3::ONE, UVec3::new(8, 4, 8)).with_kind(1, "wall");
        grid.paint(IVec3::ONE, 1);
        assert!(!toml::to_string(&grid).unwrap().contains("channels"), "none: written as before there were any");
        let far = IVec3::new(-20, 3, 9);
        assert!(grid.set_value("height", IVec3::ONE, 2.5f32));
        assert!(grid.set_value("height", far, -1.0f32), "where nothing is painted too");
        assert!(grid.set_value("tint", IVec3::ONE, Vec3::new(1.0, 0.0, 0.5)));
        let text = toml::to_string(&grid).unwrap();
        let back: VoxelGrid = toml::from_str(&text).unwrap();
        assert_eq!(back, grid, "{text}");
        assert_eq!(toml::to_string(&back).unwrap(), text, "stable");
        // Another chunk size in the file: the same values, re-chunked.
        let other = text.replace("chunk = [8, 4, 8]", "chunk = [3, 3, 3]");
        assert_ne!(other, text);
        let other: VoxelGrid = toml::from_str(&other).unwrap();
        assert_eq!(other.value::<f32>("height", far), Some(-1.0));
        assert_eq!(other.value::<Vec3>("tint", IVec3::ONE), Some(Vec3::new(1.0, 0.0, 0.5)));
        assert!(other.values_changed_from(&grid).is_empty());
        assert_eq!(other.chunks(), [IVec3::ZERO, IVec3::new(-7, 1, 3)].into_iter().rev().collect::<Vec<_>>());
    }

    #[test]
    fn a_channel_is_of_one_type_and_brush_is_the_cells() {
        let mut grid = VoxelGrid::default().with_kind(1, "wall");
        assert_eq!(grid.value::<f32>("height", IVec3::ZERO), None, "no such channel");
        assert!(grid.set_value("height", IVec3::ZERO, 1.0f32));
        assert!(!grid.set_value("height", IVec3::ZERO, 1u32), "refused");
        assert_eq!(grid.value::<u32>("height", IVec3::ZERO), None);
        assert_eq!(grid.value::<f32>("height", IVec3::X), Some(0.0), "never given one");
        assert!(grid.set_value("brush", IVec3::ZERO, 1u32));
        assert!(!grid.set_value("brush", IVec3::ZERO, 1.0f32));
        assert_eq!((grid.get(IVec3::ZERO), grid.value::<u32>("brush", IVec3::ZERO)), (1, Some(1)));
        // The same value again leaves the channels shared, so nothing is compared.
        let before = grid.clone();
        assert!(grid.set_value("height", IVec3::ZERO, 1.0f32));
        assert!(Arc::ptr_eq(&grid.channels, &before.channels));
    }

    #[test]
    fn a_broken_channel_is_an_error() {
        let read = |channel: &str| toml::from_str::<PixelGrid>(&format!("channels.{channel}")).map_err(|e| e.to_string());
        assert!(read(r#"height = { type = "f32" }"#).is_ok());
        assert!(read(r#"height = { type = "mat4" }"#).unwrap_err().contains("no type `mat4`"));
        assert!(read(r#"height = { type = "vec2", values = [""] }"#).unwrap_err().contains("1 values"));
        assert!(read(r#"height = { type = "f32", values = ["not base64!"] }"#).is_err());
        assert!(read(r#"brush = { type = "u32" }"#).unwrap_err().contains("`cells`"));
        let mut deep = VoxelCells::new(UVec3::splat(4));
        deep.set(IVec3::Z, 1);
        assert!(read(&format!(r#"height = {{ type = "f32", values = ["{}"] }}"#, deep.encode())).unwrap_err().contains("z = 0"));
    }
}
