//! The **thumbnails** workstream: every asset of the content folder drawn
//! one after another and saved small.
//!
//! ```text
//!  thumbnails (Phased)
//!  ├─ begin     AwaitThumbnail: while a frame was asked for, waits for it (or a timeout)
//!  ├─ parallel  Thumbnails: plans (once), draws the asset at hand a few frames,
//!  │            saves the last, takes the next; RenderDelta ──FRAME_DELTA──▶ render;
//!  │            assets ──▶ render's uploader (by tag); asked ──▶ AwaitThumbnail
//!  └─ end       Repeat
//!  render (its own thread) … Readback ──Image──▶ AwaitThumbnail;  AwaitDeltas ──DRAWN──▶ Thumbnails
//! ```
//!
//! **One frame at a time:** a delta goes with an `asked`, and the next only
//! once that frame came back. Each asset is drawn [`FRAMES`] times (its
//! assets reach the GPU on the first steps), the last kept; one that may
//! change by itself some more, and if it does, a loop of them. Before the
//! next asset, everything the last put in the scene is taken away (the
//! renderer keeps what deltas made).

use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use okami_block::{Block, In, Inbox, Io, Out, Outbox, Phased, Ports, Repeat, Tag, Waited};
use okami_visual::{
    RenderDelta,
    okami_asset::{Asset, Font, Heightmap, Loaded, Material, Mesh, ParticleSystem, Registry, Release, Shader, Skeleton, Texture},
    glam::Vec4,
    runtime::{DRAWN, FRAME_DELTA},
};

use super::{How, Index, Job, Report, SceneView, VERSION, folder, picture_png, plan, read_index, looping, INDEX};
use crate::{AssetMail, Image, Preview, assets::release_dropped, mail};

/// Frames drawn of each asset; the last is kept.
pub const FRAMES: u32 = 6;
/// The time the assets are drawn at (seconds): the same every run.
const TIME: f64 = 1.0;
/// What may change by itself goes on by this much a frame, in seconds, once
/// [`FRAMES`] have been drawn: a loop's frames.
const STEP: f64 = 1.0 / looping::RATE as f64;
/// Frames recorded before one that hasn't changed is taken to be still.
const STILL: usize = 5;
/// Frames of a burst's loop after it is over.
const REST: usize = 5;
/// A frame that hasn't come back by then won't: ask again.
const RENDER_TIMEOUT: Duration = Duration::from_secs(5);
/// Asked again this many times, then the asset fails.
const MISSES: u32 = 3;

/// [`AwaitThumbnail`] → [`Thumbnails`]: the frame asked for, back (`None`:
/// none came in time).
const FRAME: Tag<Option<Image>> = Tag::named("okami_preview::thumbnails::frame");

/// Keeps the workstream asleep while a frame is being drawn, and hands it
/// on when it comes back.
///
/// The thumbnails workstream's Begin: counts the frames asked for (mail
/// from [`Thumbnails`]) and, while one is out, waits for the renderer's
/// `Readback` ([`Io::wait_any`]). A frame nobody asked for (the
/// renderer's first) is dropped.
#[derive(Ports, Default)]
pub struct AwaitThumbnail {
    /// From the render workstream (its `Readback`).
    #[inbox]
    pub drawn: Inbox<Image>,
    /// From [`Thumbnails`]: a frame asked for.
    #[inbox]
    pub asked: Inbox<()>,
    #[output(provides = FRAME)]
    pub frame: Out<Option<Image>>,
    /// Asked for and not back.
    waiting: u32,
}

#[okami_block::block]
impl Block for AwaitThumbnail {
    fn process(&mut self, io: &Io) {
        *io.write(self.frame) = None;
        self.waiting += io.receive(self.asked).count() as u32;
        if self.waiting == 0 {
            return;
        }
        let mut back = io.receive(self.drawn).last();
        if back.is_none() {
            if io.wait_any(&[self.drawn.into()], Some(RENDER_TIMEOUT)) == Waited::Interrupted {
                return; // shutting down
            }
            back = io.receive(self.drawn).last();
        }
        // Back, or not coming: either way nothing is out any more.
        self.waiting = 0;
        *io.write(self.frame) = back;
    }
}

/// What's being drawn now.
enum Stage {
    Output(Box<Preview>),
    Scene(Box<SceneView>),
}

impl Stage {
    /// How long it lasts, if it's only a burst.
    fn burst(&self) -> Option<f64> {
        match self {
            Stage::Output(preview) => preview.burst(),
            Stage::Scene(_) => None,
        }
    }

    /// For how many seconds it plays before it's kept.
    fn plays_for(&self) -> f64 {
        match self {
            Stage::Output(preview) => preview.plays_for(),
            Stage::Scene(scene) => scene.plays_for(),
        }
    }

