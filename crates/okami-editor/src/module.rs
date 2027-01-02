//! The `editor` engine module: the helper's workstreams, added to the
//! project's engine (after its `content` and paused `sim`) and run by
//! okami-engine's `Runtime`, each on a thread of its own, as a game's are.
//!
//! ```text
//!  stdin        ReadStdin: a line per step ──mail──▶ vscode-link            (not joined: see below)
//!  vscode-link  commands in, events and snapshots out (okami-preview's)
//!  editor       AwaitEditor → database load, the editor's blocks, database store → PublishFrame
//!               (crate::blocks), on the play's world
//!  generate     what generators make from the scenes being edited (crate::blocks::generate)
//!  render       the renderer, offscreen, ending in Readback (okami_preview::viewport)
//!  preview      the inspectors' live previews, on the same renderer (okami_preview::blocks)
//!  encode       frames as JPEG ──mail──▶ vscode-link (okami-preview's)
//! ```
//!
//! Its [`update`](Module::update), on the main thread, publishes the
//! engine's structure to VS Code (through the link) when it changes, as
//! the runtime does for a game.
//!
//! Reading stdin can't be interrupted on every platform, so the `stdin`
//! workstream isn't the runtime's (which joins its threads when it stops):
//! the module starts it and lets it end with the process (or with stdin).

use okami_visual::okami_asset::{Density, Weights};
use std::{
    io::{BufRead, Write},
    sync::{
        Arc, Mutex,
        atomic::AtomicBool,
    },
};

use okami_block::{Engine, In, Inbox, Outbox, Phase, Phased, Workstream, WorkstreamId};
use okami_ecs::{Ecs, EcsParallel, Prefab};
use okami_engine::{Configure, Context, Controllers, Module, ModuleError, Schedule};
use okami_preview::{
    encode::add_encoder,
    vscode_link::{ReadStdin, Threads, VsCodeMail, add_vscode_link, add_reader},
};
use okami_protocol::scene::TabCommand;
use okami_visual::{

    glam::Vec4,
    okami_asset::{AnimationTree, Asset, ContentPort, Font, Heightmap, Material, Mesh, ParticleSystem, PoseClip, Shader, Skeleton, SoundClip, Texture, import::{BrushLibrary, LoadContext}},
};

use crate::{
    Image,
    blocks::{add_generators, AwaitEditor, EditorBegin, EditorEnd, EditorParallel, EditorParts, EditorRoot, Pace, PublishFrame},
};
use okami_preview::viewport::{Viewport, add_render};

/// The editor workstream as [`add_editor`] made it: its id, and what's
/// connected to it from outside.
pub struct EditorHandles {
    pub id: WorkstreamId,
    /// Its world: the play's, if there's a play.
    pub ecs: Ecs,
    pub commands: Inbox<TabCommand>,
    /// The renderer's pictures of its views (`render_ports`' `views`).
    pub frames: Inbox<Vec<Image>>,
    pub unsent: Inbox<Option<String>>,
    /// The tabs' pictures, added and taken away: to the renderer's
    /// `Target` (`render_ports`' `targets`).
    pub targets: Outbox<okami_visual::TargetMail>,
    /// What it says, for the link.
    pub events: Outbox<VsCodeMail>,
    /// The frames drawn, for the encoder.
    pub drawn: Outbox<Image>,
    /// The `generate` workstream's id: what generators make from the scenes
    /// being edited, connected already.
    pub generate: WorkstreamId,
    /// By hand: ask for a frame this step.
    pub ask_frame: In<bool>,
}

