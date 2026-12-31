//! The `sim` engine module: adds the [`workstream`](crate::workstream) on
//! its own thread.

use std::{collections::BTreeMap, rc::Rc};

use okami_block::Block;
use okami_ecs::Prefab;
use okami_engine::{Configure, Context, Module, ModuleError, Schedule, Stage};
use okami_visual::okami_asset::{ContentPort, import::check_path, registry};
use serde::Deserialize;

use okami_behaviour::{BehaviourEnum, Choice, Value, catalogue::OpInfo};
use okami_ecs::Entity;

use crate::{BehaviourBlocks, BlockArgs, BlockContext, BlockWrites, NewTimeline, SimParallel, WORKSTREAM};

/// The ticks a second there can be.
pub(crate) const TICK_RATES: std::ops::RangeInclusive<f64> = 1.0..=1000.0;

/// How many players a game can be set to take.
pub const PLAYER_LIMITS: std::ops::RangeInclusive<u32> = 1..=32;

/// `[modules.sim]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SimSettings {
    /// How many `RenderDelta`s circulate between sim and renderer:
    /// the sim runs at most `deltas − 1` steps ahead. With 1, a step begins once the
    /// display is ready for the frame it's for: the least lag, but the frame waits for the
    /// step. With 2, the sim steps while the renderer draws the step before: a frame
    /// more lag, for scenes whose steps are long. (Without threads they take
    /// turns, and it's at least 2.) (No upper bound: the render inbox never drops a delta.) `worlds`,
    /// its old name, still works.
    #[serde(alias = "worlds")]
    pub deltas: usize,
    /// The longest step, in seconds: a stall (a debugger, a slow frame)
    /// doesn't become one huge step.
    pub max_dt: f32,
    /// Every step after the first is this long, in seconds, however long
    /// it really took (`None`: as long as it took, up to `max_dt`). For
    /// tests and recordings: the same steps give the same scene.
    pub fixed_dt: Option<f32>,
    /// How many ticks a second a server runs at, unless it's told another
    /// ([`Timing::Fixed`](crate::Timing), docs/design/multiplayer.md §1).
    /// Nothing to a game played alone: it steps once per frame drawn. With
    /// ticks, `deltas` and `fixed_dt` don't apply; behind by more than
    /// `max_dt`, the game slows down.
    pub server_tick_rate: f64,
    /// How many can play together, whoever hosts too: another who asks to join is told that
    /// it's full (docs/design/multiplayer.md §8). A scene with fewer players in it than that has the
    /// rest watch.
    pub max_players: u32,
    /// How its steps are timed until it's told otherwise ([`crate::TIMING`]).
    /// Not in the config: it's what the game is doing, not a setting.
    #[serde(skip)]
    pub timing: crate::Timing,
    /// Linear RGB, behind everything (the scene's starting clear colour).
    pub clear_color: [f32; 3],
    /// The scene to start with, a path in the content folder
    /// (`scenes/main.scene.toml`): loaded at startup (through content,
    /// which must come before the sim in `engine.modules`) and
    /// instantiated once it's here. The scene's time starts then.
    pub scene: Option<String>,
    /// The project's tags: what scenes' `[entity.Tags]` may hold and
    /// behaviours look for ([`okami_ecs::Tags`]).
    pub tags: Vec<String>,
    /// The project's collision layers and which hit which
    /// ([`crate::layers`]): what colliders' `layers` and `mask` name.
    pub collision_layers: BTreeMap<String, crate::LayerSettings>,
    /// Configured, never run: the game's setup runs (its components are
    /// registered, so scene files can name them) but no sim workstream is
    /// added. The scene editor's helper (okami-editor) runs the project so:
    /// the game is paused while its scenes are edited.
    pub paused: bool,
    /// Paused, waiting for Play: a `play` workstream runs the game's blocks
    /// on a scene the scene editor gives it, when it says so
    /// ([`play`](crate::play)). The editor's helper sets it with `paused`.
    pub play: bool,
}

