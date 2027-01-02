//! [`CompileContext`]: what a compile may use beyond its own source file
//! (docs/design/materials.md M14): other files of the content folder, read
//! and recorded as dependencies, and **shared outputs**, files several
//! sources may make (a material's shader in the registry).
//!
//! **Safe to run in parallel.** A compile only reads files and returns
//! data: nothing it does writes anything. The context collects what it
//! read and what it would share; the build, once every compile is done,
//! writes the shared outputs (each once), records the dependencies, and
//! deletes shared outputs nothing names any more. A context isn't `Sync`
//! (it collects through `RefCell`s), so the compiler won't let two
//! compiles share one: each gets its own.

use std::{
    cell::RefCell,
    path::{Path, PathBuf},
};

use super::{ContentError, Unsaved, check_path};

/// Handed to [`Importer::compile_in`](super::Importer::compile_in).
pub struct CompileContext {
    /// The content folder; `None` when compiling outside a build
    /// ([`import`](super::import)): then reading fails.
    content: Option<PathBuf>,
    /// Texts read in place of its files (a preview's; a build has none).
    unsaved: Unsaved,
    reads: RefCell<Vec<(String, Vec<u8>)>>,
    shared: RefCell<Vec<(String, Vec<u8>)>>,
}

/// What a compile used and made besides its own output: see
/// [`CompileContext::finish`].
#[derive(Debug, Default, Clone, PartialEq)]
pub struct CompileExtras {
    /// The files it read (paths in the content folder) and what they held.
    pub reads: Vec<(String, Vec<u8>)>,
    /// Shared outputs: a path in the output folder (starting with `@`) and
    /// its bytes.
    pub shared: Vec<(String, Vec<u8>)>,
}

impl CompileContext {
    /// For a compile in a build of the content folder `content`.
    pub fn new(content: impl Into<PathBuf>) -> Self {
        Self { content: Some(content.into()), unsaved: Unsaved::default(), reads: RefCell::default(), shared: RefCell::default() }
    }

    /// Reading `unsaved`'s texts in place of the files that have one.
    pub fn with_unsaved(mut self, unsaved: Unsaved) -> Self {
        self.unsaved = unsaved;
        self
    }

    /// For a compile outside a build: other files can't be read, and
    /// shared outputs go nowhere.
    pub fn detached() -> Self {
        Self { content: None, unsaved: Unsaved::default(), reads: RefCell::default(), shared: RefCell::default() }
    }

    /// The content folder's file at `path` (`functions/lambert.function.toml`),
    /// recorded as a dependency: changing it rebuilds this source.
    pub fn read(&self, path: &str) -> Result<Vec<u8>, ContentError> {
        check_path(path)?;
        let Some(content) = &self.content else {
            return Err(ContentError::Invalid(format!("can't read {path}: not compiling in a content build")));
        };
        let bytes = self.unsaved.read(content, path)?;
        self.reads.borrow_mut().push((path.to_owned(), bytes.clone()));
        Ok(bytes)
    }

    /// A shared output: the build writes `bytes` to `path` in the output
    /// folder once, however many sources share it, and deletes it once
    /// none does. Two sources sharing one path must give the same bytes
    /// (or the build fails the later one). `path` starts with `@`: the
    /// output folder's generated part (`@shaders/<key>.shader`), which no
    /// source file can be at.
    pub fn share(&self, path: &str, bytes: Vec<u8>) -> Result<(), ContentError> {
        check_path(path)?;
        if !path.starts_with('@') {
            return Err(ContentError::Invalid(format!("a shared output's path starts with @, not {path:?}")));
        }
        let mut shared = self.shared.borrow_mut();
        match shared.iter().find(|(p, _)| p == path) {
            Some((_, existing)) if *existing != bytes => {
                return Err(ContentError::Invalid(format!("{path}: shared twice, with different contents")));
            }
            Some(_) => {}
            None => shared.push((path.to_owned(), bytes)),
        }
        Ok(())
    }

    /// Another for the same content folder, for a file this compile makes something of.
    pub(crate) fn beside(&self) -> Self {
        Self { content: self.content.clone(), unsaved: self.unsaved.clone(), reads: RefCell::default(), shared: RefCell::default() }
    }

    /// What `other` read is read by this one too (what it shared isn't shared).
    pub(crate) fn read_with(&self, other: &CompileContext) {
        self.reads.borrow_mut().extend(other.reads.borrow().iter().cloned());
    }

    /// The shared output at `path`, if it's one.
    pub(crate) fn shared_at(&self, path: &str) -> Option<Vec<u8>> {
        self.shared.borrow().iter().find(|(p, _)| p == path).map(|(_, bytes)| bytes.clone())
    }

    /// What it read and would share.
    pub fn finish(self) -> CompileExtras {
        CompileExtras { reads: self.reads.into_inner(), shared: self.shared.into_inner() }
    }

    /// The shared outputs so far (a path, its bytes), left in it.
    pub fn shared(&self) -> Vec<(String, Vec<u8>)> {
        self.shared.borrow().clone()
    }

    /// The content folder, if compiling in a build.
    pub fn content(&self) -> Option<&Path> {
        self.content.as_deref()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_are_recorded_and_shares_checked() {
        let dir = std::env::temp_dir().join(format!("okami-compile-context-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("functions")).unwrap();
        std::fs::write(dir.join("functions/f.function.toml"), "x").unwrap();
        let cx = CompileContext::new(&dir);
        assert_eq!(cx.read("functions/f.function.toml").unwrap(), b"x");
        assert!(cx.read("../escape").is_err());
        assert!(cx.share("shaders/x.shader", vec![1]).is_err(), "not in the generated part");
        cx.share("@shaders/x.shader", vec![1]).unwrap();
        cx.share("@shaders/x.shader", vec![1]).unwrap();
        assert!(cx.share("@shaders/x.shader", vec![2]).is_err());
        let extras = cx.finish();
        assert_eq!(extras.reads, [("functions/f.function.toml".to_owned(), b"x".to_vec())]);
        assert_eq!(extras.shared, [("@shaders/x.shader".to_owned(), vec![1])]);
        assert!(CompileContext::detached().read("functions/f.function.toml").is_err());
    }
}
