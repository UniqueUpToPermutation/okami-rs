//! Previews of content files, decoded in the webview: png/jpg thumbnails
//! (≤ [`THUMB_SIDE`] px) and fonts (added to egui as a font family of their
//! own, drawn as "Aa"). Used by the content browser's tiles and by the
//! Properties view's header; the bytes come from the extension (`read` →
//! `bytes`), base64 in JSON.

use std::{
    collections::{HashMap, VecDeque},
    io::Cursor,
    sync::Arc,
};

use base64::Engine as _;
use egui::{FontFamily, TextureHandle};

/// Thumbnails are decoded at most this big (pixels per side).
pub const THUMB_SIDE: u32 = 256;
const IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg"];
const FONT_EXTENSIONS: &[&str] = &["ttf", "otf"];

/// A file's preview (cheap to clone: a texture handle is counted).
#[derive(Clone)]
pub enum Preview {
    /// Asked for its bytes.
    Requested,
    /// `size`: the full image's, in pixels.
    Image { texture: TextureHandle, size: [u32; 2] },
    /// An animated PNG (a thumbnail that moves): its frames, each shown for
    /// `period` seconds.
    Loop { frames: Arc<[TextureHandle]>, size: [u32; 2], period: f64 },
    Font { family: FontFamily },
    Failed(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Image,
    Font,
}

fn kind(path: &str) -> Option<Kind> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name.rsplit_once('.')?.1;
    if IMAGE_EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext)) {
        Some(Kind::Image)
    } else if FONT_EXTENSIONS.iter().any(|e| e.eq_ignore_ascii_case(ext)) {
        Some(Kind::Font)
    } else {
        None
    }
}

/// Whether `path` is a kind of file with a preview.
pub fn has_preview(path: &str) -> bool {
    kind(path).is_some()
}

/// TrueType, OpenType, or a collection.
fn looks_like_font(bytes: &[u8]) -> bool {
    matches!(bytes.get(..4), Some([0, 1, 0, 0] | b"OTTO" | b"true" | b"ttcf"))
}

/// The most frames of an animated PNG that are kept.
const MOST_FRAMES: usize = 64;

fn texture(ctx: &egui::Context, path: &str, image: &image::RgbaImage) -> TextureHandle {
    let size = [image.width() as usize, image.height() as usize];
    let pixels = egui::ColorImage::from_rgba_unmultiplied(size, image.as_raw());
    ctx.load_texture(format!("content:{path}"), pixels, egui::TextureOptions::LINEAR)
}

/// The animated PNG `bytes`; `None`: it isn't one.
fn animation(ctx: &egui::Context, path: &str, bytes: &[u8]) -> Option<Preview> {
    use image::{AnimationDecoder as _, codecs::png::PngDecoder};
    let decoder = PngDecoder::new(Cursor::new(bytes)).ok().filter(|d| d.is_apng().unwrap_or(false))?;
    let mut size = [0; 2];
    let mut period = 0.0;
    let mut frames = Vec::new();
    for frame in decoder.apng().ok()?.into_frames().take(MOST_FRAMES) {
        let frame = frame.ok()?;
        period = f64::from(frame.delay().numer_denom_ms().0) / f64::from(frame.delay().numer_denom_ms().1.max(1)) / 1000.0;
        let image = frame.into_buffer();
        size = [image.width(), image.height()];
        let small = image::DynamicImage::ImageRgba8(image).thumbnail(THUMB_SIDE, THUMB_SIDE).to_rgba8();
        frames.push(texture(ctx, path, &small));
    }
    (!frames.is_empty()).then(|| Preview::Loop { frames: frames.into(), size, period: period.max(0.02) })
}

impl Preview {
    /// The picture to show now, if it is one, and its full size; one that
    /// moves asks to be drawn again when its next frame is due.
    pub fn picture(&self, ctx: &egui::Context) -> Option<(egui::TextureId, [u32; 2])> {
        match self {
            Self::Image { texture, size } => Some((texture.id(), *size)),
            Self::Loop { frames, size, period } => {
                let at = ctx.input(|i| i.time) / period;
                ctx.request_repaint_after(std::time::Duration::from_secs_f64((1.0 - at.fract()) * period));
                Some((frames.get(at as usize % frames.len())?.id(), *size))
            }
            _ => None,
        }
    }
}

/// Previews by path, each for a modification time (a changed file is
/// previewed again).
#[derive(Default)]
pub struct Previews {
    map: HashMap<String, (f64, Preview)>,
    /// Bytes waiting to be decoded (one per frame: they can be big).
    queue: VecDeque<(String, f64, Vec<u8>)>,
}

impl Previews {
    /// Whether `path` (modified at `mtime`) needs its bytes asked for; if
    /// so, it's now marked as asked.
    pub fn request(&mut self, path: &str, mtime: f64) -> bool {
        if !has_preview(path) || self.map.get(path).is_some_and(|(at, _)| *at == mtime) {
            return false;
        }
        self.map.insert(path.to_owned(), (mtime, Preview::Requested));
        true
    }

    /// Whether `path` needs its bytes asked for, whatever its time (asked
    /// for once: the answer's time is the file's); if so, it's now marked
    /// as asked.
    pub fn request_once(&mut self, path: &str) -> bool {
        if !has_preview(path) || self.map.contains_key(path) {
            return false;
        }
        self.map.insert(path.to_owned(), (0.0, Preview::Requested));
        true
    }

