//! Heightmaps and paint as the scene editor changes them
//! (docs/design/terrain-brushes.md §4, §5): read from their pictures in the
//! content folder, and written back there; kept beside a scene's backup.

use std::{
    collections::{BTreeMap, HashMap},
    io::Cursor,
    path::{Path, PathBuf},
};

use image::{ImageBuffer, ImageFormat, Luma, RgbImage};
use okami_geometry::Heights;
use okami_visual::{
    CollectionTexture, TextureCollection,
    okami_asset::{ContentPort, Resource, Weights, registry},
};

/// What a picture is of, by its name (`hills.heightmap.png`, `hills.weights.png`).
#[derive(Debug, Clone, PartialEq)]
pub enum Picture {
    Heights(Heights),
    Weights(Weights),
}

/// What paint's pictures' names end in.
const WEIGHTS: &str = ".weights.png";

impl Picture {
    /// The same, sharing every section.
    pub fn is(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Heights(a), Self::Heights(b)) => a.changed(b).is_some_and(|sections| sections.is_empty()),
            (Self::Weights(a), Self::Weights(b)) => a.changed(b).is_some_and(|sections| sections.is_empty()),
            _ => false,
        }
    }
}

/// `collection` with its textures as `picture` has their files (`None`: as
/// the file is). `None`: they are already.
pub fn shown<'a>(collection: &TextureCollection, picture: impl Fn(&str) -> Option<&'a Picture>) -> Option<TextureCollection> {
    let mut made = None;
    for (name, texture) in &collection.textures {
        let (file, now) = match texture {
            CollectionTexture::Height(t) => (t.file.path(), t.changed().cloned().map(Picture::Heights)),
            CollectionTexture::Weights(t) => (t.file.path(), t.changed().cloned().map(Picture::Weights)),
        };
        let to = picture(file);
        if now.as_ref().zip(to).is_some_and(|(now, to)| now.is(to)) || (now.is_none() && to.is_none()) {
            continue;
        }
        match (made.get_or_insert_with(|| collection.clone()).textures.get_mut(name), to) {
            (Some(CollectionTexture::Height(t)), Some(Picture::Heights(heights))) => t.set_changed(Some(heights.clone())),
            (Some(CollectionTexture::Weights(t)), Some(Picture::Weights(weights))) => t.set_changed(Some(weights.clone())),
            (Some(CollectionTexture::Height(t)), _) => t.set_changed(None),
            (Some(CollectionTexture::Weights(t)), _) => t.set_changed(None),
            (None, _) => {}
        }
    }
    made
}

/// The paint a scene names before it's first saved, so that what loads the scene finds
/// it: unpainted, as long as it's held.
pub fn unsaved(file: &str, weights: Weights) -> Resource<Weights> {
    weights.insert(registry(), &ContentPort::made_in_code(|_| {}), file)
}

/// Pictures by their paths in the content folder, as a scene has them.
pub type Pictures = BTreeMap<String, Picture>;

fn read(file: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(file).map_err(|err| format!("{}: {err}", file.display()))
}

fn write(file: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(file, bytes).map_err(|err| format!("{}: {err}", file.display()))
}

/// What the picture `file` is, as its importer reads it.
fn decode(file: &str, bytes: &[u8]) -> Result<Picture, String> {
    let image = image::load_from_memory(bytes).map_err(|err| format!("{file}: {err}"))?;
    let size = (image.width(), image.height());
    if file.ends_with(WEIGHTS) {
        return Weights::from_picture(size.into(), image.into_rgb8().as_raw()).map(Picture::Weights).map_err(|err| format!("{file}: {err}"));
    }
    let heights = Heights::new(size.0, size.1, image.into_luma16().as_raw());
    heights.map(Picture::Heights).ok_or_else(|| format!("{file}: a picture with nothing in it"))
}

/// Heights as a grey picture, 16 bits a pixel; paint as [`Weights::to_picture`].
fn encode(picture: &Picture) -> Result<Vec<u8>, String> {
    let mut bytes = Cursor::new(Vec::new());
    let written = match picture {
        Picture::Heights(heights) => {
            let size = heights.size();
            let image = ImageBuffer::<Luma<u16>, _>::from_raw(size.x, size.y, heights.iter().collect::<Vec<u16>>()).ok_or("too big a picture")?;
            image.write_to(&mut bytes, ImageFormat::Png)
        }
        Picture::Weights(weights) => {
            let (size, pixels) = weights.to_picture();
            RgbImage::from_raw(size.x, size.y, pixels).ok_or("too big a picture")?.write_to(&mut bytes, ImageFormat::Png)
        }
    };
    written.map_err(|err| err.to_string())?;
    Ok(bytes.into_inner())
}

/// What's in `file` in `content`: its bytes too, unless it isn't there yet (paint
/// like `like`, never saved: nothing painted).
fn there(content: &Path, file: &str, like: &Picture) -> Result<(Option<Vec<u8>>, Picture), String> {
    let path = content.join(file);
    if let Picture::Weights(weights) = like && !path.exists() {
        let blank = Weights::new(weights.samples()).ok_or_else(|| format!("{file}: paint of no ground"))?;
        return Ok((None, Picture::Weights(blank)));
    }
    let bytes = read(&path)?;
    let picture = decode(file, &bytes)?;
    Ok((Some(bytes), picture))
}

/// What's in the content folder's pictures that scenes have changed.
#[derive(Debug, Default)]
pub struct SavedPictures {
    content: PathBuf,
    files: HashMap<String, Saved>,
}