    fn frame(&mut self, time: f64, delta: &mut RenderDelta) {
        match self {
            Stage::Output(preview) => preview.frame_swaying(time, TIME, delta),
            Stage::Scene(scene) => scene.frame(time, delta),
        }
    }

    fn clear(&mut self, delta: &mut RenderDelta) {
        match self {
            Stage::Output(preview) => preview.clear(delta),
            Stage::Scene(scene) => scene.clear(delta),
        }
    }
}

struct Drawing {
    job: Job,
    stage: Stage,
    /// How many frames it plays for before the first kept.
    plays: u32,
    /// The frames kept so far, small.
    kept: Vec<image::RgbaImage>,
    /// It may change by itself: a loop is kept, if it does.
    may_move: bool,
    /// A burst, and for how many frames: all of it is kept, from its start.
    burst: Option<usize>,
    /// Frames back.
    back: u32,
    /// Frames that didn't come back.
    missed: u32,
    /// A mesh: cut out of its two pictures.
    cut: Option<Cut>,
}

/// How far a picture that's to be cut out has come.
enum Cut {
    /// Drawn before black.
    Dark,
    /// Drawn before white; this was it before black.
    Light(Image),
}

impl Drawing {
    /// `image` kept; if that was the last one wanted, its thumbnail.
    fn keep(&mut self, image: &Image) -> Option<Result<Vec<u8>, String>> {
        match self.cut.take() {
            Some(Cut::Dark) => {
                if let Stage::Output(preview) = &mut self.stage {
                    preview.stand_alone(Vec4::ONE);
                }
                (self.cut, self.back) = (Some(Cut::Light(image.clone())), 0);
                return None;
            }
            Some(Cut::Light(dark)) => {
                return Some(looping::small_cut(&looping::cut_out(&dark, image)).and_then(|small| looping::png(&[small])));
            }
            None => {}
        }
        match looping::small(image) {
            Ok(small) => self.kept.push(small),
            Err(why) => return Some(Err(why)),
        }
        let n = self.kept.len();
        if !self.may_move || (n >= STILL && !looping::moves(&self.kept)) {
            return Some(looping::png(&self.kept[..1]));
        }
        if let Some(life) = self.burst {
            // A moment without it, then again; shown first well out.
            return (n >= life + REST).then(|| {
                self.kept.rotate_left(life * 2 / 5);
                looping::png(&self.kept)
            });
        }
        (n >= looping::FRAMES + looping::FADE)
            .then(|| looping::png(&looping::come_round(std::mem::take(&mut self.kept), looping::FADE)))
    }
}

/// Draws every asset of a content folder, one after another, and saves
/// each thumbnail (see the [module docs](self)).
///
/// On its first step it plans: every asset ([`plan`]), those drawn from
/// the same as last time kept. Then each step: the frame back counted
/// (the last of [`FRAMES`] saved), the next asset begun when one's done
/// (pictures made small at once, no GPU), and a frame asked for. When
/// none are left: the index written, pictures nothing names deleted, and
/// `done` set (the program's main thread waits for it).
#[derive(Ports)]
pub struct Thumbnails {
    content: PathBuf,
    out: PathBuf,
    clear: Vec4,
    done: Arc<AtomicBool>,
    report: Arc<Mutex<Report>>,
    planned: bool,
    finished: bool,
    jobs: VecDeque<Job>,
    index: Index,
    /// Every asset's assets: one registry, so their keys never meet.
    registry: Registry,
    mail: Option<AssetMail>,
    drawing: Option<Drawing>,
    /// Deltas back from the renderer, emptied.
    pool: Vec<RenderDelta>,
    #[input(requests = FRAME)]
    pub frame: In<Option<Image>>,
    #[inbox(provides = DRAWN)]
    pub returned: Inbox<RenderDelta>,
    /// To [`AwaitThumbnail`]: a frame was asked for.
    #[outbox]
    pub asked: Outbox<()>,
    #[outbox(requests = FRAME_DELTA)]
    pub delta: Outbox<RenderDelta>,
    #[outbox(provides = Texture::LOADED)]
    pub textures: Outbox<Loaded<Texture>>,
    #[outbox(provides = Font::LOADED)]
    pub fonts: Outbox<Loaded<Font>>,
    #[outbox(provides = Shader::LOADED)]
    pub shaders: Outbox<Loaded<Shader>>,
    #[outbox(provides = Mesh::LOADED)]
    pub meshes: Outbox<Loaded<Mesh>>,
    #[outbox(provides = Skeleton::LOADED)]
    pub skeletons: Outbox<Loaded<Skeleton>>,
    #[outbox(provides = Material::LOADED)]
    pub materials: Outbox<Loaded<Material>>,
    #[outbox(provides = ParticleSystem::LOADED)]
    pub particles: Outbox<Loaded<ParticleSystem>>,
    #[outbox(provides = Heightmap::LOADED)]
    pub heightmaps: Outbox<Loaded<Heightmap>>,
    #[outbox(provides = Texture::RELEASE)]
    pub texture_releases: Outbox<Release<Texture>>,
    #[outbox(provides = Font::RELEASE)]
    pub font_releases: Outbox<Release<Font>>,
    #[outbox(provides = Shader::RELEASE)]
    pub shader_releases: Outbox<Release<Shader>>,
    #[outbox(provides = Mesh::RELEASE)]
    pub mesh_releases: Outbox<Release<Mesh>>,
    #[outbox(provides = Skeleton::RELEASE)]
    pub skeleton_releases: Outbox<Release<Skeleton>>,
    #[outbox(provides = Material::RELEASE)]
    pub material_releases: Outbox<Release<Material>>,
    #[outbox(provides = ParticleSystem::RELEASE)]
    pub particle_releases: Outbox<Release<ParticleSystem>>,
    #[outbox(provides = Heightmap::RELEASE)]
    pub heightmap_releases: Outbox<Release<Heightmap>>,
}

