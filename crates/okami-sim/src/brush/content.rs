//! Brushes made in content (docs/design/content-brushes.md): a grid's
//! [`BrushSets`](super::BrushSets) may name a generator's `brushes` output
//! (`platformer.gen.toml#tiles.brushes`), whose brushes are tiles given a
//! name, a **brush type** and properties. A brush type is the game's Rust
//! (or the engine's: `sprite`, `collider`), registered with the struct its
//! properties are read as ([`BrushTypes::content_type_of`],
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
        import::{BrushLibrary, ContentBrush, Piece, Quarter, TileVariant},
        registry,
    },
    sprite::SpriteDraw,
};
use serde::de::DeserializeOwned;

use super::{BrushEvent, BrushEvents, Change, Dim, MadeEntity, Painted, Pixels, BrushOutputs};
use crate::Collider2D;

/// One content brush's tile, as its type is given it: the brush (its
/// name, number and place in the texture), its set (what draws it) and
/// its look in this cell (chosen by its neighbours: a variant, or four
/// subtiles).
#[derive(Clone, Copy)]
pub struct Tile<'a> {
    pub brush: &'a ContentBrush,
    pub set: &'a BrushLibrary,
    pub look: TileLook,
}

/// What a cell of a brush shows: one part of the texture, or four
/// quarters (top left, top right, bottom left, bottom right).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TileLook {
    Whole([f32; 4]),
    Quarters([[f32; 4]; 4]),
}

/// What a tile draws: the cell's entity (`tile`, at its centre: give it
/// the type's components with [`with`](Self::with)) and, for subtiles,
/// its four quarter sprites under it.
#[derive(Debug)]
pub struct Drawn(pub Vec<MadeEntity>);

impl Drawn {
    /// The cell's entity with `component` too.
    pub fn with<T: okami_ecs::Component>(mut self, component: T) -> Self {
        if let Some(first) = self.0.first_mut() {
            *first = std::mem::replace(first, MadeEntity::new("")).with(component);
        }
        self
    }
}

impl From<Drawn> for Vec<MadeEntity> {
    fn from(drawn: Drawn) -> Self {
        drawn.0
    }
}

impl Tile<'_> {
    /// Its number in the tileset, from the top left, row by row.
    pub fn number(&self) -> u32 {
        self.brush.tile
    }

    /// The part of the texture it shows (a single tile's, or a subtile
    /// brush's own tile: its icon).
    pub fn uv_rect(&self) -> [f32; 4] {
        match self.look {
            TileLook::Whole(rect) => rect,
            TileLook::Quarters(_) => self.brush.uv_rect,
        }
    }

    /// What draws it: the set's material (`None`: it names none).
    pub fn material(&self) -> Option<&Resource<Material>> {
        self.set.material.as_ref()
    }

    /// The cell's entity, `tile`, at its centre, showing its look facing
    /// the camera (+Z): a sprite of the cell's size, or four of a
    /// quarter's under it. No sprites if the set names no material.
    pub fn sprite(&self, event: &BrushEvent<Pixels>) -> Drawn {
        self.tinted(event, Vec4::ONE)
    }

    /// As [`sprite`](Self::sprite), its colour `color` (linear RGBA,
    /// multiplied in).
    pub fn tinted(&self, event: &BrushEvent<Pixels>, color: Vec4) -> Drawn {
        let size = event.now.cell_size();
        let at = Transform::from_translation(event.now.centre(event.cell));
        let sprite = |size: Vec2, rect: [f32; 4]| {
            self.material().map(|m| {
                SpriteDraw::new(m.clone()).with_size(size).with_anchor(Vec2::splat(0.5)).with_uv_rect(rect).with_color(color)
            })
        };
        let cell = MadeEntity::new("tile").with(at);
        match self.look {
            TileLook::Whole(rect) => Drawn(vec![match sprite(size, rect) {
                Some(s) => cell.with(s),
                None => cell,
            }]),
            TileLook::Quarters(rects) => {
                let mut out = vec![cell];
                for (i, (q, rect)) in Quarter::ALL.into_iter().zip(rects).enumerate() {
                    let Some(s) = sprite(size * 0.5, rect) else { continue };
                    let (x, y) = q.toward();
                    let offset = glam::Vec3::new(x as f32 * size.x * 0.25, y as f32 * size.y * 0.25, 0.0);
                    out.push(MadeEntity::new(format!("quarter{i}")).under("tile").with(Transform::from_translation(offset)).with(s));
                }
                Drawn(out)
            }
        }
    }
}

