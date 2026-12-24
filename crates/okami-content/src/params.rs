//! The build graph's blocks: [`Defaults`] → [`Override`]s → [`Compile`],
//! with parameters flowing along their ports.

use std::{marker::PhantomData, path::PathBuf, sync::Arc};

use okami_block::{Block, In, Io, Out, Ports};

use okami_asset::import::CompileContext;

use crate::{ContentError, Importer, manifest::checksum};

/// Parameters as they flow between blocks: the parameters, or why there
/// are none (a broken TOML file upstream). Errors flow downstream, so the
/// file that can't be built says which TOML file is to blame.
pub type Resolved<P> = Result<P, Arc<str>>;

/// What a [`Compile`] block did.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Outcome {
    /// It didn't run (it panicked, or wasn't stepped).
    #[default]
    NotRun,
    /// Written, this many bytes; what it read besides its source (path in
    /// the content folder, checksum), and its shared outputs (path in the
    /// output folder, bytes), for the build to write once every compile
    /// is done.
    Compiled { bytes: u64, reads: Vec<(String, String)>, shared: Vec<(String, Arc<[u8]>)> },
    Failed(String),
}

pub use okami_asset::import::apply_overrides;

/// Where an importer's settings start: its built-in defaults (a texture's
/// compression, a font's atlas size, …), before any `.toml` file in the
/// content folder changes them.
///
/// The top of the importer's chain: an [`Override`] per settings file
/// below it, a [`Compile`] per source file at the bottom.
#[derive(Ports)]
pub struct Defaults<I: Importer> {
    #[output(initial = Ok(I::Params::default()))]
    pub params: Out<Resolved<I::Params>>,
    _importer: PhantomData<fn() -> I>,
}

impl<I: Importer> Defaults<I> {
    pub fn new() -> Self {
        Self { params: Out::default(), _importer: PhantomData }
    }
}

impl<I: Importer> Default for Defaults<I> {
    fn default() -> Self {
        Self::new()
    }
}

/// Holds its value from the start; nothing to compute.
#[okami_block::block]
impl<I: Importer> Block for Defaults<I> {}

/// One settings file (`.toml` in the content folder): changes some of the
/// importer's settings for the files in its folder, or for one file.
///
/// A TOML file's overrides: takes the parameters from above (a folder's
/// override or the defaults) and passes them on with what the file sets
/// replaced.
#[derive(Ports)]
pub struct Override<I: Importer> {
    /// For messages: the file, relative to the content folder.
    file: String,
    overrides: Result<toml::Table, Arc<str>>,
    #[input(default = Err("no parameters linked".into()))]
    pub input: In<Resolved<I::Params>>,
    #[output(initial = Err("not run".into()))]
    pub params: Out<Resolved<I::Params>>,
    _importer: PhantomData<fn() -> I>,
}

impl<I: Importer> Override<I> {
    /// `text` is the TOML file's contents; a syntax error is reported by
    /// every file it would have applied to.
    pub fn new(file: String, text: &str) -> Self {
        let overrides = text.parse::<toml::Table>().map_err(|err| format!("{file}: {}", err.message()).into());
        Self { file, overrides, input: In::default(), params: Out::default(), _importer: PhantomData }
    }
}

#[okami_block::block]
impl<I: Importer> Block for Override<I> {
    fn process(&mut self, io: &Io) {
        let out = match (&*io.read(self.input), &self.overrides) {
            (Err(err), _) | (_, Err(err)) => Err(err.clone()),
            (Ok(params), Ok(overrides)) => {
                apply_overrides(params, overrides).map_err(|err| format!("{}: {err}", self.file).into())
            }
        };
        *io.write(self.params) = out;
    }
}

/// Builds one source file (an image, a font, a material, …) into what the
/// engine loads at run time, with the settings that reach it from the
/// defaults and the overrides above it. Skipped when neither the file nor
/// its settings changed since the last build (MD5 manifest).
///
/// Compiles one source file with the parameters that reach it, writing the
/// result next to where the runtime looks for it. It writes only its own
/// output: what it read and its shared outputs go out in its [`Outcome`],
/// so compiles can run in parallel.
#[derive(Ports)]
pub struct Compile<I: Importer> {
    /// The content folder, for the compile's context.
    content: PathBuf,
    source: PathBuf,
    output: PathBuf,
    #[input(default = Err("no parameters linked".into()))]
    pub input: In<Resolved<I::Params>>,
    #[output]
    pub outcome: Out<Outcome>,
    _importer: PhantomData<fn() -> I>,
}

impl<I: Importer> Compile<I> {
    pub fn new(content: PathBuf, source: PathBuf, output: PathBuf) -> Self {
        Self { content, source, output, input: In::default(), outcome: Out::default(), _importer: PhantomData }
    }

    fn run(&self, params: &I::Params) -> Result<Outcome, ContentError> {
        let source = std::fs::read(&self.source).map_err(ContentError::io(&self.source))?;
        let cx = CompileContext::new(&self.content);
        let compiled = I::compile_in(&source, params, &cx)?;
        write_atomically(&self.output, &compiled)?;
        let extras = cx.finish();
        Ok(Outcome::Compiled {
            bytes: compiled.len() as u64,
            reads: extras.reads.iter().map(|(path, bytes)| (path.clone(), checksum(bytes))).collect(),
            shared: extras.shared.into_iter().map(|(path, bytes)| (path, bytes.into())).collect(),
        })
    }
}

#[okami_block::block]
impl<I: Importer> Block for Compile<I> {
    fn process(&mut self, io: &Io) {
        let outcome = match &*io.read(self.input) {
            Err(err) => Outcome::Failed(err.to_string()),
            Ok(params) => self.run(params).unwrap_or_else(|err| Outcome::Failed(err.to_string())),
        };
        *io.write(self.outcome) = outcome;
    }
}

/// Write to a temporary file, then rename: a reader (a running engine)
/// never sees half a file.
pub(crate) fn write_atomically(path: &std::path::Path, bytes: &[u8]) -> Result<(), ContentError> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(ContentError::io(dir))?;
    }
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    std::fs::write(&temporary, bytes).map_err(ContentError::io(&temporary))?;
    std::fs::rename(&temporary, path).map_err(ContentError::io(path))
}