impl Default for SimSettings {
    fn default() -> Self {
        Self {
            deltas: 1,
            max_dt: 0.1,
            fixed_dt: None,
            server_tick_rate: 60.0,
            max_players: 4,
            timing: crate::Timing::Variable,
            clear_color: [0.0; 3],
            scene: None,
            tags: Vec::new(),
            collision_layers: BTreeMap::new(),
            paused: false,
            play: false,
        }
    }
}

impl SimSettings {
    /// The clear colour, opaque: what scenes' roots get ([`crate::SceneClock`]).
    pub fn clear_color(&self) -> glam::Vec4 {
        let [r, g, b] = self.clear_color;
        glam::Vec4::new(r, g, b, 1.0)
    }

    /// Settings that make sense, or why not.
    pub fn check(&self) -> Result<(), String> {
        if self.deltas < 1 {
            return Err("deltas must be at least 1, not 0: the renderer would never hear of the scene".into());
        }
        if !(self.max_dt.is_finite() && self.max_dt > 0.0) {
            return Err(format!("max_dt must be a positive number of seconds, not {}", self.max_dt));
        }
        if let Some(fixed) = self.fixed_dt
            && !(fixed.is_finite() && fixed > 0.0)
        {
            return Err(format!("fixed_dt must be a positive number of seconds, not {fixed}"));
        }
        if !TICK_RATES.contains(&self.server_tick_rate) {
            return Err(format!("server_tick_rate must be from 1 to 1000 ticks a second, not {}", self.server_tick_rate));
        }
        if !PLAYER_LIMITS.contains(&self.max_players) {
            return Err(format!("max_players must be from {} to {}, not {}", PLAYER_LIMITS.start(), PLAYER_LIMITS.end(), self.max_players));
        }
        if let Some(scene) = &self.scene {
            check_path(scene).map_err(|err| format!("scene: {err}"))?;
        }
        Ok(())
    }
}

