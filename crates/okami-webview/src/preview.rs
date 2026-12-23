//! Previews of content files, decoded in the webview: png/jpg thumbnails
//! (≤ [`THUMB_SIDE`] px) and fonts (added to egui as a font family of their
//! own, drawn as "Aa"). Used by the content browser's tiles and by the
//! Properties view's header; the bytes come from the extension (`read` →
//! `bytes`), base64 in JSON.

use std::collections::{HashMap, VecDeque};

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
            Some(Kind::Image) => match image::load_from_memory(&bytes) {
                Ok(image) => {
                    let size = [image.width(), image.height()];
                    let thumb = image.thumbnail(THUMB_SIDE, THUMB_SIDE).to_rgba8();
                    let pixels = egui::ColorImage::from_rgba_unmultiplied(
                        [thumb.width() as usize, thumb.height() as usize],
                        thumb.as_raw(),
                    );
                    let texture = ctx.load_texture(format!("content:{path}"), pixels, egui::TextureOptions::LINEAR);
                    Preview::Image { texture, size }
                }
                Err(err) => Preview::Failed(err.to_string()),
            },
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
}
