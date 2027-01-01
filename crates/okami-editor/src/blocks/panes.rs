//! What a tab's picture is of: the scene seen freely, from one side, or in
//! four panes at once ([`Panes`]), and [`PaneCameras`], a camera for each.
//!
//! Split, each pane is a view of its own to the renderer: a camera entity
//! and a target ([`pane_target`]), whose pictures `send frame` puts together
//! again ([`compose`]), so the scene editor has one picture a tab whatever is
//! in it. The tools work in one view, the tab's: its entity's camera, its
//! `SIZE`, pointer events in that view's pixels. So the tab's own camera
//! takes the pane the pointer is in ([`PaneRouter`]), and the others get
//! cameras of their own.

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Despawn, EditorOnly, Entity, Query, Spawn, Store};
use okami_protocol::scene::{PointerKind, SceneCommand, TransformPhase, ViewSide};
use okami_visual::{Camera, PlacedCamera, Transform, View};

use super::{EDITED, EditorTab, Edited, PANES, PANE_VIEWS, PerTab, SHOWN};
use crate::Image;

/// The panes, in reading order: top left, top right, bottom left, bottom right.
pub const SIDES: [ViewSide; 4] = [ViewSide::Free, ViewSide::Top, ViewSide::Front, ViewSide::Side];

/// Between panes, in pixels.
const GAP: u32 = 2;
/// What's there, sRGB.
const GAP_COLOR: [u8; 4] = [90, 90, 90, 255];

/// A tab's view, as `await editor` has it this step.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Panes {
    /// Where the tab's view sees from: split, the pane the pointer is in.
    pub side: ViewSide,
    pub split: bool,
    pub wireframe: bool,
}

impl Panes {
    /// The target the tab's view is drawn into.
    pub fn target(&self, tab: &str) -> String {
        pane_target(tab, if self.split { self.side } else { ViewSide::Free })
    }

    /// Every target the tab's picture is made of.
    pub fn targets(&self, tab: &str) -> Vec<String> {
        let sides = if self.split { &SIDES[..] } else { &SIDES[..1] };
        sides.iter().map(|&side| pane_target(tab, side)).collect()
    }
}

/// The target `tab`'s pane `side` is drawn into; the first's is the whole
/// picture's while it isn't split.
pub fn pane_target(tab: &str, side: ViewSide) -> String {
    match side.index() {
        0 => format!("tab:{tab}"),
        pane => format!("tab{pane}:{tab}"),
    }
}

/// The tab a target is of, and which pane ([`pane_target`]).
fn pane_of_target(target: &str) -> Option<(&str, usize)> {
    let (pane, tab) = target.strip_prefix("tab")?.split_once(':')?;
    let pane = if pane.is_empty() { 0 } else { pane.parse().ok().filter(|pane| (1..SIDES.len()).contains(pane))? };
    Some((tab, pane))
}

/// The tab a target is of (see [`pane_target`]).
pub fn tab_of_target(target: &str) -> Option<&str> {
    pane_of_target(target).map(|(tab, _)| tab)
}

/// A pane's place in the picture, in pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// The four panes of a picture this big, in the order of [`SIDES`].
pub fn layout((width, height): (u32, u32)) -> [Rect; 4] {
    // Where the second pane begins, and both lengths.
    let halves = |length: u32| {
        let first = (length.saturating_sub(GAP) / 2).max(1);
        (first + GAP, first, length.saturating_sub(first + GAP).max(1))
    };
    let ((x, left, right), (y, top, bottom)) = (halves(width), halves(height));
    [
        Rect { x: 0, y: 0, width: left, height: top },
        Rect { x, y: 0, width: right, height: top },
        Rect { x: 0, y, width: left, height: bottom },
        Rect { x, y, width: right, height: bottom },
    ]
}

