//! [`LoadContext`]: how a file being loaded loads the assets it names.

use std::{
    any::{Any, TypeId},
    cell::RefCell,
    collections::HashMap,
    sync::{Arc, Mutex, RwLock, Weak},
};

use super::{ContentError, Unsaved, check_path};
use crate::{Asset, ContentPort, Dependency, Registry, Resource};

type Ports = RwLock<HashMap<TypeId, Box<dyn Any + Send + Sync>>>;
/// Generated files by path in the output (`@shaders/<key>.shader`).
type Generated = Mutex<HashMap<String, Arc<[u8]>>>;

thread_local! {
    /// The context `Resource`s read with serde load through.
    static CURRENT: RefCell<Option<LoadContext>> = const { RefCell::new(None) };
    /// The file being loaded ([`LoadContext::within`]): what a path
    /// starting with `#` is a part of.
    static WITHIN: RefCell<Option<String>> = const { RefCell::new(None) };
    /// What [`LoadContext::load`] hands out inside [`LoadContext::recording`].
    static RECORDING: RefCell<Option<Vec<Dependency>>> = const { RefCell::new(None) };
}

/// What [`Importer::load`](super::Importer::load) gets besides the bytes:
/// the registry and a port per kind of asset, so a file can name other
/// assets by path (a material its shader, a scene its meshes) and hold
/// them: [`load`](Self::load) gives a [`Resource`], loading or loaded.
///
/// Content makes one for its workstream, each loader adding its own port;
/// without content, add [`ContentPort::direct_in`] ports by hand. Clones
/// share the ports.
#[derive(Clone)]
pub struct LoadContext {
    registry: Registry,
    ports: Arc<Ports>,
    generated: Arc<Generated>,
    unsaved: Unsaved,
}

/// A [`LoadContext`] that doesn't keep its ports alive: what a port that
/// loads through the context itself holds (no cycle).
#[derive(Clone)]
pub(crate) struct WeakLoadContext {
    registry: Registry,
    ports: Weak<Ports>,
    generated: Arc<Generated>,
    unsaved: Unsaved,
}

impl WeakLoadContext {
    pub(crate) fn upgrade(&self) -> LoadContext {
        let ports = self.ports.upgrade().unwrap_or_default();
        LoadContext { registry: self.registry.clone(), ports, generated: self.generated.clone(), unsaved: self.unsaved.clone() }
    }
}

impl Default for LoadContext {
    /// The global registry, and no ports: files that name other assets
    /// fail to load.
    fn default() -> Self {
        Self::new(crate::registry().clone())
    }
}

impl std::fmt::Debug for LoadContext {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let ports = self.ports.read().map(|p| p.len()).unwrap_or(0);
        f.debug_struct("LoadContext").field("ports", &ports).finish()
    }
}

impl LoadContext {
    /// Loads through `registry`, with no ports yet.
    pub fn new(registry: Registry) -> Self {
        Self { registry, ports: Arc::default(), generated: Arc::default(), unsaved: Unsaved::default() }
    }

    /// Files read as an editor has them, not saved yet, by whatever loads
    /// through this context: none, unless a preview says so.
    pub fn unsaved(&self) -> &Unsaved {
        &self.unsaved
    }

    /// Keep a generated file (a compile's shared output, path starting with
    /// `@`) for ports loading without content: a direct port asked for
    /// `@shaders/<key>` loads this one's bytes, as content loads the file
    /// its build wrote.
    pub fn add_generated(&self, path: &str, bytes: impl Into<Arc<[u8]>>) {
        self.generated.lock().unwrap_or_else(|p| p.into_inner()).insert(path.to_owned(), bytes.into());
    }

