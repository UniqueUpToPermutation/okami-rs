//! Brushes made in content (docs/design/content-brushes.md): a grid's
//! `sets` may name a generator's `brushes` output
//! (`platformer.gen.toml#tiles.brushes`), whose brushes are tiles given a
//! name, a **brush type** and properties. A brush type is the game's Rust
//! (or the engine's: `sprite`, `collider`), registered with the struct its
//! properties are read as ([`VoxelTypes::content_type_of`],
//! [`Game::pixel_brush_type`](crate::Game::pixel_brush_type)).
//!
//! The collector hands [`ContentBrushes`] every event whose kind no Rust
//! brush has; it loads the sets the event's grid names, finds the brush
//! the kind names, and calls its type. Events wait (in order) while their
//! grid's sets load.

use std::{
    any::Any,
    collections::{HashMap, HashSet},
    sync::Arc,
};

use glam::{Vec2, Vec4};
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::Entity;
use okami_visual::{
    Transform,
    okami_asset::{
        ContentPort, LoadState, Material, Resource,
        import::{BrushSet, ContentBrush, Neighbour, TileVariant},
        registry,
    },
    sprite::SpriteDraw,
};
use serde::de::DeserializeOwned;

use super::{BrushEvent, BrushEvents, Change, Dim, Grid, MadeEntity, Pixels, VoxelMade};
use crate::Collider2D;

/// One content brush's tile, as its type is given it: the brush (its
/// name, number and place in the texture) and its set (what draws it).
#[derive(Clone, Copy)]
pub struct Tile<'a> {
    pub brush: &'a ContentBrush,
    pub set: &'a BrushSet,
}

impl Tile<'_> {
    /// Its number in the tileset, from the top left, row by row.
    pub fn number(&self) -> u32 {
        self.brush.tile
    }

    /// Its place in the texture, `[u0, v0, u1, v1]`: a sprite's `uv_rect`.
    pub fn uv_rect(&self) -> [f32; 4] {
        self.brush.uv_rect
    }

    /// What draws it: the set's material (`None`: it names none).
    pub fn material(&self) -> Option<&Resource<Material>> {
        self.set.material.as_ref()
    }

    /// A sprite of the cell's size at its centre, facing the camera (+Z),
    /// showing the tile: an entity named `tile`. `None` if the set names
    /// no material.
    pub fn sprite(&self, event: &BrushEvent<Pixels>) -> Option<MadeEntity> {
        self.tinted(event, Vec4::ONE)
    }

    /// As [`sprite`](Self::sprite), its colour `color` (linear RGBA,
    /// multiplied in).
    pub fn tinted(&self, event: &BrushEvent<Pixels>, color: Vec4) -> Option<MadeEntity> {
        self.showing(event, color, self.uv_rect())
    }

    /// As [`tinted`](Self::tinted), showing the part `uv_rect` of the
    /// texture instead (one of its brush's [variants](ContentBrush::variants)).
    pub fn showing(&self, event: &BrushEvent<Pixels>, color: Vec4, uv_rect: [f32; 4]) -> Option<MadeEntity> {
        let sprite = SpriteDraw::new(self.material()?.clone())
            .with_size(event.now.cell_size())
            .with_anchor(Vec2::splat(0.5))
            .with_uv_rect(uv_rect)
            .with_color(color);
        Some(MadeEntity::new("tile").with(Transform::from_translation(event.now.centre(event.cell))).with(sprite))
    }
}