impl Thumbnails {
    /// The thumbnails of `content`, built into `out`; scenes on `clear`.
    /// `done` is set when they're all saved, `report` says how it went.
    pub fn new(content: &Path, out: &Path, clear: Vec4, done: Arc<AtomicBool>, report: Arc<Mutex<Report>>) -> Self {
        Self {
            content: content.to_owned(),
            out: out.to_owned(),
            clear,
            done,
            report,
            planned: false,
            finished: false,
            jobs: VecDeque::new(),
            index: Index { version: VERSION, ..Index::default() },
            registry: Registry::new(),
            mail: None,
            drawing: None,
            pool: Vec::new(),
            frame: In::default(),
            returned: Inbox::default(),
            asked: Outbox::default(),
            delta: Outbox::default(),
            textures: Outbox::default(),
            fonts: Outbox::default(),
            shaders: Outbox::default(),
            meshes: Outbox::default(),
            skeletons: Outbox::default(),
            materials: Outbox::default(),
            particles: Outbox::default(),
            heightmaps: Outbox::default(),
            texture_releases: Outbox::default(),
            font_releases: Outbox::default(),
            shader_releases: Outbox::default(),
            mesh_releases: Outbox::default(),
            skeleton_releases: Outbox::default(),
            material_releases: Outbox::default(),
            particle_releases: Outbox::default(),
            heightmap_releases: Outbox::default(),
        }
    }

    /// Its asset outboxes, as mail the stages send through (made once).
    fn asset_mail(&self, io: &Io) -> AssetMail {
        AssetMail {
            textures: mail(io.forward(self.textures)),
            fonts: mail(io.forward(self.fonts)),
            shaders: mail(io.forward(self.shaders)),
            meshes: mail(io.forward(self.meshes)),
            skeletons: mail(io.forward(self.skeletons)),
            materials: mail(io.forward(self.materials)),
            particles: mail(io.forward(self.particles)),
            heightmaps: mail(io.forward(self.heightmaps)),
            texture_releases: mail(io.forward(self.texture_releases)),
            font_releases: mail(io.forward(self.font_releases)),
            shader_releases: mail(io.forward(self.shader_releases)),
            mesh_releases: mail(io.forward(self.mesh_releases)),
            skeleton_releases: mail(io.forward(self.skeleton_releases)),
            material_releases: mail(io.forward(self.material_releases)),
            particle_releases: mail(io.forward(self.particle_releases)),
            heightmap_releases: mail(io.forward(self.heightmap_releases)),
        }
    }

    /// Every asset, those up to date kept.
    fn plan(&mut self) {
        let old = read_index(&self.out);
        let mut report = self.report.lock().unwrap_or_else(|p| p.into_inner());
        for job in plan(&self.content, &self.out) {
            let item = job.item();
            if old.items.get(&job.path) == Some(&item) && folder(&self.out).join(&item.file).is_file() {
                self.index.items.insert(job.path, item);
                report.kept += 1;
            } else {
                self.jobs.push_back(job);
            }
        }
    }

    /// `png` saved as `job`'s thumbnail.
    fn save(&mut self, job: &Job, png: Result<Vec<u8>, String>) {
        let dir = folder(&self.out);
        let written = png.and_then(|png| {
            std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
            std::fs::write(dir.join(job.file()), png).map_err(|err| err.to_string())
        });
        let mut report = self.report.lock().unwrap_or_else(|p| p.into_inner());
        match written {
            Ok(()) => {
                self.index.items.insert(job.path.clone(), job.item());
                report.drawn.push(job.path.clone());
            }
            Err(why) => report.failed.push((job.path.clone(), why)),
        }
    }