/// Add the editor workstream to `engine` (its content added already: it
/// loads through it), drawing each tab into a picture of its own (made
/// with `viewport`'s device), `scene`: a scene to open in the default tab
/// `""` first (`None`: none, tabs come by `open`), its scenes' background
/// and whether it shows icons (`look`). It's built on the play workstream's world,
/// if the engine has one (the sim's, `play`: ▶ hands it the world), else
/// on a world of its own (nothing to play).
pub fn add_editor(
    engine: &mut Engine,
    viewport: Viewport,
    scene: Option<&str>,
    render: &okami_visual::runtime::RenderSettings,
    look: EditorLook,
    run: EditorRun,
) -> Result<EditorHandles, ModuleError> {
    let play = engine.workstreams().find(|(_, label)| *label == okami_sim::play::WORKSTREAM).map(|(id, _)| id);
    let play_parts = play.and_then(|id| {
        let root = engine.root::<okami_sim::play::PlayRoot>(id).ok()?;
        let begin = engine.get(root.begin).ok()?;
        let icons = begin.voxel_icons().iter().map(|(kind, icon)| okami_protocol::scene::VoxelIcon {
            kind: kind.clone(),
            image: icon.image.clone(),
            part: icon.part,
        });
        let sets = begin.voxel_sets().iter().map(|set| okami_protocol::scene::VoxelSet {
            name: set.name.clone(),
            kinds: set.kinds.clone(),
            grids: set.grids.iter().map(|g| g.to_string()).collect(),
        });
        let kinds = crate::blocks::VoxelKinds { kinds: begin.voxel_kinds().to_vec(), icons: icons.collect(), sets: sets.collect() };
        Some((begin.ecs().clone(), begin.editor_blocks().to_vec(), kinds))
    });
    let can_play = play_parts.is_some();
    let (ecs, sim_blocks, voxel_kinds) = play_parts.unwrap_or_default();

    let load = LoadContext::new(okami_visual::okami_asset::registry().clone());
    port::<Texture>(engine, &load);
    port::<Font>(engine, &load);
    port::<Shader>(engine, &load);
    port::<Mesh>(engine, &load);
    port::<Skeleton>(engine, &load);
    port::<Material>(engine, &load);
    port::<Prefab>(engine, &load);
    port::<BrushLibrary>(engine, &load);
    port::<ParticleSystem>(engine, &load);
    port::<Heightmap>(engine, &load);
    port::<Weights>(engine, &load);
    port::<Density>(engine, &load);
    port::<SoundClip>(engine, &load);
    port::<PoseClip>(engine, &load);
    port::<AnimationTree>(engine, &load);

    let sounds = engine.workstreams().any(|(_, label)| *label == *okami_audio::scene::WORKSTREAM);
    let generate = add_generators(engine, run.content.clone(), load.clone())?;
    let parts = EditorParts {
        load,
        sim_blocks,
        voxel_sets: voxel_kinds.sets.clone(),
        sounds,
        icons: look.icons,
        layers: render.stack.layers().into(),
        content: run.content,
        clear_color: { let [r, g, b] = look.clear_color; Vec4::new(r, g, b, 1.0) },
    };
    let root = Phased::new(
        EditorBegin::new(AwaitEditor::new(run.quit, run.pace, ecs.clone(), can_play, scene.filter(|s| !s.is_empty()).map(str::to_owned)), viewport, render.clone(), run.configs, voxel_kinds, run.controllers),
        EcsParallel::new(&ecs, EditorParallel::new(parts)),
        EditorEnd::new(PublishFrame::new(ecs.clone())),
    )
    .named(Phase::Begin, "await work")
    .named(Phase::Parallel, "edit")
    .named(Phase::End, "publish");
    let id = engine.add("editor", Workstream::build(root)?);
    engine.set_icon(id, "edit")?;
    let root = engine.root::<EditorRoot>(id)?;
    let begin_root = engine.get(root.begin)?;
    let targets = engine.get(begin_root.size)?.targets;
    let begin = engine.get(begin_root.await_editor)?;
    let (commands, frames, unsent, generated, ask_frame) = (begin.commands, begin.frames, begin.unsent, begin.generated, begin.ask_frame);
    let end = engine.get(root.end)?;
    let (say, send) = (end.say, end.send);
    let events = engine.get(say)?.mail;
    let drawn = engine.get(send)?.frames;
    let edit = engine.get(engine.get(root.parallel)?.main)?;
    let scenes = engine.get(edit.ask_generators)?.scenes;
    engine.connect_mail(scenes, generate.scenes)?;
    engine.connect_mail(generate.made, generated)?;
    Ok(EditorHandles { id, ecs, commands, frames, unsent, targets, events, drawn, generate: generate.id, ask_frame })
}