/// What `brush` shows in the cell of `event`: by which of its neighbours
/// it joins ([`ContentBrush::joins`]). Subtiles: each quarter by its two
/// sides and its corner. A single tile: the variant whose surroundings
/// hold, naming the most neighbours (a tie: the lower tile), or its own.
pub(super) fn look_of<D: Dim>(brush: &ContentBrush, event: &BrushEvent<D>) -> TileLook {
    let joined = |x: i32, y: i32| {
        let near = D::from3(D::to3(event.cell) + glam::IVec3::new(x, y, 0));
        event.kind_at(near).is_some_and(|k| brush.joins(k))
    };
    if let Some(subtiles) = &brush.subtiles {
        return TileLook::Quarters(Quarter::ALL.map(|q| {
            let (x, y) = q.toward();
            subtiles.rect(q, Piece::of(joined(x, 0), joined(0, y), joined(x, y)))
        }));
    }
    let holds = |v: &&TileVariant| {
        v.when.iter().all(|&(n, filled)| {
            let (x, y) = n.offset();
            joined(x, y) == filled
        })
    };
    // The most neighbours named; of those, the first (lowest tile).
    let best = brush.variants.iter().filter(holds).fold(None::<&TileVariant>, |best, v| match best {
        Some(b) if b.when.len() >= v.when.len() => Some(b),
        _ => Some(v),
    });
    TileLook::Whole(best.map_or(brush.uv_rect, |v| v.uv_rect))
}

/// Whether `event` (a neighbour's change) changes what `brush` shows: a
/// neighbour (of the eight) joining it or no longer joining it.
fn changes_look<D: Dim>(brush: &ContentBrush, event: &BrushEvent<D>) -> bool {
    let Change::NeighbourChanged { at, was, now } = event.change else { return true };
    let d = D::to3(at) - D::to3(event.cell);
    let palette = &event.now.brushes.palette;
    let joins = |id: u32| palette.kind(id).is_some_and(|k| brush.joins(k));
    brush.looks_around() && d.x.abs() <= 1 && d.y.abs() <= 1 && d.z == 0 && joins(was) != joins(now)
}

