//! Online: loading compiled content in a running engine.

use std::{
    marker::PhantomData,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use okami_asset::{
    Asset, AssetKey, ContentPort, Dependency, LoadRequest, Loaded, Registry, Release, Resource, import::LoadContext,
};
use okami_block::{Block, Inbox, Io, Outbox, Ports};
use okami_engine::Files;

use crate::{ContentError, Importer};

/// Where the compiled form of `source` (a path in the content folder, `/`
/// separated, e.g. `textures/a.png`) is: `<out>/textures/a.png.ktx2`.
/// Keeping the source's extension keeps `a.png` and `a.jpg` apart.
///
/// A source written as `<name>.<output>.toml` (`scenes/main.gen.toml`,
/// output `gen`) loses its `.toml` instead: `<out>/scenes/main.gen`, not
/// `main.gen.toml.gen`. No other source can compile to that name (a
/// `main.gen` source compiles to `main.gen.gen`).
pub fn compiled_path(out: &Path, source: &str, output_extension: &str) -> PathBuf {
    let mut path = out.to_path_buf();
    path.extend(source.split('/').filter(|part| !part.is_empty()));
    let own_kind = source
        .strip_suffix(".toml")
        .and_then(|stem| stem.strip_suffix(output_extension))
        .and_then(|stem| stem.strip_suffix('.'))
        .is_some_and(|name| !name.is_empty() && !name.ends_with('/'));
    if own_kind {
        path.set_extension("");
        return path;
    }
    let mut name = path.into_os_string();
    name.push(".");
    name.push(output_extension);
    PathBuf::from(name)
}

/// Load `source` (as it's named in the content folder) from the compiled
/// content in `out`: its front end and its data. Refuses paths that leave
/// the folder (`..`, absolute) and generated ones (`gen:cube`: nothing to
/// read). Assets the file names load through `cx`. A compiled file that
/// is a redirect (a generator file's) is followed to the shared output it
/// names (`@textures/<key>.ktx2`): `textures.gen.toml#rock.normal` to its
/// part `rock.normal`'s.
pub fn load<I: Importer>(
    out: &Path,
    source: &str,
    cx: &LoadContext,
) -> Result<(I::Asset, <I::Asset as Asset>::Data), ContentError> {
    load_from::<I>(&out.into(), source, cx)
}

/// [`load`] from a folder on disk or one in a project's bundle.
pub fn load_from<I: Importer>(
    out: &Files,
    source: &str,
    cx: &LoadContext,
) -> Result<(I::Asset, <I::Asset as Asset>::Data), ContentError> {
    // Embedded in the engine: built once, not read from `out`.
    if okami_asset::import::engine::is_engine(source) {
        return okami_asset::import::engine::load::<I>(source, cx);
    }
    let (source, part) = okami_asset::import::split_part(source);
    okami_asset::import::check_path(source)?;
    // A shared file an engine build made (a default material's shader):
    // in `cx`, never in `out`.
    if source.starts_with('@')
        && let Some(bytes) = cx.generated(&format!("{source}.{}", I::OUTPUT))
    {
        return I::load(&bytes, cx);
    }
    // A generator file's outputs are read through its own compiled file.
    let path = compiled_path(Path::new(""), source, okami_asset::import::compiled_extension::<I>(source, part));
    let bytes = out.read(&path).map_err(ContentError::io(out.path(&path)))?;
    if let Some(target) = okami_asset::import::redirect(&bytes, part)?.filter(|_| I::REDIRECTS) {
        let shared: PathBuf = target.split('/').collect();
        let bytes = out.read(&shared).map_err(ContentError::io(out.path(&shared)))?;
        return cx.within(source, || I::load(&bytes, cx));
    }
    cx.within(source, || I::load(&bytes, cx))
}

/// Requests made inside the content workstream (a file naming another
/// asset, [`LoadContext::load`]): queued, and served by the kind's loader
/// with its mail.
type Queue<T> = Arc<Mutex<Vec<LoadRequest<T>>>>;

/// A port into `queue`, for the workstream's [`LoadContext`].
fn queue_port<T: Asset>(queue: &Queue<T>) -> ContentPort<T> {
    let queue = queue.clone();
    ContentPort::from_fn(move |request| queue.lock().unwrap_or_else(|p| p.into_inner()).push(request))
}

fn take<T: Asset>(queue: &Queue<T>) -> Vec<LoadRequest<T>> {
    std::mem::take(&mut *queue.lock().unwrap_or_else(|p| p.into_inner()))
}

/// Loads one kind of asset (textures, fonts, meshes, …) from the compiled
/// content folder when something asks for it, and tells the renderer.
///
/// An importer's loader in the `content` workstream: reads compiled files
/// when the [registry](okami_asset::registry) asks (`requests`, tag
/// [`Asset::LOAD`]), fills each resource's front end (or marks it failed),
/// and sends the data, or the error, to the backends (`loaded`, tag
/// [`Asset::LOADED`]). A failed load is sent too, and never retried.
/// Generated assets (`LoadRequest::Insert`) are passed on as they are.
/// Requests whose resource is already gone are skipped.
///
/// It serves its kind in the workstream's [`LoadContext`] too: assets a
/// file names (a material's shader) are requested there, queued, and
/// served with the mail, this step if its loader runs later, else the next.
///
/// **A file is sent once what it names has settled:** a scene whose
/// meshes are still loading waits (re-checked each step), so whoever gets
/// its `Loaded` finds every asset it holds loaded or failed, and their
/// mail already sent. Files waiting on each other (a scene naming itself,
/// two naming each other) go out together.
///
/// Each message is sent before its resource is settled, so a resource
/// seen settled has its mail in the inboxes.
///
/// Reading is synchronous (blocks.md decision 12), so it's in a
/// workstream of its own, never the audio one.
#[derive(Ports)]
pub struct Load<I: Importer> {
    out: Files,
    cx: LoadContext,
    queue: Queue<I::Asset>,
    /// Loaded, waiting for what they name. Kept across rebuilds: one lost
    /// would never be sent.
    #[state]
    waiting: Vec<Waiting<I::Asset>>,
    #[inbox(provides = <I::Asset as Asset>::LOAD)]
    pub requests: Inbox<LoadRequest<I::Asset>>,
    #[outbox(provides = <I::Asset as Asset>::LOADED)]
    pub loaded: Outbox<Loaded<I::Asset>>,
    _importer: PhantomData<fn() -> I>,
}

impl<I: Importer> Load<I> {
    /// Loads from `out`, the content output folder, serving `I`'s kind in
    /// `cx` (its port there is this loader's).
    pub fn new(out: impl Into<Files>, cx: &LoadContext) -> Self {
        let queue = Queue::default();
        cx.set_port(queue_port(&queue));
        Self {
            out: out.into(),
            cx: cx.clone(),
            queue,
            waiting: Vec::new(),
            requests: Inbox::default(),
            loaded: Outbox::default(),
            _importer: PhantomData,
        }
    }
}

/// A file loaded, not sent yet: what it named hasn't all settled.
struct Waiting<T: Asset> {
    /// Held until its message is sent: if this was the last reference,
    /// its release comes after its `Loaded`.
    resource: Resource<T>,
    result: Result<(T, T::Data), String>,
    named: Vec<Dependency>,
}

#[okami_block::block]
impl<I: Importer> Block for Load<I> {
    fn process(&mut self, io: &Io) {
        let queued = take(&self.queue);
        for request in io.receive(self.requests).chain(queued) {
            let Some(resource) = request.resource().upgrade() else { continue };
            match request {
                LoadRequest::Insert(_, data) => io.send(self.loaded, Loaded::inserted(&resource, data)),
                LoadRequest::Load(_) => {
                    let (result, named) = LoadContext::recording(|| load_from::<I>(&self.out, resource.path(), &self.cx));
                    let result = result.map_err(|err| err.to_string());
                    if let Err(err) = &result {
                        log::error!("content: {} {}: {err}", I::KIND, resource.path());
                    }
                    let settled = result.is_err() || named.iter().all(Dependency::is_settled);
                    if settled && self.waiting.is_empty() {
                        // The usual case: sent now, in the order asked.
                        let (message, settle) = Loaded::announce(&resource, result);
                        io.send(self.loaded, message);
                        settle.apply();
                    } else {
                        self.waiting.push(Waiting { resource, result, named });
                    }
                }
            }
        }
        if self.waiting.is_empty() {
            return;
        }
        let ready = ready(&self.waiting);
        let (send, wait): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.waiting).into_iter().zip(ready).partition(|(_, ready)| *ready);
        self.waiting = wait.into_iter().map(|(w, _)| w).collect();
        let mut send: Vec<_> = send.into_iter().map(|(w, _)| Some(w)).collect();
        while send.iter().any(Option::is_some) {
            // Those naming none still to send go first (a cycle: all at once).
            let unsent = |key: AssetKey| send.iter().flatten().any(|w| w.resource.key() == key);
            let first: Vec<bool> = send
                .iter()
                .map(|w| {
                    w.as_ref().is_some_and(|w| w.named.iter().all(|d| d.key() == w.resource.key() || !unsent(d.key())))
                })
                .collect();
            let none = !first.contains(&true);
            for (slot, first) in send.iter_mut().zip(first) {
                if (first || none)
                    && let Some(waiting) = slot.take()
                {
                    let (message, settle) = Loaded::announce(&waiting.resource, waiting.result);
                    io.send(self.loaded, message);
                    settle.apply();
                }
            }
        }
    }
}