/// How the editor runs.
pub struct EditorRun {
    /// Set when the scene editor says `quit`.
    pub quit: Arc<AtomicBool>,
    pub pace: Pace,
    /// The game's, for what's played.
    pub controllers: Controllers,
    /// The project's content folder.
    pub content: std::path::PathBuf,
    /// The project's settings files.
    pub configs: crate::EditorConfigs,
}

/// How the editor's scenes look: their background, and the editor's icons.
#[derive(Debug, Clone, Copy)]
pub struct EditorLook {
    /// The scenes' background (linear RGB): the sim's `clear_color`.
    pub clear_color: [f32; 3],
    /// Icons on lights, cameras, grids and `EditorIcon`s (off: the scene
    /// thumbnails, which show the scene as the game draws it).
    pub icons: bool,
}

impl EditorLook {
    /// The scene editor's: icons on.
    pub fn editing(clear_color: [f32; 3]) -> Self {
        Self { clear_color, icons: true }
    }
}

/// Load assets of kind `T` through content's loader, if it has one.
fn port<T: Asset>(engine: &Engine, load: &LoadContext) {
    if let Ok(port) = ContentPort::<T>::from_engine(engine) {
        load.set_port(port);
    }
}

/// The module's kind, in the helper's config.
pub const KIND: &str = "editor";

/// The first frame's size, until the scene editor says its own.
pub const SIZE: (u32, u32) = (640, 400);
const JPEG_QUALITY: u8 = 85;

/// What the module talks through, and what it tells the helper.
pub struct EditorIo {
    /// Where commands come from (stdin; `None`: nothing reads, for tests
    /// that post to the link themselves).
    pub input: Option<Box<dyn BufRead + Send>>,
    /// Where events, frames and snapshots go (stdout).
    pub output: Box<dyn Write + Send>,
    /// The name VS Code shows.
    pub app: String,
    /// The scene's path in the content folder (`OKAMI_EDITOR`).
    pub scene: String,
    /// The scenes' background (linear RGB): the sim's `clear_color`.
    pub clear_color: [f32; 3],
    /// The project's render settings (`config/render.toml`: its passes, its
    /// shadows).
    pub render: okami_visual::runtime::RenderSettings,
    /// The project's settings files.
    pub configs: crate::EditorConfigs,
    /// Set when the scene editor says `quit` (or stdin closes).
    pub quit: Arc<AtomicBool>,
    /// Instead of VS Code, the scene thumbnails' driver
    /// ([`crate::thumbnails`]): it shows every scene and keeps a frame of
    /// each, then sets `quit`.
    pub thumbnails: Option<crate::thumbnails::ThumbnailRun>,
}

/// See the [module docs](self).
pub struct EditorModule {
    io: Option<EditorIo>,
    /// The link's inbox, for snapshots and logged errors.
    mail: Option<okami_block::MailSender<VsCodeMail>>,
    published: Option<u64>,
    stdin: Option<WorkstreamId>,
    threads: Threads,
}

impl EditorModule {
    pub fn new(io: EditorIo) -> Self {
        Self { io: Some(io), mail: None, published: None, stdin: None, threads: Threads::default() }
    }

    /// A registry factory for it: `io` is taken by the one module made.
    pub fn factory(io: EditorIo) -> impl Fn(&okami_engine::Settings) -> Result<Box<dyn Module>, ModuleError> + 'static {
        let io = Mutex::new(Some(io));
        move |_| {
            let io = io.lock().unwrap_or_else(|p| p.into_inner()).take().ok_or("only one editor module per helper")?;
            Ok(Box::new(EditorModule::new(io)) as Box<dyn Module>)
        }
    }
}

