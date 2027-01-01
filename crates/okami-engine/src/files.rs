//! Where a project's files are read from while it runs: a folder on disk,
//! or a [`Bundle`] in memory (in the browser, which has no folders:
//! docs/design/web.md, step 4).

use std::{
    borrow::Cow,
    collections::BTreeMap,
    io,
    ops::Range,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

/// A bundle's first bytes. The number is the format's version.
const MAGIC: &[u8] = b"okami bundle 1\n";

/// A folder to read from: on disk, or in a [`Bundle`]. Cheap to clone (a
/// bundle is shared, not copied).
#[derive(Debug, Clone)]
pub enum Files {
    Disk(PathBuf),
    /// The files of `bundle` under `folder` (`/` separated; empty: all).
    Bundle { bundle: Arc<Bundle>, folder: String },
}

impl Files {
    /// The file at `path`, relative to this folder.
    ///
    /// A `Cow` ("clone on write") is either owned or borrowed: bytes read
    /// from disk are new, a bundle's are lent out of it, not copied.
    pub fn read(&self, path: impl AsRef<Path>) -> io::Result<Cow<'_, [u8]>> {
        let path = path.as_ref();
        match self {
            Files::Disk(root) => std::fs::read(root.join(path)).map(Cow::Owned),
            Files::Bundle { bundle, folder } => join(folder, path)
                .and_then(|name| bundle.get(&name))
                .map(Cow::Borrowed)
                .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not in the bundle")),
        }
    }

    /// The names of the files in the folder `path` (not those in folders in
    /// it), sorted. None if there's no such folder.
    pub fn list(&self, path: impl AsRef<Path>) -> io::Result<Vec<String>> {
        let path = path.as_ref();
        let mut names = Vec::new();
        match self {
            Files::Disk(root) => {
                let entries = match std::fs::read_dir(root.join(path)) {
                    Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(names),
                    entries => entries?,
                };
                for entry in entries {
                    let entry = entry?;
                    // (A name that isn't Unicode can't be written in a file either.)
                    if entry.path().is_file() && let Ok(name) = entry.file_name().into_string() {
                        names.push(name);
                    }
                }
                names.sort();
            }
            Files::Bundle { bundle, folder } => {
                let Some(folder) = join(folder, path) else { return Ok(names) };
                let inside = bundle.names().filter_map(|name| if folder.is_empty() { Some(name) } else { name.strip_prefix(&folder)?.strip_prefix('/') });
                names.extend(inside.filter(|name| !name.contains('/')).map(str::to_owned));
            }
        }
        Ok(names)
    }

    /// The folder `path` in this one.
    pub fn folder(&self, path: impl AsRef<Path>) -> Files {
        let path = path.as_ref();
        match self {
            Files::Disk(root) => Files::Disk(root.join(path)),
            Files::Bundle { bundle, folder } => Files::Bundle {
                bundle: bundle.clone(),
                // One outside the bundle has no files: no name starts with `/`.
                folder: join(folder, path).unwrap_or_else(|| "/".to_owned()),
            },
        }
    }

    /// `path` as messages name it: a bundle's by its name there, with `/` on
    /// Windows too.
    pub fn path(&self, path: impl AsRef<Path>) -> PathBuf {
        match self {
            Files::Disk(root) => root.join(path),
            Files::Bundle { folder, .. } => {
                let path = path.as_ref();
                join(folder, path).map_or_else(|| Path::new(folder).join(path), PathBuf::from)
            }
        }
    }

    pub fn is_bundle(&self) -> bool {
        matches!(self, Files::Bundle { .. })
    }
}

impl<P: Into<PathBuf>> From<P> for Files {
    fn from(root: P) -> Self {
        Files::Disk(root.into())
    }
}

/// `path` in `folder` as a bundle names it: `/` on every platform. `None`
/// if it leaves the folder.
fn join(folder: &str, path: &Path) -> Option<String> {
    let mut name = folder.to_owned();
    for part in path.components() {
        match part {
            Component::Normal(part) => {
                if !name.is_empty() {
                    name.push('/');
                }
                name.push_str(part.to_str()?);
            }
            Component::CurDir => {}
            _ => return None,
        }
    }
    Some(name)
}

/// A project's files in one: its `okami.toml`, its `config/` and
/// compiled content, downloaded whole by a page before the engine starts.
/// Written by `okami-content-builder --bundle <file>`
/// (`okami_content::bundle`); run by `Project::from_bundle`.
///
/// ```text
/// "okami bundle 1\n"
/// number of files: u32            all numbers little-endian
/// per file: name length: u32, data length: u32, name (UTF-8, `/` separated)
/// every file's data, in the same order
/// ```
///
/// Not compressed: web servers compress what they send.
#[derive(Default, Clone)]
pub struct Bundle {
    /// The files' data, one after the other (and, once read, what's before it).
    bytes: Vec<u8>,
    files: BTreeMap<String, Range<usize>>,
}

/// Its files' names, not megabytes of data.
impl std::fmt::Debug for Bundle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Bundle").field("files", &self.files.keys()).finish_non_exhaustive()
    }
}