/// Which of `waiting` can be sent: those whose named assets have all
/// settled, or are themselves waiting here and can be sent (so a cycle
/// goes out together). The largest such set: start from every one whose
/// other names have settled, and drop those naming one dropped, until
/// none changes.
fn ready<T: Asset>(waiting: &[Waiting<T>]) -> Vec<bool> {
    let here = |key: AssetKey| waiting.iter().position(|w| w.resource.key() == key);
    let mut ready: Vec<bool> = waiting
        .iter()
        .map(|w| w.result.is_err() || w.named.iter().all(|d| d.is_settled() || here(d.key()).is_some()))
        .collect();
    loop {
        let mut changed = false;
        for i in 0..waiting.len() {
            if ready[i] && waiting[i].result.is_ok() {
                let blocked =
                    waiting[i].named.iter().any(|d| !d.is_settled() && here(d.key()).is_some_and(|j| !ready[j]));
                if blocked {
                    ready[i] = false;
                    changed = true;
                }
            }
        }
        if !changed {
            return ready;
        }
    }
}

/// Hands on assets of a kind that are made in code, not loaded from files
/// (a skeleton the game builds, say).
///
/// A kind's loader when it has no importer: assets made in code only
/// (meshes, skeletons, materials: render-blocks.md §3). Passes inserts on
/// (`requests`, tag [`Asset::LOAD`] → `loaded`, tag [`Asset::LOADED`]);
/// a load from a file fails, and is announced like any failure.
#[derive(Ports)]
pub struct Inserts<T: Asset> {
    queue: Queue<T>,
    #[inbox(provides = T::LOAD)]
    pub requests: Inbox<LoadRequest<T>>,
    #[outbox(provides = T::LOADED)]
    pub loaded: Outbox<Loaded<T>>,
}

