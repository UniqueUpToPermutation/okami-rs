//! The **encode** workstream (owner, 2026-12-05: "your jpeg encoder should
//! be visible as a block in its own workstream"): frames drawn by the
//! preview, encoded as JPEG (base64) for the inspector, on a thread of its
//! own, so encoding one frame overlaps drawing the next.
//!
//! ```text
//!  encode (Phased)
//!  ├── begin     AwaitFrames: waits for frames
//!  ├── parallel  JpegEncoder: each as a `frame` event, mailed to the link
//!  └── end       Repeat
//! ```
//!
//! Every frame is encoded (not only the newest): each one sent is counted
//! by the preview until the inspector acknowledges it, so one skipped
//! would never be. One that fails to encode is said as an error and mailed
//! back as `unsent`, which the preview counts as acknowledged.

use base64::Engine as _;
use okami_block::{
    Block, Engine, In, Inbox, Io, MailReceiver, MailSender, Out, Outbox, Phased, Ports, Repeat, Tag, Workstream,
    WorkstreamId,
};

use crate::{Image, vscode_link::VsCodeMail};

const FRAMES: Tag<Vec<Image>> = Tag::named("okami_preview::frames");

/// `{"type":"frame","width":..,"height":..,"jpeg":..}`: the same in every
/// program's events; `tab` the picture's target, if the image names one
/// (the scene editor's: its tab).
#[derive(serde::Serialize)]
#[serde(tag = "type", rename = "frame")]
struct FrameEvent {
    #[serde(skip_serializing_if = "Option::is_none")]
    tab: Option<String>,
    width: u32,
    height: u32,
    jpeg: String,
}

/// Keeps the `encode` workstream asleep until the renderer has drawn a
/// frame of the preview, then hands every frame that came on to
/// [`JpegEncoder`].
#[derive(Ports, Default)]
pub struct AwaitFrames {
    #[inbox]
    pub frames: Inbox<Image>,
    #[output(provides = FRAMES)]
    pub waiting: Out<Vec<Image>>,
}

#[okami_block::block]
impl Block for AwaitFrames {
    fn process(&mut self, io: &Io) {
        if io.wait(self.frames, None) == okami_block::Waited::Interrupted {
            return;
        }
        io.write(self.waiting).extend(io.receive(self.frames));
    }
}

/// Compresses each rendered frame to a JPEG (at `quality`), so the preview
/// panel in VS Code can show it; base64 in a `frame` event, mailed to the
/// vscode-link workstream to be written out.
///
/// Its own workstream, so encoding never slows the rendering. A frame that
/// fails to encode is mailed to `unsent`, so the preview doesn't wait for
/// it to be shown before drawing the next.
#[derive(Ports)]
pub struct JpegEncoder {
    quality: u8,
    #[input(take, requests = FRAMES)]
    pub frames: In<Vec<Image>>,
    /// Events for the vscode-link workstream.
    #[outbox]
    pub encoded: Outbox<VsCodeMail>,
    /// A frame that won't be sent (it failed to encode): its target.
    #[outbox]
    pub unsent: Outbox<Option<String>>,
}

impl JpegEncoder {
    pub fn new(quality: u8) -> Self {
        Self { quality, frames: In::default(), encoded: Outbox::default(), unsent: Outbox::default() }
    }
}

#[okami_block::block]
impl Block for JpegEncoder {
    fn process(&mut self, io: &Io) {
        for image in io.take(self.frames) {
            match image.jpeg(self.quality) {
                Ok(jpeg) => {
                    let jpeg = base64::engine::general_purpose::STANDARD.encode(jpeg);
                    let frame = FrameEvent { tab: image.target.clone(), width: image.width, height: image.height, jpeg };
                    io.send(self.encoded, VsCodeMail::event(&frame));
                }
                Err(message) => {
                    io.send(self.encoded, VsCodeMail::error(format!("encoding a frame: {message}")));
                    io.send(self.unsent, image.target.clone());
                }
            }
        }
    }
}

/// The encode workstream, added to an engine: how to reach it.
pub struct EncodeHandles {
    pub id: WorkstreamId,
    /// Its inbox: frames to encode (link a block's outbox to it, or post
    /// with [`sender`](Self::sender)).
    pub frames: Inbox<Image>,
    /// What says a frame failed to encode (link it, or
    /// [`listen_unsent`](Self::listen_unsent)).
    pub unsent: Outbox<Option<String>>,
}

impl EncodeHandles {
    /// To post frames from outside the engine (tests: a program links a
    /// block's outbox).
    pub fn sender(&self, engine: &Engine) -> Result<MailSender<Image>, String> {
        engine.sender(self.frames).map_err(|err| err.to_string())
    }

    /// Frames that failed to encode, outside the engine (tests).
    pub fn listen_unsent(&self, engine: &mut Engine) -> Result<MailReceiver<Option<String>>, String> {
        engine.listen(self.unsent, okami_block::Delivery::default()).map_err(|err| err.to_string())
    }
}

/// Add the encode workstream to `engine`, its frames mailed to `link`
/// (the vscode-link workstream's inbox).
pub fn add_encoder(engine: &mut Engine, quality: u8, link: Inbox<VsCodeMail>) -> Result<EncodeHandles, String> {
    let root = Phased::new(AwaitFrames::default(), JpegEncoder::new(quality), Repeat::default());
    let id = engine.add("encode", Workstream::build(root).map_err(|err| err.to_string())?);
    engine.set_icon(id, "file-media").map_err(|err| err.to_string())?;
    let root = engine.root::<Phased<AwaitFrames, JpegEncoder, Repeat>>(id).map_err(|err| err.to_string())?;
    let inbox = engine.get(root.begin).map_err(|err| err.to_string())?.frames;
    let encoder = engine.get(root.parallel).map_err(|err| err.to_string())?;
    let (encoded, unsent) = (encoder.encoded, encoder.unsent);
    engine.connect_mail(encoded, link).map_err(|err| err.to_string())?;
    Ok(EncodeHandles { id, frames: inbox, unsent })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vscode_link::{Written, add_vscode_link};

    #[test]
    fn every_frame_is_encoded_and_written_by_the_network() {
        let out = Written::default();
        let mut engine = Engine::new();
        let link = add_vscode_link::<okami_protocol::scene::TabCommand>(&mut engine, Box::new(out.clone()), "test").unwrap();
        let encoder = add_encoder(&mut engine, 85, link.inbox).unwrap();
        let (frames, unsent) = (encoder.sender(&engine).unwrap(), encoder.listen_unsent(&mut engine).unwrap());
        let image = || Image { width: 4, height: 4, pixels: vec![200; 4 * 4 * 4], ..Image::default() };
        frames.send(image());
        frames.send(image());
        // Each stepped once it has mail (Begin waits for it, with no time
        // limit): the encoder, then the link it mailed.
        engine.workstream_mut(encoder.id).unwrap().step();
        engine.workstream_mut(link.id).unwrap().step();
        let lines = out.lines();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines.iter().all(|l| l.starts_with(r#"{"type":"frame","width":4,"height":4,"jpeg":""#)));
        assert!(unsent.try_recv().is_none());
        for id in [link.id, encoder.id] {
            assert!(engine.workstream(id).unwrap().failures().is_empty());
        }
    }
}
