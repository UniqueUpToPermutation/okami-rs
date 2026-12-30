//! **Scene thumbnails drawn by the project's own app** (`OKAMI_THUMBNAILS`
//! set; [`crate::run_thumbnails`]). okami-preview's `okami-thumbnails`
//! doesn't have the game's code, so a scene's voxel and pixel grids (the
//! game's brushes and chunk generators) and the game's other in-editor
//! blocks draw nothing there. This mode is the scene editor's helper (its
//! content, its sim paused, the editor's workstream with the game's
//! in-editor blocks) with a driver workstream in place of VS Code: it
//! shows every scene of the content folder one after another and keeps a
//! frame of each.
//!
//! ```text
//!  scene thumbnails (Phased)
//!  ├─ begin     AwaitShot: waits for the editor's next frame or event (or a short timeout)
//!  ├─ parallel  Shots: plans (once), then per scene: `resize`, `scene { text, path }`,
//!  │            `loaded` → `home`, frames (each answered with `frame`) until they stop
//!  │            changing, the last saved small; commands ──▶ editor
//!  └─ end       Repeat
//!  editor … drawn ──Image──▶ AwaitShot;  events ──VsCodeMail──▶ AwaitShot
//! ```
//!
//! The pictures go into `<out>/@thumbnails/game/` with an index of their
//! own ([`GAME`]), beside okami's; VS Code takes a scene's from there
//! when it's there. Each is keyed by what okami's would be (the compiled
//! scene, its generators, the content's manifest) and the app's build
//! (`stamp`: the game's code makes what brushes make), so only what
//! changed is drawn again. A scene that draws nothing (a frame of its
//! background alone: a controller prefab's) isn't kept: okami's thumbnail
//! (its icons) stays.