impl<T: Asset> Inserts<T> {
    /// Serving `T` in `cx` too (a file naming one fails, saying why).
    pub fn new(cx: &LoadContext) -> Self {
        let queue = Queue::default();
        cx.set_port(queue_port(&queue));
        Self { queue, requests: Inbox::default(), loaded: Outbox::default() }
    }
}

#[okami_block::block]
impl<T: Asset> Block for Inserts<T> {
    fn process(&mut self, io: &Io) {
        let queued = take(&self.queue);
        for request in io.receive(self.requests).chain(queued) {
            let Some(resource) = request.resource().upgrade() else { continue };
            let message = match request {
                LoadRequest::Insert(_, data) => Loaded::inserted(&resource, data),
                LoadRequest::Load(_) => {
                    let err = format!("{} {:?}: made in code, not loaded", T::KIND, resource.path());
                    log::error!("content: {err}");
                    Loaded::settle(&resource, Err(err))
                }
            };
            io.send(self.loaded, message);
            drop(resource);
        }
    }
}

/// Lets go of assets of one kind nobody uses any more, so the GPU's copy
/// is freed too.
///
/// A kind's release block in the `content` workstream: each step, sends a
/// [`Release<T>`] (tag [`Asset::RELEASE`]) for every resource of its kind
/// whose last reference went, so backends (the renderer's `GpuUploader`)
/// drop theirs.
#[derive(Ports)]
pub struct Releases<T: Asset> {
    registry: Registry,
    #[outbox(provides = T::RELEASE)]
    pub released: Outbox<Release<T>>,
}

impl<T: Asset> Releases<T> {
    /// Releases of `registry`'s resources (the global one, but in tests).
    pub fn new(registry: Registry) -> Self {
        Self { registry, released: Outbox::default() }
    }
}

#[okami_block::block]
impl<T: Asset> Block for Releases<T> {
    fn process(&mut self, io: &Io) {
        for release in self.registry.take_released::<T>() {
            io.send(self.released, release);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::compiled_path;

    #[test]
    fn compiled_names_keep_the_source_but_not_a_repeated_kind() {
        let out = Path::new("out");
        let at = |source, ext| compiled_path(out, source, ext);
        assert_eq!(at("textures/a.png", "ktx2"), out.join("textures/a.png.ktx2"));
        assert_eq!(at("textures/a.jpg", "ktx2"), out.join("textures/a.jpg.ktx2"));
        assert_eq!(at("meshes/cube.mesh.toml", "mesh"), out.join("meshes/cube.mesh"));
        assert_eq!(at("scenes/main.scene.toml", "scene"), out.join("scenes/main.scene"));
        // A prefab is a scene too, named apart: never main.scene.toml's file.
        assert_eq!(at("scenes/main.prefab.toml", "scene"), out.join("scenes/main.prefab.toml.scene"));
        assert_eq!(at("shaders/sky.wgsl", "shader"), out.join("shaders/sky.wgsl.shader"));
        // Not its own kind: kept whole.
        assert_eq!(at("fonts/Noto.ttf.toml", "font"), out.join("fonts/Noto.ttf.toml.font"));
        assert_eq!(at("meshes/cube.mesh", "mesh"), out.join("meshes/cube.mesh.mesh"), "can't meet cube.mesh.toml's");
        assert_eq!(at("meshes/xmesh.toml", "mesh"), out.join("meshes/xmesh.toml.mesh"), "a whole word only");
        assert_eq!(at(".mesh.toml", "mesh"), out.join(".mesh.toml.mesh"), "no name left");
        assert_eq!(at("meshes/.mesh.toml", "mesh"), out.join("meshes/.mesh.toml.mesh"), "no name left");
    }
}