/// What a content brush type makes for a cell: from its brush's
/// properties (TOML, read as the type's struct), its tile and the event
/// (`None`: keep what it made, the answer to a neighbour's change it
/// doesn't care about); an error if the properties don't read.
pub type ContentFn<D> =
    Arc<dyn Fn(&toml::Table, &Tile<'_>, &BrushEvent<D>) -> Result<Option<Vec<MadeEntity>>, String> + Send + Sync>;

/// The properties read as `P` (its default when there are none).
fn read_props<P: DeserializeOwned + Default>(properties: &toml::Table) -> Result<P, String> {
    if properties.is_empty() {
        return Ok(P::default());
    }
    toml::Value::Table(properties.clone()).try_into().map_err(|err: toml::de::Error| err.message().to_owned())
}

/// `make` as a [`ContentFn`]: the properties read as `P` first; made
/// when its cell is painted, kept while its neighbours change.
pub(super) fn content_fn<D: Dim, P: DeserializeOwned + Default + 'static>(
    make: impl Fn(&P, &Tile<'_>, &BrushEvent<D>) -> Vec<MadeEntity> + Send + Sync + 'static,
) -> Arc<dyn Any + Send + Sync> {
    let made: ContentFn<D> = Arc::new(move |properties, tile, event| {
        if matches!(event.change, Change::NeighbourChanged { .. }) {
            return Ok(None);
        }
        Ok(Some(make(&read_props::<P>(properties)?, tile, event)))
    });
    Arc::new(made)
}

/// A content brush type as an editor sees it: its name, the grids it's
/// for (`pixels`, `voxels`) and its properties' defaults (`P::default()`).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ContentTypeInfo {
    pub name: String,
    pub grid: String,
    pub properties: toml::Table,
}

/// `P::default()` as a table (empty if it isn't one).
pub(super) fn defaults_of<P: serde::Serialize + Default>() -> toml::Table {
    toml::Table::try_from(P::default()).unwrap_or_default()
}

/// The content brush types of the game the sim module was last
/// configured with (set by it, once its game registered them): what
/// `OKAMI_DESCRIBE=brush_types` says.
static REGISTERED: std::sync::Mutex<Vec<ContentTypeInfo>> = std::sync::Mutex::new(Vec::new());

/// What [`REGISTERED`] holds.
pub fn registered_content_types() -> Vec<ContentTypeInfo> {
    REGISTERED.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// Record the game's content brush types (the sim module, configured).
pub(crate) fn note_content_types(types: Vec<ContentTypeInfo>) {
    *REGISTERED.lock().unwrap_or_else(|p| p.into_inner()) = types;
}

/// The engine's `sprite` type's properties: the tile tinted by `color`.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SpriteBrush {
    /// Linear RGBA, multiplied in (white: as drawn).
    pub color: [f32; 4],
}

impl Default for SpriteBrush {
    fn default() -> Self {
        Self { color: [1.0; 4] }
    }
}

/// The engine's `collider` type's properties: the tile and a box the
/// size of its cell (a [`Collider2D`]), on `layers`, hitting `mask`.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ColliderBrush {
    pub color: [f32; 4],
    pub layers: u32,
    pub mask: u32,
}

impl Default for ColliderBrush {
    fn default() -> Self {
        let solid = Collider2D::default();
        Self { color: [1.0; 4], layers: solid.layers, mask: solid.mask }
    }
}

/// The engine's `surface` type's properties: as a
/// [`collider`](ColliderBrush)'s. A surface shows its brush's
/// [variant](ContentBrush::variants) whose surroundings hold (the one
/// naming the most neighbours; a tie, the lower tile), its own tile if
/// none does: ground's corners and edges, dirt under what's on it. A
/// neighbour is filled when a solid brush (`collider`, `surface`) of the
/// same set is painted there.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct SurfaceBrush {
    pub color: [f32; 4],
    pub layers: u32,
    pub mask: u32,
}

impl Default for SurfaceBrush {
    fn default() -> Self {
        let solid = ColliderBrush::default();
        Self { color: solid.color, layers: solid.layers, mask: solid.mask }
    }
}

/// The brush types whose cells fill a surface's neighbours.
const SOLID: [&str; 2] = ["collider", "surface"];

/// The tile (its part `uv_rect`), tinted, and a box the size of the cell
/// on `layers`, hitting `mask`: what `collider` and `surface` make.
fn solid_tile(tile: &Tile<'_>, uv_rect: [f32; 4], event: &BrushEvent<Pixels>, color: [f32; 4], layers: u32, mask: u32) -> Vec<MadeEntity> {
    let solid = Collider2D::rect(event.now.cell_size()).with_layers(layers).with_mask(mask);
    match tile.showing(event, Vec4::from_array(color), uv_rect) {
        Some(sprite) => vec![sprite.with(solid)],
        None => vec![MadeEntity::new("tile").with(Transform::from_translation(event.now.centre(event.cell))).with(solid)],
    }
}