/// What makes a game's blocks: called in the sim's `configure` (so it
/// can reach the engine: content's ports, say).
pub type GameFn = Rc<dyn Fn(&mut Game<'_>) -> Result<(), ModuleError>>;

/// What a game's [`GameFn`] gets: the module's context, and where its
/// blocks go (the sim's Parallel phase, [`SimParallel`]).
pub struct Game<'a> {
    cx: &'a Context<'a>,
    ecs: okami_ecs::Ecs,
    blocks: Vec<crate::BlockFactory>,
    behaviour_blocks: BehaviourBlocks,
    signals: Vec<Choice>,
    /// The words of the enums it defines for the engine's nodes, by what they're for.
    game_enums: Vec<(&'static str, okami_behaviour::Choice)>,
    voxels: crate::brush::BrushTypes,
}

impl<'a> Game<'a> {
    /// The sim module's context: the project, the engine.
    pub fn context(&self) -> &Context<'a> {
        self.cx
    }

    /// The sim's world: to look into it from outside, between steps (a
    /// test). Blocks reach it by their queries and stores.
    pub fn ecs(&self) -> &okami_ecs::Ecs {
        &self.ecs
    }

    /// Add a block to the sim's Parallel phase, labelled `label`, made by
    /// `make` (`Spin::default`, or `move || Glow::new(blob.clone())`): the
    /// sim and Play each make their own, and the scene editor too if the
    /// block says so ([`Block::in_editor`]).
    pub fn add<B: Block>(&mut self, label: &str, make: impl Fn() -> B + Send + Sync + 'static) -> &mut Self {
        self.blocks.push(crate::BlockFactory::new(label, make));
        self
    }

    /// A voxel brush type (design/brushes.md §4): the cells painted with
    /// `kind` (by a grid's `BrushSets`) are its brushes, told what happens to
    /// them by the block `make` makes (it reads
    /// [`VOXEL_EVENTS`](crate::brush::VOXEL_EVENTS) and answers with
    /// descriptions in an `Out<BrushOutputs>`); it hears its neighbours'
    /// changes within `reach` cells (0: none). A factory: the sim, Play and
    /// the editor each make their own.
    /// `.icon(BrushIcon::image("icons.png").cell(0, 0, 4, 2))` puts it in
    /// the scene editor's palette.
    pub fn voxel_brush<B: Block>(
        &mut self,
        kind: &str,
        reach: u32,
        make: impl Fn() -> B + Send + Sync + 'static,
    ) -> crate::brush::BrushType<'_> {
        self.voxels.brush(kind, reach, make);
        self.voxels.brush_type(kind)
    }

    /// A voxel brush type made of a function: what a cell makes when it's
    /// painted (kept while its neighbours change, gone when it's erased).
    pub fn voxel_brush_fn(
        &mut self,
        kind: &str,
        reach: u32,
        make: impl Fn(&crate::brush::VoxelEvent) -> Vec<crate::brush::MadeEntity> + Send + Sync + 'static,
    ) -> crate::brush::BrushType<'_> {
        self.voxels.brush_fn(kind, reach, make);
        self.voxels.brush_type(kind)
    }

    /// A voxel brush type made of a function run when a neighbour within
    /// `reach` changes too, not only when its cell is painted: it answers
    /// what to make in place of what it made
    /// ([`Output::Replace`](crate::brush::Output::Replace)), or to leave that
    /// ([`Output::Keep`](crate::brush::Output::Keep)).
    pub fn voxel_brush_output(
        &mut self,
        kind: &str,
        reach: u32,
        run: impl Fn(&crate::brush::VoxelEvent) -> crate::brush::Output + Send + Sync + 'static,
    ) -> crate::brush::BrushType<'_> {
        self.voxels.brush_output_of::<crate::brush::Voxels>(kind, reach, run);
        self.voxels.brush_type(kind)
    }

    /// A chunk generator: grids with a `C` (the game's component, registered
    /// as any, its settings) have their chunks made by `build` when due
    /// ([`ChunkSettings::policy`](crate::brush::ChunkSettings::policy)).
    pub fn chunk_generator<C: crate::brush::ChunkSettings>(
        &mut self,
        build: impl Fn(&C, &crate::brush::BuildChunk) -> Vec<crate::brush::MadeEntity> + Send + Sync + 'static,
    ) -> &mut Self {
        self.voxels.chunk_generator::<C>(build);
        self
    }

    /// A pixel brush type (docs/design/2d.md): as
    /// [`voxel_brush`](Self::voxel_brush), for `PixelGrid`s; its block
    /// reads [`PIXEL_EVENTS`](crate::brush::PIXEL_EVENTS) (2D cells) and
    /// answers in an `Out<BrushOutputs>`. `reach` is a square around its cell.
    pub fn pixel_brush<B: Block>(
        &mut self,
        kind: &str,
        reach: u32,
        make: impl Fn() -> B + Send + Sync + 'static,
    ) -> crate::brush::BrushType<'_> {
        self.voxels.brush_of::<crate::brush::Pixels, B>(kind, reach, make);
        self.voxels.brush_type(kind)
    }

    /// A content brush type for pixel grids (docs/design/content-brushes.md):
    /// a brush set's brush of type `name` makes what `make` does, given its
    /// properties read as `P` (its default when it has none), its tile and
    /// the cell's event. The engine has `sprite` and `collider`. `P` is
    /// `Serialize` too: its default is what an editor offers a tile. The
    /// tile's look (a variant, or subtiles) is chosen for it:
    /// [`Tile::sprite`](crate::brush::Tile::sprite) draws it.
    ///
    /// ```ignore
    /// #[derive(serde::Deserialize, serde::Serialize, Default)]
    /// struct Pickup { value: u32 }
    /// game.pixel_brush_type::<Pickup>("pickup", |p, tile, event| {
    ///     tile.sprite(event).with(Coin { value: p.value }).into()
    /// });
    /// ```
    pub fn pixel_brush_type<P: serde::de::DeserializeOwned + serde::Serialize + Default + 'static>(
        &mut self,
        name: &str,
        make: impl Fn(&P, &crate::brush::Tile<'_>, &crate::brush::PixelEvent) -> Vec<crate::brush::MadeEntity>
        + Send
        + Sync
        + 'static,
    ) -> &mut Self {
        self.voxels.content_type_of::<crate::brush::Pixels, P>(name, make);
        self
    }

    /// A face brush type of CSG objects' (design/csg.md): what a face whose
    /// brush has `type = name` is drawn as, and what it makes. Its other
    /// fields are its properties, read as `P` (missing ones its default's).
    /// What it makes goes under the object, placed in its space, and is
    /// made again when the face, or one across an edge from it, changes
    /// (another reach: [`face_brush_output`](Self::face_brush_output)).
    /// `.set("lamps")` puts it in a brush set of the scene editor's.
    ///
    /// ```ignore
    /// #[derive(serde::Deserialize, serde::Serialize, Default)]
    /// struct Lava { damage: f32 }
    /// game.face_brush_type::<Lava>("lava", |p, face| {
    ///     FaceMade::drawn(MaterialBrush::new(lava.clone()))
    ///         .with(MadeEntity::new("hurt").with(Hurts(p.damage)).with(Transform::from_translation(face.centre)))
    /// });
    /// ```
    pub fn face_brush_type<P: serde::Serialize + serde::de::DeserializeOwned + Default + 'static>(
        &mut self,
        name: &str,
        make: impl Fn(&P, &crate::csg::Face<'_>) -> crate::csg::FaceMade + Send + Sync + 'static,
    ) -> crate::csg::FaceBrushType<'_> {
        self.voxels.faces.add::<P>(name, make);
        self.voxels.faces.face_type(name)
    }

    /// A face brush type run when a face within `reach` edges of its own
    /// changes (0: only its own, for one that doesn't look around): it
    /// answers what to make in place of what it made
    /// ([`FaceOutput::Replace`](crate::FaceOutput::Replace)), or to leave that
    /// ([`FaceOutput::Keep`](crate::FaceOutput::Keep));
    /// [`Face::change`](crate::Face::change) says why it runs.
    pub fn face_brush_output<P: serde::Serialize + serde::de::DeserializeOwned + Default + 'static>(
        &mut self,
        name: &str,
        reach: u32,
        run: impl Fn(&P, &crate::csg::Face<'_>) -> crate::csg::FaceOutput + Send + Sync + 'static,
    ) -> crate::csg::FaceBrushType<'_> {
        self.voxels.faces.add_output::<P>(name, reach, run);
        self.voxels.faces.face_type(name)
    }

    /// A point brush type (`[entity.PointBrushes]`: [`elements`](crate::brush::elements)):
    /// what a point of a mesh whose brush has `type = name` makes. Its other
    /// fields are its properties, read as `P` (missing ones its default's).
    /// What it makes goes under the entity with the mesh, placed in its
    /// space. Run when the point, or one within `reach` edges of it, changes
    /// (1: those joined to it; 0: only itself), it answers what to make in
    /// place of what it made, or to keep that.
    ///
    /// ```ignore
    /// #[derive(serde::Deserialize, Default)]
    /// struct Post { height: f32 }
    /// game.point_brush_type::<Post>("post", 0, |p, point| {
    ///     Output::Replace(vec![MadeEntity::new("post").with(Transform::from_translation(point.position)).with(Tall(p.height))])
    /// });
    /// ```
    pub fn point_brush_type<P: serde::de::DeserializeOwned + Default + 'static>(
        &mut self,
        name: &str,
        reach: u32,
        run: impl Fn(&P, &crate::brush::Point<'_>) -> crate::brush::Output + Send + Sync + 'static,
    ) -> &mut Self {
        self.voxels.points.add::<P>(name, reach, run);
        self
    }

    /// An edge brush type (`[entity.EdgeBrushes]`): as
    /// [`point_brush_type`](Self::point_brush_type), of a mesh's edges; those
    /// within its reach share an end with it (1), or with one that does (2).
    pub fn edge_brush_type<P: serde::de::DeserializeOwned + Default + 'static>(
        &mut self,
        name: &str,
        reach: u32,
        run: impl Fn(&P, &crate::brush::Edge<'_>) -> crate::brush::Output + Send + Sync + 'static,
    ) -> &mut Self {
        self.voxels.edges.add::<P>(name, reach, run);
        self
    }

    /// A pixel brush type made of a function: what a cell makes when it's
    /// painted (kept while its neighbours change, gone when it's erased).
    pub fn pixel_brush_fn(
        &mut self,
        kind: &str,
        reach: u32,
        make: impl Fn(&crate::brush::PixelEvent) -> Vec<crate::brush::MadeEntity> + Send + Sync + 'static,
    ) -> crate::brush::BrushType<'_> {
        self.voxels.brush_fn_of::<crate::brush::Pixels>(kind, reach, make);
        self.voxels.brush_type(kind)
    }

    /// A pixel brush type made of a function run when a neighbour within
    /// `reach` changes too, not only when its cell is painted: it answers
    /// what to make in place of what it made
    /// ([`Output::Replace`](crate::brush::Output::Replace)), or to leave that
    /// ([`Output::Keep`](crate::brush::Output::Keep)).
    pub fn pixel_brush_output(
        &mut self,
        kind: &str,
        reach: u32,
        run: impl Fn(&crate::brush::PixelEvent) -> crate::brush::Output + Send + Sync + 'static,
    ) -> crate::brush::BrushType<'_> {
        self.voxels.brush_output_of::<crate::brush::Pixels>(kind, reach, run);
        self.voxels.brush_type(kind)
    }

    /// A pixel grids' chunk generator: as [`chunk_generator`](Self::chunk_generator),
    /// for `PixelGrid`s with a `C`.
    pub fn pixel_chunk_generator<C: crate::brush::ChunkSettings>(
        &mut self,
        build: impl Fn(&C, &crate::brush::BuildPixelChunk) -> Vec<crate::brush::MadeEntity> + Send + Sync + 'static,
    ) -> &mut Self {
        self.voxels.chunk_generator_of::<C, crate::brush::Pixels>(build);
        self
    }

    /// The game's signals: `S`'s variants (`#[derive(BehaviourEnum)]`). All
    /// there are: a scene whose behaviours name another doesn't load. Called
    /// again, they add up.
    pub fn signals<S: BehaviourEnum>(&mut self) -> &mut Self {
        self.signals.extend_from_slice(S::CHOICES);
        self
    }

    /// The game's rules for what going somewhere costs, an enum ([`NavCosts`](crate::NavCosts)): `find_path`'s `costs`
    /// takes its variants. All there are (with those of any more enums given): a scene naming another doesn't load.
    pub fn nav_costs<C: crate::NavCosts>(&mut self) -> Result<&mut Self, ModuleError> {
        self.behaviour_blocks.add_nav_costs::<C>()?;
        self.game_enums.extend(C::CHOICES.iter().map(|&word| ("costs", word)));
        Ok(self)
    }

    /// A behaviour written in Rust ([`behaviour`](macro@crate::behaviour)): scene files give it to an entity as
    /// `[entity.<name>]`, its fields its variables. An entity with several runs them in the order they're given here.
    pub fn behaviour<T: crate::RustBehaviour>(&mut self, name: &str) -> Result<&mut Self, ModuleError> {
        self.behaviour_blocks.add_behaviour::<T>(name)?;
        Ok(self)
    }

    /// A block of the game's own for its behaviours, computing values:
    /// `info` ([`OpInfo::pure`]) names it and its pins, `run` gives its
    /// outputs, in their order. It only reads, from any thread: behaviours
    /// run in parallel.
    pub fn behaviour_value(
        &mut self,
        info: &'static OpInfo,
        run: impl Fn(&BlockContext<'_>, &BlockArgs<'_>) -> Vec<Value<Entity>> + Send + Sync + 'static,
    ) -> Result<&mut Self, ModuleError> {
        self.behaviour_blocks.add_value(info, run)?;
        Ok(self)
    }

    /// A block of the game's own that does something ([`OpInfo::action`]), in
    /// an exec wire: `run` gives entities components, at the end of the step
    /// ([`BlockWrites::set`]), for the game's other blocks to read.
    pub fn behaviour_action(
        &mut self,
        info: &'static OpInfo,
        run: impl Fn(&BlockContext<'_>, &BlockArgs<'_>, &mut BlockWrites) + Send + Sync + 'static,
    ) -> Result<&mut Self, ModuleError> {
        self.behaviour_blocks.add_action(info, run)?;
        Ok(self)
    }

    /// A block of the game's own that makes a timeline ([`OpInfo::timeline`]):
    /// `run` describes it. The node's `then` runs once it has played. With
    /// `None` nothing is made, and nothing after the node runs.
    pub fn behaviour_timeline(
        &mut self,
        info: &'static OpInfo,
        run: impl Fn(&BlockContext<'_>, &BlockArgs<'_>) -> Option<NewTimeline> + Send + Sync + 'static,
    ) -> Result<&mut Self, ModuleError> {
        self.behaviour_blocks.add_timeline(info, run)?;
        Ok(self)
    }
}

