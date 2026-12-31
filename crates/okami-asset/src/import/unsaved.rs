//! [`Unsaved`]: content files as an editor has them, before they're saved.

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use super::ContentError;
use crate::graph::{FunctionSource, FunctionText, function_files};

/// Texts read in place of the content folder's files, and which files were
/// read: what a preview shows an edit with before it's saved, and how it
/// knows whether an edit is to anything it shows.
///
/// A clone is the same one: a [`LoadContext`](super::LoadContext) hands its
/// own to every compile it starts. (Behind a `Mutex`, not a `RefCell`,
/// because ports load on other threads.)
#[derive(Debug, Clone, Default)]
pub struct Unsaved(Arc<Mutex<State>>);

#[derive(Debug, Default)]
struct State {
    /// By path in the content folder (`functions/dot.wgsl`).
    texts: BTreeMap<String, String>,
    read: BTreeSet<String>,
}

impl Unsaved {
    /// (Nothing leaves it half changed, so a panic elsewhere doesn't spoil it.)
    fn state(&self) -> MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The file `path` of `content`: its unsaved text, if it has one.
    pub fn read(&self, content: &Path, path: &str) -> Result<Vec<u8>, ContentError> {
        let mut state = self.state();
        state.read.insert(path.to_owned());
        match state.texts.get(path) {
            Some(text) => Ok(text.clone().into_bytes()),
            None => {
                drop(state);
                let file = content.join(path);
                std::fs::read(&file).map_err(ContentError::io(&file))
            }
        }
    }

    /// `texts` from now on, every one there is (none: all as saved).
    /// Whether a file read since [`start`](Self::start) now reads
    /// differently.
    pub fn set(&self, content: &Path, texts: BTreeMap<String, String>) -> bool {
        let mut state = self.state();
        let before = std::mem::replace(&mut state.texts, texts);
        let State { texts, read } = &*state;
        read.iter().any(|path| match (before.get(path), texts.get(path)) {
            (None, None) => false,
            (Some(a), Some(b)) => a != b,
            // Just saved, or just changed: against the file.
            (Some(text), None) | (None, Some(text)) => std::fs::read(content.join(path)).ok().as_deref() != Some(text.as_bytes()),
        })
    }

    /// A build starts: which files are read is noted afresh. The ones
    /// before, for [`also_read`](Self::also_read) if it fails.
    pub fn start(&self) -> BTreeSet<String> {
        std::mem::take(&mut self.state().read)
    }

    /// `files` count as read too: a build that failed may not have got to them.
    pub fn also_read(&self, files: BTreeSet<String>) {
        self.state().read.extend(files);
    }
}

/// A content folder's functions, as [`graph::Folder`](crate::graph::Folder)
/// reads them, their [`Unsaved`] texts first.
pub struct UnsavedFolder {
    pub content: PathBuf,
    pub unsaved: Unsaved,
}

impl FunctionSource for UnsavedFolder {
    fn read(&self, path: &str) -> Result<FunctionText, String> {
        let (file, wgsl) = function_files(path, |file| self.content.join(file).is_file())?;
        let bytes = self.unsaved.read(&self.content, &file).map_err(|err| err.to_string())?;
        let text = String::from_utf8(bytes).map_err(|err| format!("`{path}`: not UTF-8: {err}"))?;
        Ok(if wgsl { FunctionText::Wgsl(text) } else { FunctionText::Graph(text) })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_matters_if_the_file_was_read_and_reads_differently() {
        let dir = std::env::temp_dir().join(format!("okami-unsaved-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.wgsl"), "saved").unwrap();
        let unsaved = Unsaved::default();
        let texts = |text: &str| BTreeMap::from([("a.wgsl".to_owned(), text.to_owned())]);
        assert!(!unsaved.set(&dir, texts("typed")), "nothing read it");
        assert_eq!(unsaved.read(&dir, "a.wgsl").unwrap(), b"typed");
        assert!(!unsaved.set(&dir, texts("typed")), "the same");
        assert!(unsaved.set(&dir, texts("more")));
        assert!(unsaved.set(&dir, BTreeMap::new()), "undone: the file's again");
        assert_eq!(unsaved.read(&dir, "a.wgsl").unwrap(), b"saved");
        unsaved.set(&dir, texts("new"));
        std::fs::write(dir.join("a.wgsl"), "new").unwrap();
        assert!(!unsaved.set(&dir, BTreeMap::new()), "saved: it reads the same");
        let read = unsaved.start();
        assert!(!unsaved.set(&dir, texts("other")), "not read by the build since");
        unsaved.also_read(read);
        assert!(unsaved.set(&dir, texts("another")));
        std::fs::remove_dir_all(&dir).ok();
    }
}