/// Whether the kind `kind` is a solid brush of `set`.
fn is_solid(set: &BrushSet, kind: Option<&Arc<str>>) -> bool {
    kind.and_then(|k| set.brush(k)).is_some_and(|b| SOLID.contains(&&*b.kind))
}

/// `surface`: made again when a neighbour becomes solid or stops being.
fn surface() -> Arc<dyn Any + Send + Sync> {
    let made: ContentFn<Pixels> = Arc::new(|properties, tile, event| {
        if let Change::NeighbourChanged { at, was, now } = event.change {
            let d = at - event.cell;
            let near = d.x.abs() <= 1 && d.y.abs() <= 1;
            let palette = &event.now.palette;
            let flipped = is_solid(tile.set, palette.kind(was)) != is_solid(tile.set, palette.kind(now));
            if tile.brush.variants.is_empty() || !near || !flipped {
                return Ok(None);
            }
        }
        let p: SurfaceBrush = read_props(properties)?;
        Ok(Some(solid_tile(tile, surface_shows(tile, event), event, p.color, p.layers, p.mask)))
    });
    Arc::new(made)
}

/// The part of the texture a `surface` shows: its best variant's, or its
/// own tile's.
fn surface_shows(tile: &Tile<'_>, event: &BrushEvent<Pixels>) -> [f32; 4] {
    let filled = |n: Neighbour| {
        let (x, y) = n.offset();
        is_solid(tile.set, event.kind_at(event.cell + glam::IVec2::new(x, y)))
    };
    let holds = |v: &&TileVariant| v.when.iter().all(|&(n, f)| filled(n) == f);
    // The most neighbours named; of those, the first (lowest tile).
    let best = tile.brush.variants.iter().filter(holds).fold(None::<&TileVariant>, |best, v| match best {
        Some(b) if b.when.len() >= v.when.len() => Some(b),
        _ => Some(v),
    });
    best.map_or(tile.uv_rect(), |v| v.uv_rect)
}