    /// The generated file at `path`, if one was added.
    pub fn generated(&self, path: &str) -> Option<Arc<[u8]>> {
        self.generated.lock().unwrap_or_else(|p| p.into_inner()).get(path).cloned()
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    /// Load assets of kind `T` through `port` (replacing any port for it).
    pub fn set_port<T: Asset>(&self, port: ContentPort<T>) {
        self.ports.write().unwrap_or_else(|p| p.into_inner()).insert(TypeId::of::<T>(), Box::new(port));
    }

    /// The port for kind `T`, if there is one.
    pub fn port<T: Asset>(&self) -> Option<ContentPort<T>> {
        let ports = self.ports.read().unwrap_or_else(|p| p.into_inner());
        ports.get(&TypeId::of::<T>())?.downcast_ref::<ContentPort<T>>().cloned()
    }

    /// The asset at `path` (in the content folder): the live resource, or
    /// one requested now. An error if the path isn't one, or it isn't live and
    /// no port loads `T`.
    ///
    /// A path starting with `#` is a part of the file being loaded
    /// ([`within`](Self::within)): a scene's generators' or a library's
    /// (`scenes/main.scene.toml`'s `#rock.mesh` is
    /// `scenes/main.scene.toml#rock.mesh`).
    pub fn load<T: Asset>(&self, path: &str) -> Result<Resource<T>, ContentError> {
        let resolved;
        let path = if path.starts_with('#') {
            resolved = Self::resolve(path)?;
            resolved.as_str()
        } else {
            path
        };
        // The engine's own (`engine:materials/default.material.toml#…`) aren't
        // the content folder's.
        if !super::engine::is_engine(path) {
            check_path(path)?;
        }
        // Cloned out: loading may load (a direct port runs its importer
        // here), and that takes the lock again.
        let resource = match self.port::<T>() {
            Some(port) => self.registry.load(&port, path),
            // One that's loaded already can be had without.
            None => (self.registry.get(path))
                .ok_or_else(|| ContentError::Invalid(format!("{path}: nothing loads a {}", T::KIND)))?,
        };
        RECORDING.with(|r| {
            if let Some(list) = r.borrow_mut().as_mut() {
                list.push(Dependency::from(&resource));
            }
        });
        Ok(resource)
    }

    /// Run `f` (an importer's `load`), and every resource any context's
    /// [`load`](Self::load) gave out on this thread meanwhile: the assets
    /// the file named. Content holds the asset back until they've all
    /// settled. Nests: an inner recording keeps its own.
    pub fn recording<R>(f: impl FnOnce() -> R) -> (R, Vec<Dependency>) {
        struct Restore(Option<Option<Vec<Dependency>>>);
        impl Drop for Restore {
            fn drop(&mut self) {
                if let Some(outer) = self.0.take() {
                    RECORDING.with(|r| *r.borrow_mut() = outer);
                }
            }
        }
        let mut restore = Restore(Some(RECORDING.with(|r| r.borrow_mut().replace(Vec::new()))));
        let result = f();
        let outer = restore.0.take().expect("set above");
        let recorded = RECORDING.with(|r| std::mem::replace(&mut *r.borrow_mut(), outer));
        (result, recorded.unwrap_or_default())
    }

    /// Run `f` with `self` as this thread's current context: a
    /// [`Resource`] read with serde inside it (a component in a scene
    /// file, written as a path) loads through `self`. Nests: the outer one
    /// is back afterwards.
    pub fn enter<R>(&self, f: impl FnOnce() -> R) -> R {
        struct Restore(Option<LoadContext>);
        impl Drop for Restore {
            fn drop(&mut self) {
                CURRENT.with(|c| *c.borrow_mut() = self.0.take());
            }
        }
        let _restore = Restore(CURRENT.with(|c| c.borrow_mut().replace(self.clone())));
        f()
    }

    /// Run `f` (loading the file at `path`, in the content folder) with
    /// `path` as what a `#part` names a part of. Nests.
    pub fn within<R>(&self, path: &str, f: impl FnOnce() -> R) -> R {
        struct Restore(Option<String>);
        impl Drop for Restore {
            fn drop(&mut self) {
                WITHIN.with(|w| *w.borrow_mut() = self.0.take());
            }
        }
        let _restore = Restore(WITHIN.with(|w| w.borrow_mut().replace(path.to_owned())));
        f()
    }

    /// `#gen.out` as the full path it names, inside [`within`](Self::within):
    /// a part of the scene, generator library or glTF file being loaded
    /// (a glTF's scene names its meshes and materials so: `#mesh.0.0`).
    pub fn resolve(part: &str) -> Result<String, ContentError> {
        let file = WITHIN.with(|w| w.borrow().clone()).ok_or_else(|| {
            ContentError::Invalid(format!("{part}: a part of which file? (`#` names one of the file being loaded)"))
        })?;
        let file = super::split_part(&file).0;
        if !crate::graph::GeneratorFile::holds(file) && !super::gltf::takes(file) {
            return Err(ContentError::Invalid(format!(
                "{part}: `{file}` has no generators (a scene, a generator file or a glTF file has)"
            )));
        }
        Ok(format!("{file}{part}"))
    }

    /// The file [`within`](Self::within) names on this thread, if any: what
    /// a `#part` read now is a part of.
    pub fn current_within() -> Option<String> {
        WITHIN.with(|w| w.borrow().clone())
    }

    /// Run `f` as the loading of a file was run: inside this context, and
    /// [`within`](Self::within) `path` if given. For what reads a file's
    /// values again later (a scene's animated components, made each step
    /// from their tables, which name assets by path).
    pub fn reenter<R>(&self, path: Option<&str>, f: impl FnOnce() -> R) -> R {
        self.enter(|| match path {
            Some(path) => self.within(path, f),
            None => f(),
        })
    }

    /// This thread's current context ([`enter`](Self::enter)), if any.
    pub fn current() -> Option<LoadContext> {
        CURRENT.with(|c| c.borrow().clone())
    }

    pub(crate) fn downgrade(&self) -> WeakLoadContext {
        WeakLoadContext {
            registry: self.registry.clone(),
            ports: Arc::downgrade(&self.ports),
            generated: self.generated.clone(),
            unsaved: self.unsaved.clone(),
        }
    }
}
