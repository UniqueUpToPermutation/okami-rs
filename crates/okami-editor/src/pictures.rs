//! Heightmaps as the scene editor changes them
//! (docs/design/terrain-brushes.md §4): read from their pictures in the
//! content folder, and written back there; kept beside a scene's backup.

use std::{
    collections::{BTreeMap, HashMap},
    io::Cursor,
    path::{Path, PathBuf},
};

use image::{ImageBuffer, ImageFormat, Luma};
use okami_geometry::Heights;

/// Pictures by their paths in the content folder, as a scene has them.
pub type Pictures = BTreeMap<String, Heights>;

fn read(file: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(file).map_err(|err| format!("{}: {err}", file.display()))
}

fn write(file: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(file, bytes).map_err(|err| format!("{}: {err}", file.display()))
}

/// A picture's heights, as the heightmap importer reads them.
fn decode(bytes: &[u8]) -> Result<Heights, String> {
    let image = image::load_from_memory(bytes).map_err(|err| err.to_string())?.into_luma16();
    Heights::new(image.width(), image.height(), image.as_raw()).ok_or_else(|| "a picture with nothing in it".into())
}

/// As a grey picture, 16 bits a pixel.
fn encode(heights: &Heights) -> Result<Vec<u8>, String> {
    let size = heights.size();
    let image = ImageBuffer::<Luma<u16>, _>::from_raw(size.x, size.y, heights.iter().collect::<Vec<u16>>()).ok_or("too big a picture")?;
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Png).map_err(|err| err.to_string())?;
    Ok(bytes.into_inner())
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
    /// was, byte for byte, once its heights are again.
    original: (Vec<u8>, Heights),
    written: Option<Heights>,
}

impl SavedPictures {
    pub fn new(content: PathBuf) -> Self {
        Self { content, files: HashMap::new() }
    }

    /// Write those of `pictures` whose file has other heights.
    pub fn save(&mut self, pictures: &Pictures) -> Result<(), String> {
        for (file, heights) in pictures {
            let path = self.content.join(file);
            let bytes = match self.files.get(file) {
                None => {
                    let original = read(&path)?;
                    let there = decode(&original).map_err(|err| format!("{file}: {err}"))?;
                    self.files.insert(file.clone(), Saved { original: (original, there), written: None });
                    &self.files[file]
                }
                Some(saved) => saved,
            };
            let (original, there) = &bytes.original;
            if heights == bytes.written.as_ref().unwrap_or(there) {
                continue;
            }
            match heights == there {
                true => write(&path, original)?,
                false => write(&path, &encode(heights).map_err(|err| format!("{file}: {err}"))?)?,
            }
            if let Some(saved) = self.files.get_mut(file) {
                saved.written = Some(heights.clone());
            }
        }
        Ok(())
    }

    /// What was written, by file: what content loaded of it is older.
    pub fn written(&self) -> HashMap<String, Heights> {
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
    for (path, heights) in pictures {
        for part in [path.as_bytes(), &encode(heights)?] {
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
    let (mut there, mut changed) = (Pictures::new(), Pictures::new());
    while let Some(path) = part() {
        let wrong = || format!("{}: not a backup's heights", file.display());
        let path = str::from_utf8(path).map_err(|_| wrong())?;
        let heights = decode(part().ok_or_else(wrong)?)?;
        there.insert(path.into(), decode(&read(&content.join(path))?).map_err(|err| format!("{path}: {err}"))?);
        changed.insert(path.into(), heights);
    }
    Ok((there, changed))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backup_keeps_heights() {
        let dir = std::env::temp_dir().join(format!("okami-pictures-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let old = Heights::new(3, 2, &[0, 1, 2, 300, 40000, 65535]).unwrap();
        let new = Heights::new(3, 2, &[9, 1, 2, 300, 40000, 65535]).unwrap();
        std::fs::write(dir.join("a.heightmap.png"), encode(&old).unwrap()).unwrap();
        let backup = dir.join("backup").to_string_lossy().into_owned();
        back_up(&backup, &Pictures::from([("a.heightmap.png".into(), new.clone())])).unwrap();
        let (there, changed) = restore(&dir, &backup).unwrap();
        assert_eq!((&there["a.heightmap.png"], &changed["a.heightmap.png"]), (&old, &new));
        std::fs::write(beside(&backup), b"cut").unwrap();
        assert!(restore(&dir, &backup).unwrap().1.is_empty());
        back_up(&backup, &Pictures::new()).unwrap();
        assert!(!beside(&backup).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