/// One of the engine's content brush types: its name, make, defaults and
/// reach (the cells around it whose changes it hears).
pub(super) type EngineType = (&'static str, Arc<dyn Any + Send + Sync>, toml::Table, u32);

/// The engine's pixel brush types: `sprite`, `collider` and `surface`.
pub(super) fn engine_types() -> [EngineType; 3] {
    [
        (
            "sprite",
            content_fn::<Pixels, SpriteBrush>(|p, tile, event| tile.tinted(event, Vec4::from_array(p.color)).into_iter().collect()),
            defaults_of::<SpriteBrush>(),
            0,
        ),
        (
            "collider",
            content_fn::<Pixels, ColliderBrush>(|p, tile, event| solid_tile(tile, tile.uv_rect(), event, p.color, p.layers, p.mask)),
            defaults_of::<ColliderBrush>(),
            0,
        ),
        ("surface", surface(), defaults_of::<SurfaceBrush>(), 1),
    ]
}

/// Makes what content brushes make (see the [module docs](self)): a block
/// per dimension, after the collector.
#[derive(Ports)]
pub struct ContentBrushes<D: Dim> {
    #[input(requests = D::EVENTS)]
    pub events: In<BrushEvents<D>>,
    #[output]
    pub made: Out<VoxelMade>,
    types: HashMap<Arc<str>, ContentFn<D>>,
    port: Option<ContentPort<BrushSet>>,
    /// The sets loaded or loading, by the path a grid names.
    #[state]
    sets: HashMap<String, Resource<BrushSet>>,
    /// Events whose grid's sets are still loading, in order.
    #[state]
    waiting: Vec<BrushEvent<D>>,
    /// Each grid as last heard of: a waiting create of a cell painted
    /// over since is dropped.
    #[state]
    latest: HashMap<Entity, Grid<D>>,
    #[state]
    warned: HashSet<String>,
}

impl<D: Dim> ContentBrushes<D> {
    /// With the content brush types of `D` (`types`: [`ContentFn<D>`]s),
    /// loading sets through `port` (none: content brushes make nothing).
    pub fn new(types: impl IntoIterator<Item = (Arc<str>, Arc<dyn Any + Send + Sync>)>, port: Option<ContentPort<BrushSet>>) -> Self {
        let types = types.into_iter().filter_map(|(name, f)| f.downcast_ref::<ContentFn<D>>().map(|f| (name, f.clone()))).collect();
        Self {
            events: In::default(),
            made: Out::default(),
            types,
            port,
            sets: HashMap::new(),
            waiting: Vec::new(),
            latest: HashMap::new(),
            warned: HashSet::new(),
        }
    }

    fn warn(&mut self, key: String, message: impl FnOnce() -> String) {
        if self.warned.insert(key) {
            log::warn!("{}: {}", D::COMPONENT, message());
        }
    }

    /// The grid's content sets (those naming a part: `file#gen.out`),
    /// requested if new; `None` while any is loading.
    fn sets_of(&mut self, grid: &Grid<D>) -> Option<Vec<Resource<BrushSet>>> {
        let mut out = Vec::new();
        for path in grid.sets.iter().filter(|s| s.contains('#')) {
            let resource = match self.sets.get(path) {
                Some(r) => r.clone(),
                None => {
                    let Some(port) = &self.port else {
                        let path = path.clone();
                        self.warn(format!("port {path}"), || format!("brush set `{path}`: nothing loads brush sets here"));
                        continue;
                    };
                    let r = registry().load(port, path);
                    self.sets.insert(path.clone(), r.clone());
                    r
                }
            };
            match resource.state() {
                LoadState::Pending => return None,
                LoadState::Loaded => out.push(resource),
                LoadState::Failed => {
                    let why = resource.error().unwrap_or_default().to_owned();
                    let path = path.clone();
                    self.warn(format!("failed {path}"), || format!("brush set `{path}` didn't load: {why}"));
                }
            }
        }
        Some(out)
    }

    /// Make what `event` makes, if its sets have loaded (else `false`).
    fn make(&mut self, event: &BrushEvent<D>, made: &mut VoxelMade) -> bool {
        let Some(sets) = self.sets_of(&event.now) else { return false };
        let kind = &event.kind;
        let found = sets.iter().find_map(|r| {
            let set = r.get()?;
            set.brush(kind).is_some().then_some(set)
        });
        let Some(set) = found else {
            let (kind, grid) = (kind.clone(), event.grid);
            self.warn(format!("kind {kind}"), || {
                format!("no brush type or content brush `{kind}` (grid {grid:?}'s sets): its cells make nothing")
            });
            return true;
        };
        let brush = set.brush(kind).expect("found");
        let Some(make) = self.types.get(&brush.kind).cloned() else {
            let (name, ty) = (brush.name.clone(), brush.kind.clone());
            self.warn(format!("type {ty}"), || format!("brush `{name}`: no brush type `{ty}` in this game"));
            return true;
        };
        match make(&brush.properties, &Tile { brush, set }, event) {
            Ok(Some(entities)) => made.push(event.made(entities)),
            Ok(None) => {}
            Err(why) => {
                let name = brush.name.clone();
                self.warn(format!("props {name}"), || format!("brush `{name}`'s properties: {why}"));
            }
        }
        true
    }
}

impl<D: Dim> Block for ContentBrushes<D> {
    fn process(&mut self, io: &Io) {
        let events = io.read(self.events);
        if events.content.is_empty() && self.waiting.is_empty() {
            return;
        }
        for event in &events.content {
            self.latest.insert(event.grid, event.now.clone());
        }
        let mut made = io.write(self.made);
        // Those waiting first, then this step's, in order; a grid's events
        // stay in order (one waiting holds back those after it).
        let queue: Vec<BrushEvent<D>> = std::mem::take(&mut self.waiting).into_iter().chain(events.content.iter().cloned()).collect();
        let mut held: HashSet<Entity> = HashSet::new();
        for event in queue {
            if matches!(event.change, Change::Remove { .. }) {
                continue;
            }
            // Painted over (or erased) since: what it would make is gone.
            let stale = self.latest.get(&event.grid).is_some_and(|g| g.kind_at(event.cell) != Some(&event.kind));
            if stale {
                continue;
            }
            if held.contains(&event.grid) || !self.make(&event, &mut made) {
                held.insert(event.grid);
                self.waiting.push(event);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use glam::{IVec2, UVec2, Vec2};

    use super::*;
    use crate::voxel::PixelGrid;

    fn brush(name: &str, kind: &str, tile: u32) -> ContentBrush {
        ContentBrush {
            name: name.into(),
            kind: kind.into(),
            tile,
            uv_rect: [tile as f32, 0.0, 0.0, 0.0],
            properties: toml::Table::new(),
            variants: Vec::new(),
        }
    }

    fn variant(tile: u32, when: &[(Neighbour, bool)]) -> TileVariant {
        TileVariant { tile, uv_rect: [tile as f32, 0.0, 0.0, 0.0], when: when.to_vec() }
    }

    fn event(grid: &PixelGrid, cell: IVec2, change: Change<Pixels>) -> BrushEvent<Pixels> {
        BrushEvent { grid: Entity::from_bits(1), cell, kind: "ground".into(), change, now: grid.clone() }
    }

    #[test]
    fn a_surface_shows_the_variant_its_solid_surroundings_choose() {
        use Neighbour::*;
        let mut ground = brush("ground", "surface", 0);
        ground.variants = vec![
            variant(1, &[(Above, true)]),
            variant(8, &[(Above, false), (Left, false)]),
            variant(9, &[(Above, false), (Right, false)]),
            variant(12, &[(Above, true), (Left, true), (AboveLeft, false)]),
        ];
        let set = BrushSet {
            material: None,
            texture: String::new(),
            columns: 4,
            rows: 4,
            brushes: vec![ground, brush("dirt", "collider", 1), brush("coin", "pickup", 3)],
        };
        let tile = Tile { brush: &set.brushes[0], set: &set };
        let mut grid = PixelGrid::new(Vec2::ONE, UVec2::splat(4)).with_kind(1, "ground").with_kind(2, "coin").with_kind(3, "dirt");
        let shows = |grid: &PixelGrid| surface_shows(&tile, &event(grid, IVec2::ZERO, Change::Create))[0] as u32;
        grid.paint(IVec2::ZERO, 1).paint(IVec2::new(-1, 0), 1).paint(IVec2::new(1, 0), 1);
        assert_eq!(shows(&grid), 0, "on top, sides filled: its own");
        grid.paint(IVec2::new(0, 1), 2);
        assert_eq!(shows(&grid), 0, "a coin above isn't solid");
        grid.paint(IVec2::new(-1, 1), 3).paint(IVec2::new(0, 1), 3);
        assert_eq!(shows(&grid), 1, "dirt above (and above-left): covered");
        grid.paint(IVec2::new(-1, 1), 0);
        assert_eq!(shows(&grid), 12, "the inner corner names more than covered");
        grid.paint(IVec2::new(0, 1), 0).paint(IVec2::new(-1, 0), 0);
        assert_eq!(shows(&grid), 8, "left and above empty: the corner");
        grid.paint(IVec2::new(1, 0), 0);
        assert_eq!(shows(&grid), 8, "both corners hold: the lower tile");

        // It hears a neighbour becoming solid or not, nothing else.
        let make = surface();
        let make = make.downcast_ref::<ContentFn<Pixels>>().unwrap();
        let heard = |at: IVec2, was, now| {
            make(&toml::Table::new(), &tile, &event(&grid, IVec2::ZERO, Change::NeighbourChanged { at, was, now })).unwrap().is_some()
        };
        assert!(heard(IVec2::new(0, 1), 0, 3), "dirt painted above");
        assert!(heard(IVec2::new(-1, -1), 1, 0), "a diagonal erased");
        assert!(!heard(IVec2::new(0, 1), 0, 2), "a coin isn't solid");
        assert!(!heard(IVec2::new(0, 1), 1, 3), "ground to dirt: solid either way");
        let plain = brush("plain", "surface", 2);
        let plain = Tile { brush: &plain, set: &set };
        let change = Change::NeighbourChanged { at: IVec2::new(0, 1), was: 0, now: 3 };
        assert!(make(&toml::Table::new(), &plain, &event(&grid, IVec2::ZERO, change)).unwrap().is_none(), "no variants: deaf");
    }
}