impl Module for EditorModule {
    fn configure(&mut self, cx: &mut Configure<'_>) -> Result<(), ModuleError> {
        let io = self.io.take().ok_or("configured twice")?;
        let viewport = Viewport::new(SIZE)?;
        let mut engine = cx.engine();
        let (render, _readback) = add_render(&mut engine, &viewport, &io.render)?;
        if let Some(thumbnails) = io.thumbnails {
            // The scene thumbnails: the driver in VS Code's place, the
            // scenes as the game draws them (no icons).
            let look = EditorLook { clear_color: io.clear_color, icons: false };
            let run = EditorRun { quit: io.quit.clone(), pace: Pace::Live, controllers: cx.controllers().clone(), content: cx.content_dir().to_owned(), configs: io.configs };
            let editor = add_editor(&mut engine, viewport, None, &io.render, look, run)?;
            let shots = crate::thumbnails::add_shots(&mut engine, thumbnails, io.quit)?;
            let ports = okami_preview::viewport::render_ports(&engine, render)?;
            engine.connect_mail(ports.views, editor.frames)?;
            engine.connect_mail(editor.targets, ports.targets)?;
            engine.connect_mail(shots.commands, editor.commands)?;
            engine.connect_mail(editor.drawn, shots.frames)?;
            engine.connect_mail(editor.events, shots.events)?;
            drop(engine);
            for (label, id) in [("render", render), ("editor", editor.id), ("generate", editor.generate), ("scene thumbnails", shots.id)] {
                cx.schedule(label, id, Schedule::Thread);
            }
            return Ok(());
        }
        let link = add_vscode_link::<TabCommand>(&mut engine, io.output, io.app)?;
        let encoder = add_encoder(&mut engine, JPEG_QUALITY, link.inbox)?;
        if let Some(input) = io.input {
            self.stdin = Some(add_reader(&mut engine, link.inbox, ReadStdin::from(input))?);
        }

        // Content and the sim (its play) are configured already: the
        // editor loads through one, and plays on the other's world.
        let run = EditorRun { quit: io.quit, pace: Pace::Live, controllers: cx.controllers().clone(), content: cx.content_dir().to_owned(), configs: io.configs };
        let editor =
            add_editor(&mut engine, viewport.clone(), Some(&io.scene), &io.render, EditorLook::editing(io.clear_color), run)?;
        let (id, generate) = (editor.id, editor.generate);
        engine.connect_mail(link.commands, editor.commands)?;
        let ports = okami_preview::viewport::render_ports(&engine, render)?;
        engine.connect_mail(ports.views, editor.frames)?;
        engine.connect_mail(editor.targets, ports.targets)?;
        engine.connect_mail(encoder.unsent, editor.unsent)?;
        engine.connect_mail(editor.events, link.inbox)?;
        engine.connect_mail(editor.drawn, encoder.frames)?;

        let previews = okami_preview::add_previews(&mut engine, render, viewport, cx.content_dir(), crate::compiled_content(cx.project())?)?;
        engine.connect_mail(link.previews, previews.commands)?;
        engine.connect_mail(encoder.unsent, previews.unsent)?;
        engine.connect_mail(previews.frames, encoder.frames)?;
        engine.connect_mail(previews.events, link.inbox)?;

        crate::ERRORS.connect(link.mail.clone());
        self.mail = Some(link.mail);
        let (link, encoder) = (link.id, encoder.id);
        drop(engine);
        for (label, id) in [("vscode-link", link), ("encode", encoder), ("render", render), ("editor", id), ("generate", generate), ("preview", previews.id)] {
            cx.schedule(label, id, Schedule::Thread);
        }
        Ok(())
    }

    fn start(&mut self, cx: &mut Context<'_>) -> Result<(), ModuleError> {
        if let Some(stdin) = self.stdin.take() {
            // Not joined when stopping: a read of stdin can't be cancelled.
            self.threads.start(&mut cx.engine(), "okami-editor", stdin, false);
        }
        Ok(())
    }

    fn update(&mut self, cx: &mut Context<'_>) {
        let engine = cx.engine();
        if let Some(mail) = &self.mail
            && self.published != Some(engine.revision())
        {
            self.published = Some(engine.revision());
            mail.send(VsCodeMail::Publish(Arc::new(engine.snapshot())));
        }
    }

    fn stop(&mut self) {
        self.threads.stop();
    }
}
