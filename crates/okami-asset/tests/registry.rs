//! The registry: one resource per live path, counting, releasing, loading
//! again, inserting, and the port into a (fake) content loader.

use okami_asset::{
    Asset, ContentPort, Font, LoadRequest, LoadState, Registry, Release, Resource, Texture, TextureData, TextureFormat,
};
use okami_block::{Block, Engine, Inbox, Io, Ports, Workstream, WorkstreamId};

/// Content's loader inbox for textures, keeping what it's asked.
#[derive(Ports, Default)]
struct Loader {
    #[inbox(capacity = 64, provides = Texture::LOAD)]
    requests: Inbox<LoadRequest<Texture>>,
    seen: Vec<LoadRequest<Texture>>,
}

#[okami_block::block]
impl Block for Loader {
    fn process(&mut self, io: &Io) {
        self.seen.extend(io.receive(self.requests));
    }
}

struct Content {
    engine: Engine,
    id: WorkstreamId,
    port: ContentPort<Texture>,
}

impl Content {
    fn new() -> Self {
        let mut engine = Engine::new();
        let id = engine.add("content", Workstream::build(Loader::default()).unwrap());
        let port = ContentPort::from_engine(&engine).unwrap();
        Self { engine, id, port }
    }

    /// Steps the loader; every request it has received so far.
    fn requests(&mut self) -> Vec<LoadRequest<Texture>> {
        self.engine.step_all();
        self.engine.root::<Loader>(self.id).unwrap().seen.clone()
    }
}

fn small() -> (Texture, TextureData) {
    (Texture::d2(TextureFormat::Rgba8UnormSrgb, 1, 1, 1), TextureData { levels: vec![vec![255; 4]] })
}

#[test]
fn a_live_path_is_one_resource_requested_once() {
    let registry = Registry::new();
    let mut content = Content::new();

    let a = registry.load(&content.port, "textures/a.png");
    let again = registry.load(&content.port, "textures/a.png");
    assert_eq!(a, again);
    assert_eq!(a.references(), 2);
    assert_eq!(a.state(), LoadState::Pending);
    assert_eq!(a.get(), None);

    let requests = content.requests();
    assert_eq!(requests.len(), 1, "asked once: {requests:?}");
    let LoadRequest::Load(weak) = &requests[0] else { panic!("a load: {requests:?}") };
    assert_eq!(weak.key(), a.key());
    assert_eq!(&**weak.path(), "textures/a.png");
    assert_eq!(weak.upgrade().as_ref(), Some(&a));

    let b = registry.load(&content.port, "textures/b.png");
    assert_ne!(a.key(), b.key());
    assert_eq!(content.requests().len(), 2);
    assert_eq!(content.port.dropped(), 0);
}

#[test]
fn loading_fills_the_front_end_once() {
    let registry = Registry::new();
    let content = Content::new();
    let a = registry.load(&content.port, "textures/a.png");
    let copy = a.clone();

    let (front, _) = small();
    assert!(a.fulfil(front.clone()));
    assert!(copy.is_loaded(), "every copy sees it");
    assert_eq!(copy.get(), Some(&front));
    assert!(!a.fulfil(front.clone()), "only once");
    assert!(!a.fail("late"), "a loaded resource can't fail");
    assert_eq!(a.error(), None);

    let b = registry.load(&content.port, "textures/missing.png");
    assert!(b.fail("no such file"));
    assert_eq!(b.state(), LoadState::Failed);
    assert_eq!(b.error(), Some("no such file"));
    assert_eq!(b.get(), None);
    assert!(!b.fulfil(front), "a failed load stays failed");

    // Asking again doesn't retry: the same failed resource, no request.
    let again = registry.load(&content.port, "textures/missing.png");
    assert_eq!(again, b);
    assert!(again.is_failed());
}

#[test]
fn the_last_reference_releases() {
    let registry = Registry::new();
    let content = Content::new();
    let a = registry.load(&content.port, "textures/a.png");
    let key = a.key();
    let copy = a.clone();
    assert!(registry.is_alive::<Texture>(key));

    drop(a);
    assert!(registry.take_released::<Texture>().is_empty(), "a copy still holds it");
    assert!(registry.is_alive::<Texture>(key));

    drop(copy);
    assert_eq!(registry.take_released::<Texture>(), [Release::new(key, "textures/a.png".into())]);
    assert!(registry.take_released::<Texture>().is_empty(), "taken once");
    assert!(!registry.is_alive::<Texture>(key));
    assert_eq!(registry.get::<Texture>("textures/a.png"), None);
}

#[test]
fn a_request_in_flight_keeps_nothing_alive() {
    let registry = Registry::new();
    let mut content = Content::new();
    let a = registry.load(&content.port, "textures/a.png");
    drop(a);
    let requests = content.requests();
    assert!(requests[0].resource().upgrade().is_none(), "the loader skips it");
    assert_eq!(registry.take_released::<Texture>().len(), 1);
}

