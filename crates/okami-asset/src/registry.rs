//! The [`Registry`]: path → live resource, and the release queues.

use std::{
    any::{Any, TypeId},
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, MutexGuard, Weak},
};

use crate::{Asset, AssetKey, ContentPort, LoadRequest, Release, Resource, resource::Inner};

static GLOBAL: LazyLock<Registry> = LazyLock::new(Registry::new);

/// The registry every block shares: load a resource from anywhere, at any
/// time.
pub fn registry() -> &'static Registry {
    &GLOBAL
}

/// Hands out [`Resource`]s by path: the live one if there is one, else a
/// new one, requested from content. Use the global [`registry()`]; a
/// registry of your own (`Registry::new`) is for tests.
///
/// One lock, taken by `load`/`insert`, by the last drop of a resource, and
/// by content draining releases; never by cloning, reading or dropping a
/// resource that isn't the last.
#[derive(Clone, Default)]
pub struct Registry {
    shared: Arc<Shared>,
}

#[derive(Default)]
pub(crate) struct Shared {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// Every path ever asked for: its number and next generation. Kept for
    /// as long as the process runs (paths are few), so a path keeps its
    /// number.
    paths: HashMap<Arc<str>, PathEntry>,
    next_id: u32,
    /// Per kind of asset (`TypeId` of the front end): a `Kind<T>`.
    kinds: HashMap<TypeId, Box<dyn Any + Send>>,
}

struct PathEntry {
    id: u32,
    next_generation: u32,
}

struct Kind<T: Asset> {
    /// Path number → the live resource (its generation, and a reference
    /// that doesn't count).
    live: HashMap<u32, (u32, Weak<Inner<T>>)>,
    /// Released and not yet taken by content.
    released: Vec<Release<T>>,
}

impl<T: Asset> Default for Kind<T> {
    fn default() -> Self {
        Self { live: HashMap::new(), released: Vec::new() }
    }
}

impl State {
    fn kind<T: Asset>(&mut self) -> &mut Kind<T> {
        self.kinds
            .entry(TypeId::of::<T>())
            .or_insert_with(|| Box::new(Kind::<T>::default()))
            .downcast_mut::<Kind<T>>()
            .expect("kinds are keyed by their own TypeId")
    }

    /// The number of `path` (its first: a new one), and the path as kept.
    fn path(&mut self, path: &str) -> (u32, Arc<str>) {
        if let Some((path, entry)) = self.paths.get_key_value(path) {
            return (entry.id, path.clone());
        }
        let (path, id): (Arc<str>, u32) = (path.into(), self.next_id);
        self.next_id += 1;
        self.paths.insert(path.clone(), PathEntry { id, next_generation: 0 });
        (id, path)
    }

    /// The next generation of the path numbered `id`, live.
    fn make<T: Asset>(&mut self, id: u32, path: Arc<str>, shared: &Arc<Shared>) -> Arc<Inner<T>> {
        let entry = self.paths.get_mut(&path).expect("numbered already");
        let key = AssetKey { id, generation: entry.next_generation };
        entry.next_generation = entry.next_generation.wrapping_add(1);
        let inner = Arc::new(Inner::new(key, path, shared.clone()));
        self.kind::<T>().live.insert(id, (key.generation, Arc::downgrade(&inner)));
        inner
    }
}

impl Shared {
    /// Never panics, even if a thread panicked holding the lock: the state
    /// is only maps and lists, which no operation leaves half-changed.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// `Inner::drop`: the last `Resource` for `key` went. Forget it (unless
    /// the path was loaded again meanwhile, by a newer `Inner`) and queue
    /// its release.
    pub(crate) fn released<T: Asset>(&self, key: AssetKey, path: &Arc<str>, inner: *const Inner<T>) {
        let mut state = self.lock();
        let kind = state.kind::<T>();
        if kind.live.get(&key.id).is_some_and(|(_, weak)| std::ptr::eq(weak.as_ptr(), inner)) {
            kind.live.remove(&key.id);
        }
        kind.released.push(Release::new(key, path.clone()));
    }
}

impl Registry {
    pub fn new() -> Self {
        Self::default()
    }

    /// The resource at `path`: the live one if there is one (nothing is
    /// requested), else a new, pending one, requested from content
    /// through `port`. Returns at once; [`Resource::is_loaded`] says when
    /// it's there. A failed load stays failed (never retried) while the
    /// resource lives.
    pub fn load<T: Asset>(&self, port: &ContentPort<T>, path: &str) -> Resource<T> {
        let (resource, new) = self.resolve::<T>(path);
        if new {
            port.send(LoadRequest::Load(resource.downgrade()));
        }
        resource
    }

    /// An asset made in code (a path like `gen:cube`), loaded at once: its
    /// front end is `front`, and `data` goes to the backends through
    /// `port` (content mails it on, as it would a load). If `path` is
    /// already live, that resource is returned and `front` and `data` are
    /// dropped: the first wins.
    pub fn insert<T: Asset>(&self, port: &ContentPort<T>, path: &str, front: T, data: T::Data) -> Resource<T> {
        let (resource, new) = self.resolve::<T>(path);
        if new {
            resource.fulfil(front);
            port.send(LoadRequest::Insert(resource.downgrade(), Arc::new(data)));
        }
        resource
    }

    /// Another asset made in code at `path`, whatever is live there: loads of
    /// `path` give this one from now on. Who holds the one before keeps it
    /// (it's released once nobody does).
    pub fn replace<T: Asset>(&self, port: &ContentPort<T>, path: &str, front: T, data: T::Data) -> Resource<T> {
        let resource = self.another::<T>(path);
        resource.fulfil(front);
        port.send(LoadRequest::Insert(resource.downgrade(), Arc::new(data)));
        resource
    }

    /// The live resource at `path`, if any (requests nothing).
    pub fn get<T: Asset>(&self, path: &str) -> Option<Resource<T>> {
        let mut state = self.shared.lock();
        let id = state.paths.get(path)?.id;
        let resource = state.kind::<T>().live.get(&id)?.1.upgrade().map(Resource);
        drop(state);
        resource
    }

    /// Whether `key` is a live resource (not released, and not an older
    /// generation of a path loaded again).
    pub fn is_alive<T: Asset>(&self, key: AssetKey) -> bool {
        let mut state = self.shared.lock();
        state
            .kind::<T>()
            .live
            .get(&key.id)
            .is_some_and(|(generation, weak)| *generation == key.generation && weak.strong_count() > 0)
    }

    /// **For content:** every resource of kind `T` released since the last
    /// call, in the order they went.
    pub fn take_released<T: Asset>(&self) -> Vec<Release<T>> {
        std::mem::take(&mut self.shared.lock().kind::<T>().released)
    }

    /// The live resource at `path`, or a new one (`true`). Never drops a
    /// `Resource` while holding the lock: that drop might be the last, and
    /// take the lock itself.
    fn resolve<T: Asset>(&self, path: &str) -> (Resource<T>, bool) {
        let mut state = self.shared.lock();
        let (id, path) = state.path(path);
        if let Some(live) = state.kind::<T>().live.get(&id).and_then(|(_, weak)| weak.upgrade()) {
            return (Resource(live), false);
        }
        (Resource(state.make(id, path, &self.shared)), true)
    }

    /// A new resource at `path`, the live one from now on.
    fn another<T: Asset>(&self, path: &str) -> Resource<T> {
        let mut state = self.shared.lock();
        let (id, path) = state.path(path);
        Resource(state.make(id, path, &self.shared))
    }
}
