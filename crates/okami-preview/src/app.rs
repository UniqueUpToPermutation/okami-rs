//! `okami-material-preview` as a program: every piece a workstream of one
//! block engine, each on a thread of its own, all shown under VS Code's
//! Workstreams (owner, 2026-12-05: "I want everything to be in blocks
//! where I can verify the structure of your code").
//!
//! ```text
//!  stdin        ReadStdin: a line per step ──mail──▶ vscode-link                 (not joined)
//!  vscode-link  commands ──▶ AwaitPreview; events, frames, snapshots ──▶ stdout
//!  preview      AwaitPreview → PreviewMaterial → Repeat (crate::blocks)
//!  render       the renderer, offscreen, ending in Readback ──▶ AwaitPreview (crate::viewport)
//!  encode       AwaitPreview's frames as JPEG ──▶ vscode-link; unsent ──▶ AwaitPreview
//! ```
//!
//! The main thread only publishes the engine's structure to VS Code (by
//! the link) when it changes, until `quit` (or stdin closing).

use std::{
    io::{BufRead, Write},
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

use okami_block::{Engine, Phase, Phased, Repeat, Workstream, WorkstreamId};

use crate::{
    blocks::{AwaitPreview, PreviewMaterial, PreviewRoot},
    encode::add_encoder,
    vscode_link::{VsCodeMail, ReadStdin, Threads, add_vscode_link, add_reader},
    viewport::{Viewport, add_render},
};

/// Pixels on a side (the inspector scales the frame to fit).
pub const SIZE: u32 = 512;
const JPEG_QUALITY: u8 = 85;
/// How often the main thread looks for a changed engine, or `quit`.
const PUBLISH: Duration = Duration::from_millis(50);

/// The program's engine, its workstreams added and linked, not started.
pub struct App {
    pub engine: Engine,
    /// Every workstream to run, the one reading stdin last (it isn't
    /// joined: a read of stdin can't be cancelled everywhere).
    pub workstreams: Vec<WorkstreamId>,
    pub stdin: Option<WorkstreamId>,
    /// The link's inbox: snapshots, logged errors.
    pub link: okami_block::MailSender<VsCodeMail>,
    /// Set when the inspector says `quit` (or stdin closes).
    pub quit: Arc<AtomicBool>,
}

/// The material `material` of `content`, previewed: commands read from
/// `input` (`None`: nothing reads), everything said written to `output`,
/// shown in VS Code as `app`.
pub fn build(
    content: &Path,
    material: &str,
    input: Option<Box<dyn BufRead + Send>>,
    output: Box<dyn Write + Send>,
    app: String,
) -> Result<App, String> {
    let err = |err: okami_block::EngineError| err.to_string();
    let mut engine = Engine::new();
    let viewport = Viewport::new((SIZE, SIZE))?;
    let (render, readback) = add_render(&mut engine, &viewport, &okami_visual::runtime::RenderSettings::default())?;
    let link = add_vscode_link::<crate::Command>(&mut engine, output, app)?;
    let encoder = add_encoder(&mut engine, JPEG_QUALITY, link.inbox)?;
    let stdin = match input {
        Some(input) => Some(add_reader(&mut engine, link.inbox, ReadStdin::from(input))?),
        None => None,
    };

    let quit = Arc::new(AtomicBool::new(false));
    let root = Phased::new(AwaitPreview::new(quit.clone()), PreviewMaterial::new(content, material), Repeat::default())
        .named(Phase::Begin, "await work")
        .named(Phase::Parallel, "preview material");
    let preview = engine.add("preview", Workstream::build(root).map_err(|err| err.to_string())?);
    engine.set_icon(preview, "symbol-color").map_err(err)?;
    let root = engine.root::<PreviewRoot>(preview).map_err(err)?;
    let begin = engine.get(root.begin).map_err(err)?;
    let (commands, drawn, unsent, frames) = (begin.commands, begin.drawn, begin.unsent, begin.frames);
    let events = engine.get(root.parallel).map_err(err)?.events;
    engine.connect_mail(link.commands, commands).map_err(err)?;
    engine.connect_mail(readback, drawn).map_err(err)?;
    engine.connect_mail(encoder.unsent, unsent).map_err(err)?;
    engine.connect_mail(frames, encoder.frames).map_err(err)?;
    engine.connect_mail(events, link.inbox).map_err(err)?;

    let mut workstreams = vec![link.id, encoder.id, render, preview];
    workstreams.extend(stdin);
    Ok(App { engine, workstreams, stdin, link: link.mail, quit })
}

impl App {
    /// Run every workstream on its thread until `quit`, the main thread
    /// publishing the engine to VS Code whenever it changes.
    pub fn run(mut self) {
        let mut running = Threads::default();
        for &id in &self.workstreams {
            running.start(&mut self.engine, "okami-preview", id, Some(id) != self.stdin);
        }
        let mut published = None;
        while !self.quit.load(Ordering::SeqCst) {
            if published != Some(self.engine.revision()) {
                published = Some(self.engine.revision());
                self.link.send(VsCodeMail::Publish(Arc::new(self.engine.snapshot())));
            }
            thread::sleep(PUBLISH);
        }
        running.stop();
    }
}