#[test]
fn loading_again_after_a_release_is_a_new_generation() {
    let registry = Registry::new();
    let mut content = Content::new();
    let first = registry.load(&content.port, "textures/a.png");
    let old = first.key();
    first.fail("broken");
    drop(first);

    let second = registry.load(&content.port, "textures/a.png");
    let new = second.key();
    assert_eq!(new.id(), old.id(), "the same path");
    assert_eq!(new.generation(), old.generation() + 1);
    assert_eq!(second.state(), LoadState::Pending, "a fresh resource, so loaded again");
    assert!(!registry.is_alive::<Texture>(old));
    assert!(registry.is_alive::<Texture>(new));
    assert_eq!(registry.take_released::<Texture>(), [Release::new(old, "textures/a.png".into())]);
    assert_eq!(content.requests().len(), 2);
}

#[test]
fn inserted_assets_are_loaded_at_once_and_their_data_sent() {
    let registry = Registry::new();
    let mut content = Content::new();
    let (front, data) = small();
    let cube = registry.insert(&content.port, "gen:white", front.clone(), data.clone());
    assert!(cube.is_loaded());
    assert_eq!(cube.get(), Some(&front));

    let requests = content.requests();
    let [LoadRequest::Insert(weak, sent)] = &requests[..] else { panic!("one insert: {requests:?}") };
    assert_eq!(weak.key(), cube.key());
    assert_eq!(**sent, data);

    // The first wins: the same resource, nothing sent.
    let other = Texture::d2(TextureFormat::Rgba8Unorm, 2, 2, 1);
    let again = registry.insert(&content.port, "gen:white", other, data);
    assert_eq!(again, cube);
    assert_eq!(again.get(), Some(&front));
    assert_eq!(content.requests().len(), 1);
}

#[test]
fn kinds_are_counted_apart() {
    let registry = Registry::new();
    let content = Content::new();
    let texture = registry.load(&content.port, "shared/a");
    let font = registry.get::<Font>("shared/a");
    assert!(font.is_none(), "a texture isn't a font");
    drop(texture);
    assert_eq!(registry.take_released::<Texture>().len(), 1);
    assert!(registry.take_released::<Font>().is_empty());
}

#[test]
fn dropped_on_many_threads_released_once() {
    let registry = Registry::new();
    let content = Content::new();
    let a = registry.load(&content.port, "textures/a.png");
    let key = a.key();
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let copies: Vec<Resource<Texture>> = (0..100).map(|_| a.clone()).collect();
            std::thread::spawn(move || drop(copies))
        })
        .collect();
    drop(a);
    for thread in threads {
        thread.join().unwrap();
    }
    assert_eq!(registry.take_released::<Texture>(), [Release::new(key, "textures/a.png".into())]);
}

#[test]
fn loaded_from_any_thread() {
    let registry = Registry::new();
    let content = Content::new();
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let (registry, port) = (registry.clone(), content.port.clone());
            std::thread::spawn(move || registry.load(&port, "textures/a.png"))
        })
        .collect();
    let all: Vec<_> = threads.into_iter().map(|t| t.join().unwrap()).collect();
    assert!(all.windows(2).all(|w| w[0] == w[1]), "every thread got the same resource");
}

#[test]
fn the_global_registry_is_shared() {
    let content = Content::new();
    let a = okami_asset::registry().load(&content.port, "global/only-here.png");
    assert_eq!(okami_asset::registry().get::<Texture>("global/only-here.png"), Some(a));
}

#[test]
fn texture_data_is_checked_against_its_front_end() {
    let mut texture = Texture::d2(TextureFormat::Rgba8UnormSrgb, 4, 2, 3);
    assert_eq!(texture.level_size(0), (4, 2, 1));
    assert_eq!(texture.level_size(2), (1, 1, 1), "never below 1");
    let data = TextureData { levels: vec![vec![0; 32], vec![0; 8], vec![0; 4]] };
    assert_eq!(data.check(&texture), Ok(()));

    let short = TextureData { levels: vec![vec![0; 32], vec![0; 7], vec![0; 4]] };
    assert!(short.check(&texture).unwrap_err().contains("mip 1"));
    texture.mips = 2;
    assert!(data.check(&texture).is_err(), "3 levels for 2 mips");
}

#[test]
fn messages_are_tagged_per_kind() {
    assert_ne!(Texture::LOADED.id(), Font::LOADED.id());
    assert_ne!(Texture::RELEASE.id(), Font::RELEASE.id());
    assert_ne!(Texture::LOAD.id(), Font::LOAD.id());
}

#[test]
fn what_replaces_an_asset_is_live_and_the_old_one_released_by_its_last_holder() {
    let registry = Registry::new();
    let mut content = Content::new();
    let (front, data) = small();
    let old = registry.replace(&content.port, "gen:white", front.clone(), data.clone());
    let new = registry.replace(&content.port, "gen:white", Texture::d2(TextureFormat::Rgba8Unorm, 2, 2, 1), data);
    assert_eq!(old.get(), Some(&front), "who holds it keeps it");
    assert_ne!(old.key(), new.key());
    assert_eq!(registry.load(&content.port, "gen:white"), new);
    assert_eq!(content.requests().len(), 2);
    assert!(registry.take_released::<Texture>().is_empty());
    let key = old.key();
    drop(old);
    drop(content); // (its requests hold nothing)
    assert_eq!(registry.take_released::<Texture>().iter().map(|r| r.key).collect::<Vec<_>>(), [key]);
    assert_eq!(registry.get::<Texture>("gen:white"), Some(new));
}
