//! What's only for the player at this computer: the camera on their own
//! character, their own body out of the way, their cursor captured.

use okami_block::{Block, In, Io, Out, Outbox, Ports};
use okami_ecs::{Component, Entity, Hidden, Parent, Query, QueryView, Store};
use okami_engine::input::{CURSOR_CAPTURE, CursorCapture};
use okami_visual::{Camera, View};

use crate::{CameraRig, FirstPerson, FirstPersonBody, FirstPersonEyes, ThirdPerson, ThirdPersonBody, ThirdPersonCamera};

type Players = Query<(FirstPerson,)>;
type Cameras = Query<(ThirdPersonCamera, Parent, Camera, Option<View>, Option<CameraRig>)>;
type Eyes = Query<(FirstPersonEyes, Parent, Camera, Option<View>)>;

/// The character the player here plays: the first their input reaches (among
/// several players' its own only). `None`: they only watch.
fn own<C: Component>(players: &QueryView<'_, (C,)>) -> Option<Entity> {
    let world = players.world()?;
    players.iter().map(|(entity, _)| entity).find(|&entity| world.is_controlled_here(entity))
}

/// Looks through one's own character's eyes ([`View`]: before any other camera
/// in the scene), and hides its body. One who only watches looks through the
/// scene's first camera.
#[derive(Ports, Default)]
pub struct OwnView {
    #[input]
    pub players: In<Players>,
    #[input]
    pub eyes: In<Eyes>,
    #[input]
    pub bodies: In<Query<(FirstPersonBody, Parent, Option<Hidden>)>>,
    #[output]
    pub views: Out<Store<View>>,
    #[output]
    pub hidden: Out<Store<Hidden>>,
}

#[okami_block::block]
impl Block for OwnView {
    fn process(&mut self, io: &Io) {
        let players = io.read(self.players);
        let own = own(&players.view());
        let mut views = io.write(self.views);
        for (entity, (_, parent, _, view)) in io.read(self.eyes).view().iter() {
            match (own == Some(parent.get()), view.is_some()) {
                (true, false) => views.set(entity, View::default()),
                (false, true) => views.remove(entity),
                _ => {}
            }
        }
        let mut hidden = io.write(self.hidden);
        for (entity, (_, parent, is_hidden)) in io.read(self.bodies).view().iter() {
            match (own == Some(parent.get()), is_hidden.is_some()) {
                (true, false) => hidden.set(entity, Hidden {}),
                (false, true) => hidden.remove(entity),
                _ => {}
            }
        }
    }
}

/// Looks through the camera following one's own [`ThirdPerson`], and hides its
/// body while that camera is as good as in it (its back to a wall).
#[derive(Ports, Default)]
pub struct ThirdPersonView {
    #[input]
    pub players: In<Query<(ThirdPerson,)>>,
    #[input]
    pub cameras: In<Cameras>,
    #[input]
    pub bodies: In<Query<(ThirdPersonBody, Parent, Option<Hidden>)>>,
    #[output]
    pub views: Out<Store<View>>,
    #[output]
    pub hidden: Out<Store<Hidden>>,
}

/// Nearer than this to its character, metres, a camera doesn't show it.
const TOO_NEAR: f32 = 0.6;

#[okami_block::block]
impl Block for ThirdPersonView {
    fn process(&mut self, io: &Io) {
        let own = own(&io.read(self.players).view());
        let mut views = io.write(self.views);
        let mut in_the_way = false;
        for (entity, (_, parent, _, view, rig)) in io.read(self.cameras).view().iter() {
            let its = own == Some(parent.get());
            in_the_way |= its && rig.is_some_and(|rig| rig.reach < TOO_NEAR);
            match (its, view.is_some()) {
                (true, false) => views.set(entity, View::default()),
                (false, true) => views.remove(entity),
                _ => {}
            }
        }
        let mut hidden = io.write(self.hidden);
        for (entity, (_, parent, is_hidden)) in io.read(self.bodies).view().iter() {
            match (in_the_way && own == Some(parent.get()), is_hidden.is_some()) {
                (true, false) => hidden.set(entity, Hidden {}),
                (false, true) => hidden.remove(entity),
                _ => {}
            }
        }
    }
}

/// Asks for the cursor ([`CURSOR_CAPTURE`]) while there's a character here to
/// play, and gives it back when there's none (a menu's scene).
#[derive(Ports, Default)]
pub struct CaptureCursor {
    #[input]
    pub first: In<Players>,
    #[input]
    pub third: In<Query<(ThirdPerson,)>>,
    #[outbox(requests = CURSOR_CAPTURE)]
    pub capture: Outbox<CursorCapture>,
    /// Whom it was last asked for: asked again for another, as a new game's is
    /// (the window, or the editor, may have forgotten).
    asked: Option<Entity>,
}

#[okami_block::block]
impl Block for CaptureCursor {
    fn process(&mut self, io: &Io) {
        let own = own(&io.read(self.first).view()).or_else(|| own(&io.read(self.third).view()));
        if std::mem::replace(&mut self.asked, own) != own {
            io.send(self.capture, CursorCapture(own.is_some()));
        }
    }
}