    fn fail(&self, job: &Job, why: String) {
        self.report.lock().unwrap_or_else(|p| p.into_inner()).failed.push((job.path.clone(), why));
    }

    /// The asset drawn now taken away (from the renderer's scene too).
    fn put_away(&mut self, io: &Io) {
        if let Some(mut drawing) = self.drawing.take() {
            let mut delta = self.pool.pop().unwrap_or_default();
            drawing.stage.clear(&mut delta);
            io.send(self.delta, delta);
            drop(drawing);
            if let Some(mail) = &self.mail {
                release_dropped(&self.registry, mail);
            }
        }
    }

    /// The next asset that needs the GPU begun (pictures done on the way).
    fn next(&mut self) {
        while self.drawing.is_none() {
            let Some(job) = self.jobs.pop_front() else { return };
            // Drawn already in this run, under its other name.
            if self.index.items.values().any(|item| item.key == job.key) {
                self.index.items.insert(job.path.clone(), job.item());
                continue;
            }
            let mail = self.mail.clone().expect("made before planning");
            let stage = match job.how {
                How::Picture => {
                    let png = picture_png(&self.content.join(&job.path));
                    self.save(&job, png);
                    continue;
                }
                How::Output => Preview::new_in(self.registry.clone(), mail, &self.content, &job.path)
                    .map(|preview| Stage::Output(Box::new(preview))),
                How::Scene => SceneView::new(&self.registry, &mail, &self.out, &job.path, self.clear).map(|scene| Stage::Scene(Box::new(scene))),
                How::Model => SceneView::model(&self.registry, &mail, &self.out, &job.path, self.clear).map(|scene| Stage::Scene(Box::new(scene))),
            };
            match stage {
                Ok(mut stage) => {
                    let alone = match &mut stage {
                        Stage::Output(preview) => preview.stand_alone(Vec4::new(0.0, 0.0, 0.0, 1.0)),
                        Stage::Scene(_) => false,
                    };
                    let burst = stage.burst().map(|life| (life / STEP).ceil() as usize);
                    let plays = if burst.is_some() { 0 } else { (stage.plays_for() / STEP).ceil() as u32 };
                    let may_move = matches!(job.kind.as_str(), "particles" | "material" | "scene");
                    self.drawing = Some(Drawing { job, stage, plays, kept: Vec::new(), may_move, burst, back: 0, missed: 0, cut: alone.then_some(Cut::Dark) });
                }
                Err(why) => self.fail(&job, why),
            }
        }
    }

    /// None left: the index written, what nothing names deleted, done.
    fn finish(&mut self) {
        self.finished = true;
        let dir = folder(&self.out);
        let index = serde_json::to_string_pretty(&self.index).unwrap_or_default();
        let wrote = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(dir.join(INDEX), index));
        let mut report = self.report.lock().unwrap_or_else(|p| p.into_inner());
        if let Err(err) = wrote {
            report.failed.push((INDEX.to_owned(), err.to_string()));
        }
        let named: std::collections::BTreeSet<&str> = self.index.items.values().map(|i| i.file.as_str()).collect();
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".png") && !named.contains(name.as_str()) && std::fs::remove_file(entry.path()).is_ok() {
                report.removed += 1;
            }
        }
        self.done.store(true, Ordering::SeqCst);
    }
}

#[okami_block::block]
impl Block for Thumbnails {
    fn process(&mut self, io: &Io) {
        self.pool.extend(io.receive(self.returned));
        if self.finished {
            return;
        }
        if !self.planned {
            self.planned = true;
            self.mail = Some(self.asset_mail(io));
            self.plan();
        }
        let back = io.read(self.frame).clone();
        if let Some(drawing) = &mut self.drawing {
            match back {
                Some(_) => drawing.back += 1,
                None => drawing.missed += 1,
            }
            let mut done = None;
            if drawing.back >= FRAMES + drawing.plays
                && let Some(image) = &back
            {
                done = drawing.keep(image);
            }
            if let Some(png) = done {
                let job = drawing.job.clone();
                self.save(&job, png);
                self.put_away(io);
            } else if drawing.missed > MISSES {
                let job = drawing.job.clone();
                self.fail(&job, "no frame came back from the renderer".into());
                self.put_away(io);
            }
        }
        self.next();
        match &mut self.drawing {
            Some(drawing) => {
                let mut delta = self.pool.pop().unwrap_or_default();
                // Still until its assets are there, then on, a step a frame.
                let time = TIME + f64::from((drawing.back + 1).saturating_sub(FRAMES)) * STEP;
                drawing.stage.frame(time, &mut delta);
                io.send(self.delta, delta);
                io.send(self.asked, ());
            }
            None => self.finish(),
        }
    }
}

/// The thumbnails workstream's root.
pub type ThumbnailsRoot = Phased<AwaitThumbnail, Thumbnails, Repeat>;