impl Bundle {
    /// Add a file, or replace the one of that name.
    pub fn add(&mut self, name: impl Into<String>, data: &[u8]) {
        let start = self.bytes.len();
        self.bytes.extend_from_slice(data);
        self.files.insert(name.into(), start..self.bytes.len());
    }

    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.bytes.get(self.files.get(name)?.clone())
    }

    /// Every file's name, sorted.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.files.keys().map(String::as_str)
    }

    /// As a file. Fails if a file is too big for it (4 GiB).
    pub fn to_bytes(&self) -> io::Result<Vec<u8>> {
        let number = |n: usize| {
            u32::try_from(n)
                .map(u32::to_le_bytes)
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "too big for a bundle"))
        };
        let mut out = MAGIC.to_vec();
        out.extend(number(self.files.len())?);
        for (name, data) in &self.files {
            out.extend(number(name.len())?);
            out.extend(number(data.len())?);
            out.extend(name.as_bytes());
        }
        for data in self.files.values() {
            out.extend(&self.bytes[data.clone()]);
        }
        Ok(out)
    }

    /// Read back what [`to_bytes`](Self::to_bytes) made. Anything else (a
    /// download cut short, a server's error page) is an error, never a panic.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self, String> {
        let Some(rest) = bytes.strip_prefix(MAGIC) else {
            return Err("not an okami bundle, or one made by another version of okami".to_owned());
        };
        let mut rest = rest;
        let (count, mut sizes) = (number(&mut rest)?, Vec::new());
        for _ in 0..count {
            let (name, data) = (number(&mut rest)?, number(&mut rest)?);
            let name = std::str::from_utf8(take(&mut rest, name)?).map_err(|_| "a file's name isn't text")?;
            sizes.push((name.to_owned(), data));
        }
        let mut start = bytes.len() - rest.len();
        let mut files = BTreeMap::new();
        for (name, size) in sizes {
            take(&mut rest, size)?;
            files.insert(name, start..start + size);
            start += size;
        }
        if !rest.is_empty() {
            return Err("the bundle is longer than its files".to_owned());
        }
        Ok(Self { bytes, files })
    }
}

/// The next `count` bytes of `rest`, which then starts after them.
fn take<'a>(rest: &mut &'a [u8], count: usize) -> Result<&'a [u8], String> {
    let (taken, after) = rest.split_at_checked(count).ok_or("the bundle is cut short")?;
    *rest = after;
    Ok(taken)
}

fn number(rest: &mut &[u8]) -> Result<usize, String> {
    let bytes = take(rest, 4)?.try_into().map_err(|_| "the bundle is cut short")?;
    Ok(u32::from_le_bytes(bytes) as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle() -> Bundle {
        let mut bundle = Bundle::default();
        bundle.add("okami.toml", b"old");
        bundle.add("content/a/b.mesh", &[0, 1, 2, 255]);
        bundle.add("content/empty", b"");
        bundle.add("okami.toml", b"new");
        bundle
    }

    #[test]
    fn a_bundle_is_read_back_as_it_was_written() {
        let read = Bundle::from_bytes(bundle().to_bytes().unwrap()).unwrap();
        assert_eq!(read.names().collect::<Vec<_>>(), ["content/a/b.mesh", "content/empty", "okami.toml"]);
        assert_eq!(read.get("okami.toml"), Some(&b"new"[..]));
        assert_eq!(read.get("content/a/b.mesh"), Some(&[0, 1, 2, 255][..]));
        assert_eq!(read.get("content/empty"), Some(&b""[..]));
        assert_eq!(read.get("content"), None);
    }

    #[test]
    fn a_broken_bundle_is_an_error() {
        let bytes = bundle().to_bytes().unwrap();
        for end in 0..bytes.len() {
            assert!(Bundle::from_bytes(bytes[..end].to_vec()).is_err(), "cut at {end}");
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(Bundle::from_bytes(longer).is_err());
        let mut many = MAGIC.to_vec();
        many.extend(u32::MAX.to_le_bytes());
        assert!(Bundle::from_bytes(many).is_err(), "more files than it holds");
        assert!(Bundle::from_bytes(b"<!doctype html>".to_vec()).is_err());
    }

    #[test]
    fn a_bundle_is_read_like_a_folder() {
        let files = Files::Bundle { bundle: Arc::new(bundle()), folder: String::new() };
        assert_eq!(&*files.read("okami.toml").unwrap(), b"new");
        let content = files.folder("content");
        assert_eq!(&*content.read(Path::new("a").join("b.mesh")).unwrap(), [0, 1, 2, 255]);
        // As text: `Path`s are equal whichever separator Windows is given.
        assert_eq!(content.path(Path::new("a").join("b.mesh")).to_str(), Some("content/a/b.mesh"));
        for outside in ["okami.toml", "../okami.toml", "/okami.toml", "a"] {
            assert_eq!(content.read(outside).unwrap_err().kind(), io::ErrorKind::NotFound, "{outside}");
        }
        assert!(files.folder("..").read("okami.toml").is_err());
        assert_eq!(files.list("").unwrap(), ["okami.toml"]);
        assert_eq!((files.list("content").unwrap(), content.list("a").unwrap()), (vec!["empty".to_owned()], vec!["b.mesh".to_owned()]));
        assert!(files.list("con").unwrap().is_empty() && files.list("..").unwrap().is_empty());
        assert!(Files::from(env!("CARGO_MANIFEST_DIR")).list("src").unwrap().contains(&"files.rs".to_owned()));
        assert!(Files::from(env!("CARGO_MANIFEST_DIR")).list("nowhere").unwrap().is_empty());
    }
}