/// What a content brush type makes for a cell: from its brush's
/// properties (TOML, read as the type's struct), its tile and the event;
/// an error if the properties don't read.
pub type ContentFn<D> = Arc<dyn Fn(&toml::Table, &Tile<'_>, &BrushEvent<D>) -> Result<Vec<MadeEntity>, String> + Send + Sync>;

/// The properties read as `P` (its default when there are none).
fn read_props<P: DeserializeOwned + Default>(properties: &toml::Table) -> Result<P, String> {
    if properties.is_empty() {
        return Ok(P::default());
    }
    toml::Value::Table(properties.clone()).try_into().map_err(|err: toml::de::Error| err.message().to_owned())
}

/// `make` as a [`ContentFn`]: the properties read as `P` first.
pub(super) fn content_fn<D: Dim, P: DeserializeOwned + Default + 'static>(
    make: impl Fn(&P, &Tile<'_>, &BrushEvent<D>) -> Vec<MadeEntity> + Send + Sync + 'static,
) -> Arc<dyn Any + Send + Sync> {
    let made: ContentFn<D> = Arc::new(move |properties, tile, event| Ok(make(&read_props::<P>(properties)?, tile, event)));
    Arc::new(made)
}

/// A content brush type as an editor sees it: its name, the grids it's
/// for (`pixels`, `voxels`) and its properties' defaults (`P::default()`).
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ContentTypeInfo {
    pub name: String,
    pub grid: String,
    pub properties: toml::Table,
    /// Its properties of collision layers ([`crate::CollisionLayers`]):
    /// edited as a set of the project's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub layer_fields: Vec<String>,
    /// The brush sets it's in (a face brush type's; a content type's brushes
    /// say theirs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sets: Vec<String>,
}

/// A content type's properties as an editor needs them: `P::default()` as
/// a table (empty if it isn't one), and its fields of collision layers.
#[derive(Debug, Clone)]
pub(crate) struct TypeDefaults {
    pub properties: toml::Table,
    pub layer_fields: Vec<String>,
}

pub(crate) fn defaults_of<P: serde::Serialize + serde::de::DeserializeOwned + Default>() -> TypeDefaults {
    let layer_fields = okami_ecs::field_types::<P>()
        .into_iter()
        .filter(|(_, name)| *name == crate::layers::NAME)
        .map(|(field, _)| field)
        .collect();
    TypeDefaults { properties: toml::Table::try_from(P::default()).unwrap_or_default(), layer_fields }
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
/// size of its cell (a [`Collider2D`]), on `layers`, hitting `mask`
/// (unset: what the project's matrix says).
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ColliderBrush {
    pub color: [f32; 4],
    pub layers: crate::CollisionLayers,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mask: Option<crate::CollisionLayers>,
}

impl Default for ColliderBrush {
    fn default() -> Self {
        let solid = Collider2D::default();
        Self { color: [1.0; 4], layers: solid.layers, mask: solid.mask }
    }
}

/// The engine's pixel brush types: `sprite` and `collider`, each its
/// make and its defaults.
pub(super) fn engine_types() -> [(&'static str, Arc<dyn Any + Send + Sync>, TypeDefaults); 2] {
    [
        (
            "sprite",
            content_fn::<Pixels, SpriteBrush>(|p, tile, event| tile.tinted(event, Vec4::from_array(p.color)).into()),
            defaults_of::<SpriteBrush>(),
        ),
        (
            "collider",
            content_fn::<Pixels, ColliderBrush>(|p, tile, event| {
                let solid = Collider2D::rect(event.now.cell_size()).with_layers(p.layers).with_mask(p.mask);
                tile.tinted(event, Vec4::from_array(p.color)).with(solid).into()
            }),
            defaults_of::<ColliderBrush>(),
        ),
    ]
}

/// Makes what content brushes make (see the [module docs](self)): a block
/// per dimension, after the collector.
#[derive(Ports)]
pub struct ContentBrushes<D: Dim> {
    #[input(requests = D::EVENTS)]
    pub events: In<BrushEvents<D>>,
    #[output]
    pub made: Out<BrushOutputs>,
    types: HashMap<Arc<str>, ContentFn<D>>,
    port: Option<ContentPort<BrushLibrary>>,
    /// The sets loaded or loading, by the path a grid names.
    #[state]
    sets: HashMap<String, Resource<BrushLibrary>>,
    /// Events whose grid's sets are still loading, in order.
    #[state]
    waiting: Vec<BrushEvent<D>>,
    /// Each grid as last heard of: a waiting create of a cell painted
    /// over since is dropped.
    #[state]
    latest: HashMap<Entity, Painted<D>>,
    #[state]
    warned: HashSet<String>,
}

impl<D: Dim> ContentBrushes<D> {
    /// With the content brush types of `D` (`types`: [`ContentFn<D>`]s),
    /// loading sets through `port` (none: content brushes make nothing).
    pub fn new(types: impl IntoIterator<Item = (Arc<str>, Arc<dyn Any + Send + Sync>)>, port: Option<ContentPort<BrushLibrary>>) -> Self {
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
    fn sets_of(&mut self, grid: &Painted<D>) -> Option<Vec<Resource<BrushLibrary>>> {
        let mut out = Vec::new();
        for path in grid.brushes.content_sets() {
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
    fn make(&mut self, event: &BrushEvent<D>, made: &mut BrushOutputs) -> bool {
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
        if !changes_look(brush, event) {
            return true;
        }
        let Some(make) = self.types.get(&brush.kind).cloned() else {
            let (name, ty) = (brush.name.clone(), brush.kind.clone());
            self.warn(format!("type {ty}"), || format!("brush `{name}`: no brush type `{ty}` in this game"));
            return true;
        };
        match make(&brush.properties, &Tile { brush, set, look: look_of(brush, event) }, event) {
            Ok(entities) => made.push(event.made(entities)),
            Err(why) => {
                let name = brush.name.clone();
                self.warn(format!("props {name}"), || format!("brush `{name}`'s properties: {why}"));
            }
        }
        true
    }
}

#[okami_block::block]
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
            // Painted over (or erased) since: what it would make is gone. Or
            // its grid has other content sets now: every cell was told again.
            let stale = self.latest.get(&event.grid).is_some_and(|g| {
                g.kind_at(event.cell) != Some(&event.kind) || !g.brushes.content_sets().eq(event.now.brushes.content_sets())
            });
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
    use okami_visual::okami_asset::import::{Neighbour, Subtiles};

    use super::*;
    use crate::brush::{PaintedPixels, PixelGrid};

    fn brush(name: &str, tile: u32) -> ContentBrush {
        ContentBrush {
            name: name.into(),
            kind: "collider".into(),
            tile,
            uv_rect: [tile as f32, 0.0, 0.0, 0.0],
            properties: toml::Table::new(),
            variants: Vec::new(),
            joins: Vec::new(),
            subtiles: None,
        }
    }

    fn variant(tile: u32, when: &[(Neighbour, bool)]) -> TileVariant {
        TileVariant { tile, uv_rect: [tile as f32, 0.0, 0.0, 0.0], when: when.to_vec() }
    }

    fn event(grid: &PaintedPixels, cell: IVec2, change: Change<Pixels>) -> BrushEvent<Pixels> {
        BrushEvent { grid: Entity::from_bits(1), cell, kind: "ground".into(), change, now: grid.clone() }
    }

    fn shown(look: TileLook) -> u32 {
        match look {
            TileLook::Whole(r) => r[0] as u32,
            TileLook::Quarters(_) => panic!("quarters"),
        }
    }

    #[test]
    fn a_single_tile_shows_the_variant_its_joined_neighbours_choose() {
        use Neighbour::*;
        let mut ground = brush("ground", 0);
        ground.joins = vec!["dirt".into()];
        ground.variants = vec![
            variant(1, &[(Above, true)]),
            variant(8, &[(Above, false), (Left, false)]),
            variant(9, &[(Above, false), (Right, false)]),
            variant(12, &[(Above, true), (Left, true), (AboveLeft, false)]),
        ];
        let mut grid = PixelGrid::new(Vec2::ONE, UVec2::splat(4)).with_kind(1, "ground").with_kind(2, "coin").with_kind(3, "dirt");
        let shows = |grid: &PaintedPixels| shown(look_of(&ground, &event(grid, IVec2::ZERO, Change::Create)));
        grid.paint(IVec2::ZERO, 1).paint(IVec2::new(-1, 0), 1).paint(IVec2::new(1, 0), 1);
        assert_eq!(shows(&grid), 0, "on top, sides joined: its own");
        grid.paint(IVec2::new(0, 1), 2);
        assert_eq!(shows(&grid), 0, "it doesn't join coins");
        grid.paint(IVec2::new(-1, 1), 3).paint(IVec2::new(0, 1), 3);
        assert_eq!(shows(&grid), 1, "dirt above (and above-left): covered");
        grid.paint(IVec2::new(-1, 1), 0);
        assert_eq!(shows(&grid), 12, "the inner corner names more than covered");
        grid.paint(IVec2::new(0, 1), 0).paint(IVec2::new(-1, 0), 0);
        assert_eq!(shows(&grid), 8, "left and above empty: the corner");
        grid.paint(IVec2::new(1, 0), 0);
        assert_eq!(shows(&grid), 8, "both corners hold: the lower tile");
    }

    #[test]
    fn a_subtile_brush_chooses_each_quarter_by_its_sides_and_corner() {
        // Each piece's rectangle: [quarter, piece, 0, 0], to read back.
        let mut ground = brush("ground", 0);
        ground.subtiles = Some(Subtiles { quarters: std::array::from_fn(|q| std::array::from_fn(|p| [q as f32, p as f32, 0.0, 0.0])) });
        let mut grid = PixelGrid::new(Vec2::ONE, UVec2::splat(4)).with_kind(1, "ground").with_kind(2, "coin");
        let pieces = |grid: &PaintedPixels| match look_of(&ground, &event(grid, IVec2::ZERO, Change::Create)) {
            TileLook::Quarters(q) => q.map(|r| Piece::ALL[r[1] as usize]),
            TileLook::Whole(_) => panic!("whole"),
        };
        use Piece::*;
        grid.paint(IVec2::ZERO, 1);
        assert_eq!(pieces(&grid), [Outer; 4], "alone: four outer corners");
        grid.paint(IVec2::new(1, 0), 1);
        assert_eq!(pieces(&grid), [Outer, Horizontal, Outer, Horizontal], "joined on the right");
        grid.paint(IVec2::new(0, 1), 1).paint(IVec2::new(1, 1), 2);
        assert_eq!(pieces(&grid), [Vertical, Inner, Outer, Horizontal], "above too, its corner a coin");
        grid.paint(IVec2::new(1, 1), 1);
        assert_eq!(pieces(&grid), [Vertical, Middle, Outer, Horizontal]);

        // A neighbour's change matters only if it joins or stops joining.
        let heard = |at: IVec2, was, now| changes_look(&ground, &event(&grid, IVec2::ZERO, Change::NeighbourChanged { at, was, now }));
        assert!(heard(IVec2::new(-1, -1), 0, 1), "a diagonal painted");
        assert!(heard(IVec2::new(0, 1), 1, 0), "erased above");
        assert!(!heard(IVec2::new(0, -1), 0, 2), "a coin doesn't join");
        assert!(!heard(IVec2::new(2, 0), 0, 1), "not a neighbour");
        let plain = brush("plain", 2);
        let change = Change::NeighbourChanged { at: IVec2::new(0, 1), was: 0, now: 1 };
        assert!(!changes_look(&plain, &event(&grid, IVec2::ZERO, change)), "a static tile: deaf");
        assert!(changes_look(&plain, &event(&grid, IVec2::ZERO, Change::Create)), "but made when painted");
    }
}