use std::{
    collections::{BTreeSet, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use okami_block::{Block, Engine, In, Inbox, Io, Out, Outbox, Phase, Phased, Ports, Repeat, Tag, Waited, Workstream, WorkstreamId};
use okami_preview::{
    Image,
    vscode_link::VsCodeMail,
    thumbnails::{DRAWN, FOLDER, INDEX, Index, Item, Report, VERSION, How, looping, plan, small_png},
};
use okami_protocol::scene::{SceneCommand, SceneEvent, TabCommand};

/// The environment variable: set (to anything), the app draws its scenes'
/// thumbnails and exits.
pub const THUMBNAILS_VAR: &str = "OKAMI_THUMBNAILS";
/// Their folder, in okami's thumbnails folder.
pub const GAME: &str = "game";
/// How long the driver waits for the editor's next frame or event before
/// it looks at the clock again.
const WAIT: Duration = Duration::from_millis(250);
/// A scene that hasn't loaded by then won't.
const LOAD_TIMEOUT: Duration = Duration::from_secs(60);
/// A scene still changing after this long is kept as it is (one that
/// animates never stops).
const SETTLE_TIMEOUT: Duration = Duration::from_secs(20);
/// Frames taken of each scene at least (its assets and brushes arrive over
/// the first steps), and how many the same in a row mean it's done.
const MIN_FRAMES: u32 = 8;
const SAME_FRAMES: u32 = 3;
/// One that changes by itself plays this long before its loop is recorded
/// (its emitters need a while to have given something off).
const PLAY: Duration = Duration::from_millis(1500);

/// What the driver draws: the content folder, where it's built, and the
/// app's build (part of every key).
#[derive(Debug, Clone)]
pub struct ThumbnailRun {
    pub content: PathBuf,
    pub out: PathBuf,
    pub stamp: String,
    /// How it went, for the program to print.
    pub report: Arc<Mutex<Report>>,
}

impl ThumbnailRun {
    /// The folder the pictures go in.
    pub fn folder(&self) -> PathBuf {
        game_folder(&self.out)
    }
}

/// The game's thumbnails' folder of the built content folder `out`.
pub fn game_folder(out: &Path) -> PathBuf {
    out.join(FOLDER).join(GAME)
}

/// [`AwaitShot`] → [`Shots`]: what came from the editor since the last step.
const INPUT: Tag<ShotInput> = Tag::named("okami_editor::thumbnails::input");

/// The editor's newest frame and what it said, since the last step.
#[derive(Debug, Clone, Default)]
pub struct ShotInput {
    pub frame: Option<Image>,
    pub events: Vec<SceneEvent>,
}

/// The driver's Begin: asleep until the editor draws or says something
/// (or [`WAIT`] passes, so timeouts are seen).
#[derive(Ports, Default)]
pub struct AwaitShot {
    /// The editor's frames (its `drawn`).
    #[inbox]
    pub frames: Inbox<Image>,
    /// What the editor says (its `events`, as the link would write them).
    #[inbox]
    pub events: Inbox<VsCodeMail>,
    #[output(provides = INPUT)]
    pub input: Out<ShotInput>,
}

impl AwaitShot {
    fn take(&self, io: &Io, input: &mut ShotInput) {
        if let Some(frame) = io.receive(self.frames).last() {
            input.frame = Some(frame);
        }
        for mail in io.receive(self.events) {
            if let VsCodeMail::Send(line) = mail
                && let Ok(event) = serde_json::from_str::<SceneEvent>(&line)
            {
                input.events.push(event);
            }
        }
    }
}

#[okami_block::block]
impl Block for AwaitShot {
    fn process(&mut self, io: &Io) {
        let mut input = ShotInput::default();
        self.take(io, &mut input);
        if input.frame.is_none() && input.events.is_empty() {
            if io.wait_any(&[self.frames.into(), self.events.into()], Some(WAIT)) == Waited::Interrupted {
                *io.write(self.input) = input;
                return; // shutting down
            }
            self.take(io, &mut input);
        }
        *io.write(self.input) = input;
    }
}

/// A scene to draw: its path in the content folder and its key.
#[derive(Debug, Clone)]
struct Shot {
    path: String,
    key: String,
}

impl Shot {
    fn item(&self) -> Item {
        Item::for_key(&self.key, "scene")
    }
}

/// The scene being drawn.
struct Taking {
    shot: Shot,
    loaded: bool,
    /// When it was sent, or loaded.
    since: Instant,
    frames: u32,
    same: u32,
    last: Option<Image>,
    /// One that changes by itself: when its next frame is recorded, and
    /// those that were.
    recording: Option<(Instant, Vec<looping::Frame>)>,
}

/// Shows the scenes one after another and keeps a frame of each (see the
/// [module docs](self)). When none are left: the index written, pictures
/// nothing names deleted, and `quit` set (the helper's main thread stops).
#[derive(Ports)]
pub struct Shots {
    run: ThumbnailRun,
    quit: Arc<AtomicBool>,
    planned: bool,
    finished: bool,
    jobs: VecDeque<Shot>,
    index: Index,
    taking: Option<Taking>,
    #[input(requests = INPUT)]
    pub input: In<ShotInput>,
    /// To the editor.
    #[outbox]
    pub commands: Outbox<TabCommand>,
}

impl Shots {
    pub fn new(run: ThumbnailRun, quit: Arc<AtomicBool>) -> Self {
        Self {
            run,
            quit,
            planned: false,
            finished: false,
            jobs: VecDeque::new(),
            index: Index { version: VERSION, ..Index::default() },
            taking: None,
            input: In::default(),
            commands: Outbox::default(),
        }
    }

    /// Every scene, those drawn from the same as last time kept.
    fn plan(&mut self) {
        let old = read(&self.run.folder());
        let mut report = self.run.report.lock().unwrap_or_else(|p| p.into_inner());
        for job in plan(&self.run.content, &self.run.out).into_iter().filter(|job| job.how == How::Scene) {
            let shot = Shot { key: format!("{} app {}", job.key, self.run.stamp), path: job.path };
            let item = shot.item();
            if old.items.get(&shot.path) == Some(&item) && self.run.folder().join(&item.file).is_file() {
                self.index.items.insert(shot.path, item);
                report.kept += 1;
            } else {
                self.jobs.push_back(shot);
            }
        }
    }

    fn fail(&self, shot: &Shot, why: String) {
        self.run.report.lock().unwrap_or_else(|p| p.into_inner()).failed.push((shot.path.clone(), why));
    }

    /// `image` kept as `shot`'s thumbnail, unless it shows nothing.
    fn save(&mut self, shot: &Shot, image: &Image) {
        if blank(image) {
            return; // okami's (its icons) stays
        }
        self.write(shot, small_png(image));
    }

    fn write(&mut self, shot: &Shot, png: Result<Vec<u8>, String>) {
        let dir = self.run.folder();
        let written = png.and_then(|png| {
            std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
            std::fs::write(dir.join(shot.item().file), png).map_err(|err| err.to_string())
        });
        match written {
            Ok(()) => {
                self.index.items.insert(shot.path.clone(), shot.item());
                self.run.report.lock().unwrap_or_else(|p| p.into_inner()).drawn.push(shot.path.clone());
            }
            Err(why) => self.fail(shot, why),
        }
    }

    /// The next scene sent to the editor (one that can't be read fails).
    fn next(&mut self, io: &Io) {
        while self.taking.is_none() {
            let Some(shot) = self.jobs.pop_front() else { return };
            match std::fs::read_to_string(self.run.content.join(&shot.path)) {
                Ok(text) => {
                    io.send(self.commands, TabCommand::default_tab(SceneCommand::Scene { text, path: Some(shot.path.clone()) }));
                    self.taking = Some(Taking { shot, loaded: false, since: Instant::now(), frames: 0, same: 0, last: None, recording: None });
                }
                Err(err) => self.fail(&shot, err.to_string()),
            }
        }
    }

    /// None left: the index written, what nothing names deleted, done.
    fn finish(&mut self) {
        self.finished = true;
        let dir = self.run.folder();
        let index = serde_json::to_string_pretty(&self.index).unwrap_or_default();
        let wrote = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(dir.join(INDEX), index));
        let mut report = self.run.report.lock().unwrap_or_else(|p| p.into_inner());
        if let Err(err) = wrote {
            report.failed.push((INDEX.to_owned(), err.to_string()));
        }
        let named: BTreeSet<&str> = self.index.items.values().map(|i| i.file.as_str()).collect();
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.ends_with(".png") && !named.contains(name.as_str()) && std::fs::remove_file(entry.path()).is_ok() {
                report.removed += 1;
            }
        }
        self.quit.store(true, Ordering::SeqCst);
    }
}