/// The `sim` module: see the [crate docs](crate).
pub struct SimModule {
    settings: SimSettings,
    game: Option<GameFn>,
}

impl SimModule {
    pub fn new(settings: SimSettings) -> Result<Self, ModuleError> {
        settings.check()?;
        Ok(Self { settings, game: None })
    }

    /// With the game's blocks, made by `game` when the module is configured.
    pub fn with_game(mut self, game: GameFn) -> Self {
        self.game = Some(game);
        self
    }
}

impl Module for SimModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        // Before any scene loads: they're checked against them.
        okami_ecs::declare_tags(&self.settings.tags)?;
        crate::declare_collision_layers(&self.settings.collision_layers)?;
        let scene = match &self.settings.scene {
            None => None,
            Some(path) => {
                let port = ContentPort::<Prefab>::from_engine(&cx.engine()).map_err(|err| -> ModuleError {
                    format!("scene {path:?}: nothing loads scenes ({err}); add content before the sim").into()
                })?;
                Some(registry().load(&port, path))
            }
        };
        let ecs = okami_ecs::Ecs::new();
        let takes_turns = cx.takes_turns();
        let sounds = cx.project().engine().modules.iter().any(|module| module.kind == "audio");
        let mut game = Game {
            cx,
            ecs: ecs.clone(),
            blocks: Vec::new(),
            behaviour_blocks: BehaviourBlocks::default(),
            signals: Vec::new(),
            game_enums: Vec::new(),
            voxels: {
                // The engine's content brush types, and what loads brush
                // sets (content's, if it's there).
                let mut types = crate::brush::BrushTypes::with_engine_types();
                types.set_brush_sets(ContentPort::from_engine(&cx.engine()).ok());
                types
            },
        };
        if let Some(make) = &self.game {
            make(&mut game)?;
        }
        crate::brush::note_content_types(game.voxels.content_type_infos());
        crate::csg::note_face_types(game.voxels.faces.infos());
        okami_behaviour::declare_signals(crate::brush::GridSignal::CHOICES.iter().copied().chain(std::mem::take(&mut game.signals)));
        okami_behaviour::declare_game_enums(std::mem::take(&mut game.game_enums));
        if self.settings.paused {
            if self.settings.play {
                // The game waits for the editor's Play.
                let editor = crate::blocks::editor_blocks(&game.blocks, &game.voxels);
                let parallel = SimParallel::default()
                    .with_sounds(sounds)
                    .with_game(game.blocks.iter().map(crate::BlockFactory::make))
                    .with_behaviour_blocks(game.behaviour_blocks)
                    .with_voxels(game.voxels)
                    .with_editor_blocks(editor);
                let workstream = crate::play::play_workstream(&self.settings, &ecs, parallel)?;
                let id = cx.add_workstream(crate::play::WORKSTREAM, workstream, Schedule::Thread)?;
                cx.engine().set_icon(id, "play")?;
            }
            return Ok(()); // the game's blocks are never stepped (but by Play)
        }
        let parallel = SimParallel::default()
            .with_sounds(sounds)
            .with_scene(scene)
            .with_scenes(ContentPort::from_engine(&cx.engine()).ok())
            .with_game(game.blocks.iter().map(crate::BlockFactory::make))
            .with_behaviour_blocks(game.behaviour_blocks)
            .with_voxels(game.voxels);
        let mut settings = self.settings.clone();
        if takes_turns {
            // The renderer has one until its next turn, which comes after the sim's.
            settings.deltas = settings.deltas.max(2);
        }
        let workstream = crate::workstream_with_parallel(&settings, &ecs, parallel)?;
        let id = cx.add_workstream(WORKSTREAM, workstream, Schedule::Turn(Stage::Simulate))?;
        cx.engine().set_icon(id, "globe")?;
        Ok(())
    }
}
