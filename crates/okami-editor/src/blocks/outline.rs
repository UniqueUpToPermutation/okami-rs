//! [`Outline`]: boxes round what's selected.

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Children, Entity, Parent, Query, WorldTransform};
use okami_visual::{
    CameraQuery, DebugDraw,
    glam::{Mat4, Vec3, Vec4},
    skinned_mesh::SkinnedDraw,
    sprite::SpriteDraw,
    static_mesh::MeshDraw,
    okami_asset::Mesh,
};

use super::{EDITED, Edited, PerTab, Selected};

/// The boxes round what's selected: the active entity's, the others'.
const SELECTED_ACTIVE: Vec4 = Vec4::new(1.0, 0.8, 0.25, 1.0);
const SELECTED: Vec4 = Vec4::new(1.0, 0.5, 0.1, 0.8);
/// The box round a selected entity that draws nothing (world units).
const MARKER: f32 = 0.3;
/// Their lines' width (pixels): wider than debug drawing's, to be seen.
const OUTLINE_WIDTH: f32 = 3.0;

/// What's selected: where, and its sprite (an icon's box is its sprite's).
type SelectedQuery = Query<(Selected, Option<WorldTransform>, Option<SpriteDraw>)>;
/// What draws a mesh, and where.
type Drawn = Query<(WorldTransform, Option<MeshDraw>, Option<SkinnedDraw>)>;

/// A box round each selected entity, on top (the active one brighter):
/// one mesh's own (turned with it), the box holding all it draws (a group,
/// a nested scene), or a small one where it is (nothing drawn), as big as
/// its icon if it has one (a light, a camera, an `EditorIcon`). Drawn
/// where things were as the step began (a step behind a drag), in the
/// view of the tab whose scene it's in.
#[derive(Ports, Default)]
pub struct Outline {
    #[input]
    pub selected: In<SelectedQuery>,
    #[input]
    pub drawn: In<Drawn>,
    #[input]
    pub children: In<Query<(Children,)>>,
    #[input]
    pub view: In<CameraQuery>,
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    #[output]
    pub draw: Out<DebugDraw>,
}

impl Outline {
    /// The boxes of the meshes `root` and everything under it draw, each
    /// as the world matrix of a unit cube (−0.5..0.5) round its mesh.
    fn drawn_boxes(&self, io: &Io, root: Entity) -> Vec<Mat4> {
        let (drawn, children) = (io.read(self.drawn), io.read(self.children));
        let (drawn, children) = (drawn.view(), children.view());
        let mut boxes = Vec::new();
        let mut stack = vec![root];
        while let Some(entity) = stack.pop() {
            // Its mesh's bounds, once loaded.
            let bounds = |mesh: &Mesh| (mesh.vertices > 0).then_some((mesh.min, mesh.max));
            if let Some((world, mesh, skinned)) = drawn.get(entity) {
                let mesh = match (mesh, skinned) {
                    (Some(draw), _) => draw.mesh.get().and_then(bounds),
                    (None, Some(draw)) => draw.mesh.get().and_then(bounds),
                    (None, None) => None,
                };
                if let Some((min, max)) = mesh {
                    // A flat mesh (a floor) still gets a box to see.
                    let size = (max - min).max(Vec3::splat(1e-3));
                    boxes.push(world.matrix() * Mat4::from_translation((min + max) * 0.5) * Mat4::from_scale(size));
                }
            }
            if let Some((kids,)) = children.get(entity) {
                stack.extend(kids.iter());
            }
        }
        boxes
    }
}

#[okami_block::block]
impl Block for Outline {
    fn process(&mut self, io: &Io) {
        let view = io.read(self.view);
        // Each tab's scene and eye.
        let tabs: Vec<(Entity, Vec3)> =
            io.read(self.edited).iter().filter_map(|(&tab, edited)| Some((edited.root?, super::tab_view(&view, tab).eye))).collect();
        let parents = io.read(self.parents);
        let parents = parents.view();
        let selected = io.read(self.selected);
        let mut draw = io.write(self.draw);
        for (entity, (selected, world, sprite)) in selected.view().iter() {
            let root = parents.scene_of(entity);
            let Some(&(_, eye)) = tabs.iter().find(|(r, _)| *r == root) else { continue };
            let layer = &mut draw.scene(root).on_top;
            let color = if selected.active { SELECTED_ACTIVE } else { SELECTED };
            let boxes = self.drawn_boxes(io, entity);
            match boxes[..] {
                [one] => {
                    layer.box_lines_width(one, OUTLINE_WIDTH, color);
                }
                [] => {
                    let at = world.map_or(Vec3::ZERO, |w| w.matrix().w_axis.truncate());
                    // Not one round the eye (the scene's camera, looked
                    // through or from Home): it would cross the whole view.
                    let size = sprite.map_or(MARKER, |icon| icon.size.max_element());
                    if (at - eye).abs().max_element() <= size {
                        continue;
                    }
                    layer.box_lines_width(Mat4::from_translation(at) * Mat4::from_scale(Vec3::splat(size)), OUTLINE_WIDTH, color);
                }
                _ => {
                    let corners = boxes.iter().flat_map(|&b| {
                        (0..8).map(move |i| {
                            let unit = Vec3::new((i & 1) as f32, ((i >> 1) & 1) as f32, ((i >> 2) & 1) as f32) - Vec3::splat(0.5);
                            b.transform_point3(unit)
                        })
                    });
                    let (min, max) = corners.fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(lo, hi), p| (lo.min(p), hi.max(p)));
                    let around = Mat4::from_translation((min + max) * 0.5) * Mat4::from_scale(max - min);
                    layer.box_lines_width(around, OUTLINE_WIDTH, color);
                }
            }
        }
    }
}