#[derive(Debug)]
struct Saved {
    /// The file before anything was written into it, to be put back as it
    /// was, byte for byte, once what it shows is again. No bytes: there was no file.
    original: (Option<Vec<u8>>, Picture),
    written: Option<Picture>,
}

impl SavedPictures {
    pub fn new(content: PathBuf) -> Self {
        Self { content, files: HashMap::new() }
    }

    /// Write those of `pictures` whose file shows another.
    pub fn save(&mut self, pictures: &Pictures) -> Result<(), String> {
        for (file, picture) in pictures {
            let path = self.content.join(file);
            let bytes = match self.files.get(file) {
                None => {
                    self.files.insert(file.clone(), Saved { original: there(&self.content, file, picture)?, written: None });
                    &self.files[file]
                }
                Some(saved) => saved,
            };
            let (original, there) = &bytes.original;
            if picture == bytes.written.as_ref().unwrap_or(there) {
                continue;
            }
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|err| format!("{file}: {err}"))?;
            }
            match original {
                Some(original) if picture == there => write(&path, original)?,
                _ => write(&path, &encode(picture).map_err(|err| format!("{file}: {err}"))?)?,
            }
            if let Some(saved) = self.files.get_mut(file) {
                saved.written = Some(picture.clone());
            }
        }
        Ok(())
    }

    /// What was written, by file: what content loaded of it is older.
    pub fn written(&self) -> HashMap<String, Picture> {
        self.files.iter().filter_map(|(file, saved)| Some((file.clone(), saved.written.clone()?))).collect()
    }
}

/// Beside a scene's `backup`: its pictures.
fn beside(backup: &str) -> PathBuf {
    PathBuf::from(format!("{backup}.heights"))
}

/// Keep `pictures` beside the `backup` of their scene (none: nothing there).
/// For each: its path's length and its path, its picture's and its picture.
pub fn back_up(backup: &str, pictures: &Pictures) -> Result<(), String> {
    let file = beside(backup);
    if pictures.is_empty() {
        _ = std::fs::remove_file(&file); // an older one's
        return Ok(());
    }
    let mut out = Vec::new();
    for (path, picture) in pictures {
        for part in [path.as_bytes(), &encode(picture)?] {
            out.extend((part.len() as u64).to_le_bytes());
            out.extend(part);
        }
    }
    write(&file, &out)
}

/// The pictures beside `backup`: as their files in `content` have them, and
/// as the scene had them. None there: none.
pub fn restore(content: &Path, backup: &str) -> Result<(Pictures, Pictures), String> {
    let file = beside(backup);
    if !file.exists() {
        return Ok(Default::default());
    }
    let bytes = read(&file)?;
    let mut rest = &bytes[..];
    let mut part = || {
        let (len, after) = rest.split_first_chunk::<8>()?;
        let (part, after) = after.split_at_checked(usize::try_from(u64::from_le_bytes(*len)).ok()?)?;
        rest = after;
        Some(part)
    };
    let (mut before, mut changed) = (Pictures::new(), Pictures::new());
    while let Some(path) = part() {
        let wrong = || format!("{}: not a backup's pictures", file.display());
        let path = str::from_utf8(path).map_err(|_| wrong())?;
        let picture = decode(path, part().ok_or_else(wrong)?)?;
        before.insert(path.into(), there(content, path, &picture)?.1);
        changed.insert(path.into(), picture);
    }
    Ok((before, changed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_keeps_pictures() {
        let dir = std::env::temp_dir().join(format!("okami-pictures-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let old = Picture::Heights(Heights::new(3, 2, &[0, 1, 2, 300, 40000, 65535]).unwrap());
        let new = Picture::Heights(Heights::new(3, 2, &[9, 1, 2, 300, 40000, 65535]).unwrap());
        // (Painted, and never saved: there's no file.)
        let blank = Weights::new((40, 40).into()).unwrap();
        let mut painted = blank.clone();
        painted.paint(&okami_visual::okami_asset::Tip { middle: (9.0, 9.0).into(), radius: (5.0, 5.0).into(), softness: 0.5 }, 2, 1.0);
        let (blank, painted) = (Picture::Weights(blank), Picture::Weights(painted));
        std::fs::write(dir.join("a.heightmap.png"), encode(&old).unwrap()).unwrap();
        let backup = dir.join("backup").to_string_lossy().into_owned();
        back_up(&backup, &Pictures::from([("a.heightmap.png".into(), new.clone()), ("new/a.weights.png".into(), painted.clone())])).unwrap();
        let (there, changed) = restore(&dir, &backup).unwrap();
        assert_eq!((&there["a.heightmap.png"], &changed["a.heightmap.png"]), (&old, &new));
        assert_eq!((&there["new/a.weights.png"], &changed["new/a.weights.png"]), (&blank, &painted));
        // Saved: the file is made once there's something in it, and what's undone is written over it.
        let mut saved = SavedPictures::new(dir.clone());
        let file = dir.join("new/a.weights.png");
        saved.save(&there).unwrap();
        assert!(!file.exists() && saved.written().is_empty());
        saved.save(&changed).unwrap();
        assert_eq!(decode("a.weights.png", &read(&file).unwrap()).unwrap(), painted);
        saved.save(&there).unwrap();
        assert_eq!(decode("a.weights.png", &read(&file).unwrap()).unwrap(), blank);
        std::fs::write(beside(&backup), b"cut").unwrap();
        assert!(restore(&dir, &backup).unwrap().1.is_empty());
        back_up(&backup, &Pictures::new()).unwrap();
        assert!(!beside(&backup).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