#[okami_block::block]
impl Block for Shots {
    fn process(&mut self, io: &Io) {
        if self.finished {
            return;
        }
        if !self.planned {
            self.planned = true;
            self.plan();
            // One tab, the default: its picture, then each scene in turn.
            io.send(self.commands, TabCommand::default_tab(SceneCommand::Open { path: None }));
            io.send(self.commands, TabCommand::default_tab(SceneCommand::Resize { width: DRAWN, height: DRAWN }));
        }
        let input = io.read(self.input).clone();
        if input.frame.is_some() {
            // Shown: the next may come.
            io.send(self.commands, TabCommand::default_tab(SceneCommand::Frame));
        }
        let mut done: Option<Result<Option<Image>, String>> = None;
        if let Some(taking) = &mut self.taking {
            for event in &input.events {
                match event {
                    SceneEvent::Loaded { .. } if !taking.loaded => {
                        taking.loaded = true;
                        taking.since = Instant::now();
                        // Its camera, else all of it in view.
                        io.send(self.commands, TabCommand::default_tab(SceneCommand::Home));
                    }
                    SceneEvent::Error { message } if !taking.loaded => done = Some(Err(message.clone())),
                    _ => {}
                }
            }
            if taking.loaded
                && let Some(frame) = input.frame
            {
                taking.frames += 1;
                // It plays by itself, in real time: its loop recorded so too.
                if frame.animated && taking.recording.is_none() {
                    taking.recording = Some((Instant::now() + PLAY, Vec::new()));
                }
                if let Some((next, kept)) = &mut taking.recording
                    && Instant::now() >= *next
                {
                    *next += Duration::from_secs(1) / u32::from(looping::RATE);
                    match looping::small(&frame) {
                        Ok(small) => kept.push(small),
                        Err(why) => done = Some(Err(why)),
                    }
                }
                let same = taking.last.as_ref().is_some_and(|last| last.pixels == frame.pixels);
                taking.same = if same { taking.same + 1 } else { 0 };
                taking.last = Some(frame);
            }
            let waited = taking.since.elapsed();
            if done.is_none() {
                let recorded = taking.recording.as_ref().map(|(_, kept)| kept.len() >= looping::FRAMES + looping::FADE);
                if !taking.loaded && waited > LOAD_TIMEOUT {
                    done = Some(Err("it didn't load".into()));
                } else if taking.loaded
                    && (recorded.unwrap_or(taking.frames >= MIN_FRAMES && taking.same + 1 >= SAME_FRAMES) || waited > SETTLE_TIMEOUT)
                {
                    // Still, its loop recorded, or as it is after long enough.
                    done = Some(Ok(taking.last.take()));
                }
            }
        }
        if let Some(result) = done
            && let Some(taking) = self.taking.take()
        {
            match result {
                Ok(Some(image)) => match taking.recording {
                    Some((_, kept)) if looping::moves(&kept) && !blank(&image) => {
                        self.write(&taking.shot, looping::png(&looping::come_round(kept, looping::FADE)));
                    }
                    _ => self.save(&taking.shot, &image),
                },
                Ok(None) => self.fail(&taking.shot, "no frame came back".into()),
                Err(why) => self.fail(&taking.shot, why),
            }
        }
        self.next(io);
        if self.taking.is_none() {
            self.finish();
        }
    }
}