    pub fn get(&self, path: &str) -> Option<&Preview> {
        self.map.get(path).map(|(_, p)| p)
    }

    /// The extension's answer to `read`: base64 `data`, or why not.
    pub fn receive(&mut self, path: String, mtime: f64, data: Option<String>, error: Option<String>) {
        let bytes = data
            .ok_or_else(|| error.unwrap_or_else(|| "no data".into()))
            .and_then(|data| base64::engine::general_purpose::STANDARD.decode(data).map_err(|err| err.to_string()));
        match bytes {
            Ok(bytes) => self.queue.push_back((path, mtime, bytes)),
            Err(err) => {
                self.map.insert(path, (mtime, Preview::Failed(err)));
            }
        }
    }

    /// Keep only the previews whose path passes `keep`.
    pub fn retain(&mut self, mut keep: impl FnMut(&str) -> bool) {
        self.map.retain(|p, _| keep(p));
    }

    /// Decode one waiting file (a frame's worth of work).
    pub fn decode_one(&mut self, ctx: &egui::Context) {
        let Some((path, mtime, bytes)) = self.queue.pop_front() else { return };
        let preview = match kind(&path) {
            Some(Kind::Image) => animation(ctx, &path, &bytes).unwrap_or_else(|| match image::load_from_memory(&bytes) {
                Ok(image) => {
                    let size = [image.width(), image.height()];
                    let texture = texture(ctx, &path, &image.thumbnail(THUMB_SIDE, THUMB_SIDE).to_rgba8());
                    Preview::Image { texture, size }
                }
                Err(err) => Preview::Failed(err.to_string()),
            }),
            Some(Kind::Font) if looks_like_font(&bytes) => {
                // A family of its own, named by path and time, so a changed
                // file is loaded again. egui skips a font it can't parse.
                let name = format!("content:{path}@{mtime}");
                let family = FontFamily::Name(name.as_str().into());
                ctx.add_font(egui::epaint::text::FontInsert {
                    name,
                    data: egui::FontData::from_owned(bytes),
                    families: vec![egui::epaint::text::InsertFontFamily {
                        family: family.clone(),
                        priority: egui::epaint::text::FontPriority::Highest,
                    }],
                });
                Preview::Font { family }
            }
            Some(Kind::Font) => Preview::Failed("not a TrueType or OpenType font".into()),
            None => return,
        };
        self.map.insert(path, (mtime, preview));
        ctx.request_repaint();
    }

    /// Whether decoding is waiting (so the UI should draw again soon).
    pub fn busy(&self) -> bool {
        !self.queue.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requested_once_per_version() {
        let mut p = Previews::default();
        assert!(p.request("a/b.PNG", 1.0));
        assert!(!p.request("a/b.PNG", 1.0));
        assert!(p.request("a/b.PNG", 2.0), "changed on disk");
        assert!(!p.request("notes.txt", 1.0), "no preview for this kind");
        assert!(has_preview("f.otf") && !has_preview("f"));
    }

    #[test]
    fn broken_input_fails_quietly() {
        let ctx = egui::Context::default();
        let mut p = Previews::default();
        p.receive("x.png".into(), 0.0, Some("!".into()), None);
        p.receive("y.png".into(), 0.0, Some("AAAA".into()), None);
        p.receive("f.ttf".into(), 0.0, Some("AAEAAAAA".into()), None);
        p.receive("z.png".into(), 0.0, None, Some("too big".into()));
        for _ in 0..3 {
            p.decode_one(&ctx);
        }
        for path in ["x.png", "y.png", "z.png"] {
            assert!(matches!(p.get(path), Some(Preview::Failed(_))), "{path}");
        }
        assert!(!p.busy());
    }

    /// An animated PNG plays; a still one doesn't.
    #[test]
    fn a_loop_plays() {
        // 1 × 1, red then green, 0.1 s each.
        const LOOP: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAACGFjVEwAAAACAAAAAPONk3AAAAAaZmNUTAAAAAAAAAABAAAAAQAAAAAAAAAAAAEACgAAWn8w0AAAAA1JREFUeJxj+M/A8B8ABQAB/4mZPR0AAAAaZmNUTAAAAAEAAAABAAAAAQAAAAAAAAAAAAEACgAAwQzaBAAAABFmZEFUAAAAAnicY2D4z/AfAAQBAf9i5+mcAAAAAElFTkSuQmCC";
        let ctx = egui::Context::default();
        let mut p = Previews::default();
        p.receive("a.png".into(), 0.0, Some(LOOP.into()), None);
        p.decode_one(&ctx);
        let Some(looped @ Preview::Loop { frames, size: [1, 1], .. }) = p.get("a.png") else { panic!("it's animated") };
        assert_eq!(frames.len(), 2);
        let mut shown = Vec::new();
        for time in [0.05, 0.15, 0.25] {
            let input = egui::RawInput { time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| shown.push(looped.picture(ui.ctx()).unwrap().0));
            assert!(out.viewport_output.values().any(|v| v.repaint_delay < std::time::Duration::from_secs(1)), "drawn again");
            out.textures_delta.clear();
        }
        shown.dedup();
        assert_eq!(shown, [frames[0].id(), frames[1].id(), frames[0].id()]);
    }
}