/// The frames of one step, each tab's panes put together into its picture,
/// named by its tab (`None`: the default, `""`).
pub fn compose(frames: Vec<Image>) -> Vec<Image> {
    let mut tabs: Vec<(String, [Option<Image>; 4])> = Vec::new();
    for frame in frames {
        let Some((tab, pane)) = frame.target.as_deref().and_then(pane_of_target) else { continue };
        let at = tabs.iter().position(|(id, _)| id == tab).unwrap_or_else(|| {
            tabs.push((tab.to_owned(), Default::default()));
            tabs.len() - 1
        });
        tabs[at].1[pane] = Some(frame);
    }
    let pictures = tabs.into_iter().filter_map(|(tab, mut panes)| {
        let mut picture = if panes[1..].iter().all(Option::is_none) { panes[0].take()? } else { put_together(&panes) };
        picture.target = (!tab.is_empty()).then_some(tab);
        Some(picture)
    });
    pictures.collect()
}

/// Four panes as one picture, as [`layout`] cut it (one that couldn't be
/// drawn: left as the gaps are).
fn put_together(panes: &[Option<Image>; 4]) -> Image {
    let longest = |of: [usize; 2], length: fn(&Image) -> u32| of.iter().filter_map(|&p| panes[p].as_ref()).map(length).max().unwrap_or(0) as usize;
    let (left, right) = (longest([0, 2], |i| i.width), longest([1, 3], |i| i.width));
    let (top, bottom) = (longest([0, 1], |i| i.height), longest([2, 3], |i| i.height));
    let gap = GAP as usize;
    let (width, height) = (left + gap + right, top + gap + bottom);
    let mut pixels = GAP_COLOR.repeat(width * height);
    for (pane, image) in panes.iter().enumerate() {
        let Some(image) = image else { continue };
        let (x, y) = ((pane % 2) * (left + gap), (pane / 2) * (top + gap));
        let row = image.width as usize * 4;
        for (i, line) in image.pixels.chunks_exact(row).enumerate() {
            let start = ((y + i) * width + x) * 4;
            pixels[start..start + row].copy_from_slice(line);
        }
    }
    let animated = panes.iter().flatten().any(|image| image.animated);
    Image { width: width as u32, height: height as u32, pixels, target: None, animated }
}

/// A tab's view as the scene editor asked for it, and which pane has the
/// pointer. [`AwaitEditor`](super::AwaitEditor)'s, one a tab.
#[derive(Debug, Clone, Copy, Default)]
pub struct PaneRouter {
    /// The one view's side, while it isn't split.
    side: ViewSide,
    split: bool,
    wireframe: bool,
    /// The pane the pointer is in, or was last.
    active: ViewSide,
    /// A button is held: the pointer is that pane's until it's let go.
    held: bool,
    /// A transform by keys goes on: likewise, until it's over.
    keys: bool,
    /// The whole picture's.
    pub size: (u32, u32),
}

impl PaneRouter {
    pub fn now(&self) -> Panes {
        Panes { side: if self.split { self.active } else { self.side }, split: self.split, wireframe: self.wireframe }
    }

    /// The scene editor's `view` command. Whether the tab's own camera sees
    /// from elsewhere now.
    pub fn look(&mut self, side: ViewSide, split: bool, wireframe: bool) -> bool {
        let before = self.now();
        if split && !self.split {
            self.active = before.side;
        }
        (self.side, self.split, self.wireframe, self.held, self.keys) = (side, split, wireframe, false, false);
        let now = self.now();
        (now.side, now.split) != (before.side, before.split)
    }

    /// Brings `command`'s place, if it has one, from the picture's pixels to
    /// its pane's. `false`: it's in another pane than the tab's view, which is
    /// that one from now on; the command, left as it was, is for the next
    /// step, once the tab's camera is there.
    pub fn route(&mut self, command: &mut SceneCommand) -> bool {
        if let SceneCommand::Transform(keys) = command {
            self.keys = keys.phase == TransformPhase::Hold;
        }
        if !self.split {
            return true;
        }
        let (x, y, stays) = match command {
            // (Gone from the picture: from the pane it was in.)
            SceneCommand::Pointer(p) => (&mut p.x, &mut p.y, self.held || self.keys || p.kind == PointerKind::Leave),
            SceneCommand::Place { x, y } => (x, y, false),
            _ => return true,
        };
        let panes = layout(self.size);
        if !stays {
            let (right, below) = (*x >= panes[3].x as f32, *y >= panes[3].y as f32);
            let side = SIDES[usize::from(right) + 2 * usize::from(below)];
            if side != self.active {
                self.active = side;
                return false;
            }
        }
        let pane = panes[self.active.index()];
        (*x, *y) = (*x - pane.x as f32, *y - pane.y as f32);
        if let SceneCommand::Pointer(p) = command {
            match p.kind {
                PointerKind::Down => self.held = true,
                PointerKind::Up | PointerKind::Leave => self.held = false,
                PointerKind::Move | PointerKind::Wheel => {}
            }
        }
        true
    }
}

