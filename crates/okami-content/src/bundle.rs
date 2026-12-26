//! Packing a project for the browser (docs/design/web.md, step 4).

use std::path::Path;

use okami_engine::{Bundle, Project};

use crate::MANIFEST;

/// The folder of a bundle holding the project's compiled content, whatever
/// its `[modules.content] out` is.
pub const BUNDLED: &str = "content";

/// `project`'s config and its compiled content in `out`, in one
/// [`Bundle`]. Build first: this packs what's there. Left out is what a
/// game doesn't read: the build's manifest, and editors' thumbnails.
pub fn bundle(project: &Project, out: &Path) -> Result<Bundle, Box<dyn std::error::Error>> {
    let mut bundle = project.bundle_config()?;
    let read = |entry: &walkdir::DirEntry| {
        entry.depth() != 1 || !["@thumbnails", MANIFEST].iter().any(|&not| entry.file_name() == not)
    };
    for entry in walkdir::WalkDir::new(out).sort_by_file_name().into_iter().filter_entry(read) {
        let entry = entry?;
        if !entry.file_type().is_file() {
            continue;
        }
        let mut name = BUNDLED.to_owned();
        for part in entry.path().strip_prefix(out)?.components() {
            let part = part.as_os_str().to_str().ok_or_else(|| format!("{:?}: not a UTF-8 name", entry.path()))?;
            name.push('/');
            name.push_str(part);
        }
        bundle.add(name, &std::fs::read(entry.path()).map_err(|err| format!("{}: {err}", entry.path().display()))?);
    }
    Ok(bundle)
}