/// The driver workstream's root.
pub type ShotsRoot = Phased<AwaitShot, Shots, Repeat>;

/// The driver workstream, added: its mail to wire to the editor's.
pub struct ShotsHandles {
    pub id: WorkstreamId,
    /// ◀ the editor's `drawn`.
    pub frames: Inbox<Image>,
    /// ◀ the editor's `events`.
    pub events: Inbox<VsCodeMail>,
    /// ▶ the editor's `commands`.
    pub commands: Outbox<TabCommand>,
}

/// Add the scene thumbnails' driver to `engine`, drawing `run`'s scenes;
/// it sets `quit` when they're done.
pub fn add_shots(engine: &mut Engine, run: ThumbnailRun, quit: Arc<AtomicBool>) -> Result<ShotsHandles, okami_engine::ModuleError> {
    let root = Phased::new(AwaitShot::default(), Shots::new(run, quit), Repeat::default())
        .named(Phase::Begin, "await frame")
        .named(Phase::Parallel, "draw scenes");
    let id = engine.add("scene thumbnails", Workstream::build(root)?);
    engine.set_icon(id, "file-media")?;
    let root = engine.root::<ShotsRoot>(id)?;
    let begin = engine.get(root.begin)?;
    let (frames, events) = (begin.frames, begin.events);
    let commands = engine.get(root.parallel)?.commands;
    Ok(ShotsHandles { id, frames, events, commands })
}

/// Whether `image` is one colour: nothing drawn on the background.
fn blank(image: &Image) -> bool {
    let (pixels, _) = image.pixels.as_chunks::<4>();
    let Some((first, rest)) = pixels.split_first() else { return true };
    rest.iter().all(|p| p == first)
}

/// The game's index in `dir` (empty if there's none, or it's of another
/// version).
fn read(dir: &Path) -> Index {
    std::fs::read_to_string(dir.join(INDEX))
        .ok()
        .and_then(|text| serde_json::from_str::<Index>(&text).ok())
        .filter(|index| index.version == VERSION)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_of_one_colour_is_blank() {
        let image = |pixels: Vec<u8>| Image { width: 2, height: 1, pixels, ..Image::default() };
        assert!(blank(&image(vec![1, 2, 3, 255, 1, 2, 3, 255])));
        assert!(!blank(&image(vec![1, 2, 3, 255, 1, 2, 4, 255])));
    }
}