/// A camera of `tab`'s for a pane the tab's own isn't in (the editor's own).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaneCamera {
    pub tab: Entity,
    /// Which of the tab's three.
    slot: usize,
}

impl okami_ecs::Component for PaneCamera {}

/// Has the renderer draw each tab's view: its [`View`]'s target, scene and
/// wireframe.
///
/// Split into panes ([`PANES`]), the tab's own camera (placed by `view`)
/// draws the pane the pointer is in, and three more, made here, the others:
/// placed as `view` says ([`PANE_VIEWS`]), given up when it isn't split any
/// more, as while it plays.
#[derive(Ports, Default)]
pub struct PaneCameras {
    #[input(requests = PANES)]
    pub panes: In<std::collections::HashMap<String, Panes>>,
    #[input(requests = PANE_VIEWS)]
    pub views: In<PerTab<[PlacedCamera; 4]>>,
    /// Roots the tabs show from this step on.
    #[input(requests = SHOWN)]
    pub shown: In<PerTab<Entity>>,
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input]
    pub tabs: In<Query<(EditorTab, Option<View>)>>,
    #[input]
    pub cameras: In<Query<(PaneCamera, Camera, Transform, View)>>,
    #[output]
    pub spawn: Out<Spawn>,
    #[output]
    pub despawn: Out<Despawn>,
    #[output]
    pub marks: Out<Store<PaneCamera>>,
    #[output]
    pub editor_only: Out<Store<EditorOnly>>,
    #[output]
    pub lens: Out<Store<Camera>>,
    #[output]
    pub transforms: Out<Store<Transform>>,
    #[output]
    pub shows: Out<Store<View>>,
}

#[okami_block::block]
impl Block for PaneCameras {
    fn process(&mut self, io: &Io) {
        let (panes, views, shown) = (io.read(self.panes), io.read(self.views), io.read(self.shown));
        let (tabs, cameras) = (io.read(self.tabs), io.read(self.cameras));
        let (tabs, cameras) = (tabs.view(), cameras.view());
        for (tab, (EditorTab { id }, now)) in tabs.iter() {
            let panes = panes.get(id).copied().unwrap_or_default();
            let shows = shown.get(&tab).copied().or(now.and_then(|view| view.shows));
            let view = |target: String| View { target, shows, wireframe: panes.wireframe };
            let own = view(panes.target(id));
            if now != Some(&own) {
                io.write(self.shows).set(tab, own);
            }
            let Some(places) = views.get(&tab).filter(|_| panes.split && shows.is_some()) else { continue };
            let others = SIDES.into_iter().filter(|&side| side != panes.side);
            for (slot, side) in others.enumerate() {
                let place = places[side.index()];
                let wanted = (place.camera, place.transform(), view(pane_target(id, side)));
                let mark = PaneCamera { tab, slot };
                let there = cameras.iter().find(|(_, (camera, ..))| **camera == mark);
                if there.is_some_and(|(_, (_, lens, at, view))| (*lens, *at) == (wanted.0, wanted.1) && *view == wanted.2) {
                    continue;
                }
                let camera = match there {
                    Some((camera, _)) => camera,
                    None => {
                        let camera = io.write(self.spawn).spawn();
                        io.write(self.marks).set(camera, mark);
                        io.write(self.editor_only).set(camera, EditorOnly);
                        camera
                    }
                };
                io.write(self.lens).set(camera, wanted.0);
                io.write(self.transforms).set(camera, wanted.1);
                io.write(self.shows).set(camera, wanted.2);
            }
        }
        // Not split any more, or its tab closed.
        for (camera, (PaneCamera { tab, .. }, ..)) in cameras.iter() {
            let split = tabs.get(*tab).is_some_and(|(EditorTab { id }, _)| panes.get(id).is_some_and(|p| p.split));
            if !split {
                io.write(self.despawn).despawn(camera);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use okami_protocol::scene::{Pointer, PointerButton};

    use super::*;

    fn pointer(kind: PointerKind, x: f32, y: f32) -> SceneCommand {
        let button = PointerButton::Left;
        SceneCommand::Pointer(Pointer { kind, x, y, button, shift: false, ctrl: false, space: false, alt: false, delta: 0.0 })
    }

    fn at(command: &SceneCommand) -> (f32, f32) {
        match command {
            SceneCommand::Pointer(p) => (p.x, p.y),
            _ => panic!("not a pointer"),
        }
    }

    /// Whatever the size, the panes and what's between them fill it, and a
    /// picture put together from them has it.
    #[test]
    fn panes_fill_the_picture() {
        for size in [(640, 400), (641, 399), (5, 7), (4, 4)] {
            let panes = layout(size);
            assert_eq!((panes[3].x + panes[3].width, panes[3].y + panes[3].height), size);
            let frames = SIDES.iter().zip(panes).enumerate().map(|(i, (&side, pane))| Image {
                width: pane.width,
                height: pane.height,
                pixels: vec![i as u8; (pane.width * pane.height * 4) as usize],
                target: Some(pane_target("a:b", side)),
                animated: i == 2,
            });
            let [picture] = &compose(frames.collect())[..] else { panic!("one picture") };
            assert_eq!(((picture.width, picture.height), picture.target.as_deref(), picture.animated), (size, Some("a:b"), true));
            for (i, pane) in panes.iter().enumerate() {
                for (x, y) in [(pane.x, pane.y), (pane.x + pane.width - 1, pane.y + pane.height - 1)] {
                    assert_eq!(picture.pixels[((y * size.0 + x) * 4) as usize], i as u8, "pane {i} of {size:?}");
                }
            }
        }
        layout((1, 1)); // (too small to split: nothing to see, nothing broken)
    }

    #[test]
    fn a_picture_that_isnt_split_goes_on_as_it_is() {
        let image = |tab: &str| Image { width: 1, height: 1, pixels: vec![9; 4], target: Some(pane_target(tab, ViewSide::Free)), animated: false };
        let named: Vec<_> = compose(vec![image(""), image("b")]).into_iter().map(|i| i.target).collect();
        assert_eq!(named, [None, Some("b".into())]);
        assert_eq!(tab_of_target("preview:x"), None);
    }

    #[test]
    fn the_pointer_is_its_panes_until_the_button_is_let_go() {
        let mut router = PaneRouter { size: (202, 102), ..Default::default() };
        let mut over = pointer(PointerKind::Move, 150.0, 20.0);
        assert!(router.route(&mut over) && at(&over) == (150.0, 20.0), "not split: as it is");
        router.look(ViewSide::Free, true, false);
        // Another pane: the next step's, where it's that pane's pixels.
        assert!(!router.route(&mut over));
        assert_eq!((router.now().side, at(&over)), (ViewSide::Top, (150.0, 20.0)));
        assert!(router.route(&mut over));
        assert_eq!(at(&over), (48.0, 20.0));
        // Dragged into another: still this one's.
        assert!(router.route(&mut pointer(PointerKind::Down, 150.0, 20.0)));
        let mut dragged = pointer(PointerKind::Move, 50.0, 80.0);
        assert!(router.route(&mut dragged));
        assert_eq!((router.now().side, at(&dragged)), (ViewSide::Top, (-52.0, 80.0)));
        assert!(router.route(&mut pointer(PointerKind::Up, 50.0, 80.0)));
        assert!(!router.route(&mut pointer(PointerKind::Move, 50.0, 80.0)));
        assert_eq!(router.now().side, ViewSide::Front);
        // One view again: the one asked for.
        assert!(router.look(ViewSide::Side, false, true));
        assert_eq!(router.now(), Panes { side: ViewSide::Side, split: false, wireframe: true });
    }
}
