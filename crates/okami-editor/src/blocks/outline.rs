//! [`Outline`]: boxes round what's selected, and what's hovered in the Scene panel.

use std::collections::HashSet;

use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::{Children, Entity, Parent, Query, WorldTransform};
use okami_geometry::{CsgOp, EdgeTopology, Points};
use okami_sim::{Collider, Collider2D, Csg, CsgComposite, effective_collider, flattened, visualizers::draw_collider};
use okami_visual::{
    CameraQuery, DebugDraw, LayerCameraQuery, Layers, TextString, TextureCollection, VisibleRange,
    glam::{Mat4, Vec2, Vec3, Vec4},
    skinned_mesh::SkinnedDraw,
    sprite::{Billboard, SpriteDraw},
    static_mesh::MeshDraw,
    terrain::Terrain,
    okami_asset::Mesh,
    text::TextDraw,
};

use super::{EDITED, Edited, Hovered, ICONS, PerTab, Selected};

/// The boxes round what's selected: the active entity's, the others'.
const SELECTED_ACTIVE: Vec4 = Vec4::new(1.0, 0.8, 0.25, 1.0);
const SELECTED: Vec4 = Vec4::new(1.0, 0.5, 0.1, 0.8);
/// How far a selected entity is seen from, and until where it isn't yet.
const RANGE: Vec4 = Vec4::new(0.45, 0.85, 1.0, 1.0);
/// Its rings' sides.
const RING: u32 = 96;
/// What the pointer is over in the Scene panel, selected or not.
const HOVERED: Vec4 = Vec4::new(0.05, 0.55, 1.0, 1.0);
/// The box round a selected entity that draws nothing (world units).
const MARKER: f32 = 0.3;
/// Their lines' width (pixels): wider than debug drawing's, to be seen.
const OUTLINE_WIDTH: f32 = 3.0;
/// A selected CSG object's cutters, which have no faces of their own to
/// see: a subtract's, an intersect's.
const SUBTRACT: Vec4 = Vec4::new(1.0, 0.3, 0.25, 0.8);
const INTERSECT: Vec4 = Vec4::new(0.3, 0.6, 1.0, 0.8);
const CUTTER_WIDTH: f32 = 1.5;
/// A selected face of a CSG primitive: filled, its edges drawn.
const FACE_FILL: Vec4 = Vec4::new(1.0, 0.8, 0.25, 0.3);
const FACE_EDGE: Vec4 = Vec4::new(1.0, 0.95, 0.6, 1.0);

/// What's selected: where, and its sprite (an icon's box is its sprite's).
type SelectedQuery = Query<(Selected, Option<WorldTransform>, Option<SpriteDraw>)>;
/// What's hovered in the Scene panel: as [`SelectedQuery`].
type HoveredQuery = Query<(Hovered, Option<Selected>, Option<WorldTransform>, Option<SpriteDraw>)>;
/// Mesh data (CSG primitives', and any other): drawn by their edges; where
/// they are, how they join their object, which that is.
type Meshes = Query<(Points, EdgeTopology, Option<WorldTransform>, Option<Csg>, Option<Parent>)>;
/// CSG objects: their primitives, what they make, where they are.
type CsgObjects = Query<(Csg, Option<Children>, Option<CsgComposite>, Option<WorldTransform>)>;
/// Colliders, 3D or 2D, where they are, and the ground beside them.
type Colliders = Query<(Option<Collider>, Option<Collider2D>, Option<WorldTransform>, Option<Terrain>, Option<TextureCollection>)>;
/// What draws a mesh, a sprite, text or ground, and where.
type Drawn = Query<(
    WorldTransform,
    Option<MeshDraw>,
    Option<SkinnedDraw>,
    Option<SpriteDraw>,
    Option<TextDraw>,
    Option<TextString>,
    Option<Terrain>,
)>;

/// A box round each selected entity, on top (the active one brighter), and
/// round what's hovered in the Scene panel (in its own colour):
/// one mesh's, sprite's, text's or terrain's own (turned with it), the box holding all it draws (a group,
/// a nested scene); for a trigger, or a collider on what draws nothing, the collider's shape; or a small one where it is (nothing drawn), as big as
/// its icon if it has one (a light, a camera, an `EditorIcon`). And rings on the ground as far off as a
/// selected entity's own `VisibleRange` begins and ends. Drawn
/// where things were as the step began (a step behind a drag), in the
/// view of the tab whose scene it's in, through the camera of its layer.
#[derive(Ports, Default)]
pub struct Outline {
    /// The project's.
    layers: Layers,
    #[input]
    pub selected: In<SelectedQuery>,
    #[input]
    pub hovered: In<HoveredQuery>,
    #[input]
    pub drawn: In<Drawn>,
    /// Whose sprites are icons: not what the scene draws.
    #[input(requests = ICONS)]
    pub icons: In<HashSet<Entity>>,
    #[input]
    pub children: In<Query<(Children,)>>,
    #[input]
    pub view: In<CameraQuery>,
    #[input]
    pub layer_cameras: In<LayerCameraQuery>,
    #[input(requests = EDITED)]
    pub edited: In<PerTab<Edited>>,
    #[input]
    pub parents: In<Query<(Parent,)>>,
    /// Mesh data (drawn as their edges) and CSG objects (their cutters
    /// drawn when they or one of their primitives is selected).
    #[input]
    pub meshes: In<Meshes>,
    #[input]
    pub csg_objects: In<CsgObjects>,
    #[input]
    pub pointed: In<super::hide_made::Pointed>,
    /// The tabs' views: in geometry edit, a selected CSG object gets no box
    /// (its elements are what's edited), only its cutters.
    #[input]
    pub tabs: In<Query<(super::EditorTab, Option<super::ViewState>)>>,
    /// Drawn for a trigger, and for what has nothing else to show.
    #[input]
    pub colliders: In<Colliders>,
    #[output]
    pub draw: Out<DebugDraw>,
}

impl Outline {
    pub fn new(layers: Layers) -> Self {
        Self { layers, ..Self::default() }
    }

    /// Face number `face` of `primitive` as the solid of `object` has it
    /// (what's left of it once cut): filled and its edges drawn, on top.
    fn draw_face(&self, io: &Io, object: Entity, primitive: Entity, face: u32, layer: &mut okami_visual::debug::DebugLayer) {
        let objects = io.read(self.csg_objects);
        let objects = objects.view();
        let Some((_, _, Some(composite), world)) = objects.get(object) else { return };
        let world = world.map_or(Mat4::IDENTITY, |w| w.matrix());
        let ours = |of: okami_geometry::FaceId| of.face == face && composite.child(of.primitive) == Some(primitive);
        for polygon in composite.solid.polygons.iter().filter(|p| ours(p.face)) {
            let place = |v: glam::DVec3| world.transform_point3(v.as_vec3());
            for [a, b, c] in polygon.triangles() {
                layer.triangle(place(a), place(b), place(c), FACE_FILL);
            }
            // Its outline and holes: the face's own edges, not its triangles'.
            for ring in polygon.rings() {
                for (i, &a) in ring.iter().enumerate() {
                    layer.line_width(place(a), place(ring[(i + 1) % ring.len()]), OUTLINE_WIDTH, FACE_EDGE);
                }
            }
        }
    }

    /// The boxes of the meshes, sprites and texts `root` and everything
    /// under it draw, each as the world matrix of a unit cube (−0.5..0.5)
    /// round it.
    fn drawn_boxes(&self, io: &Io, root: Entity) -> Vec<Mat4> {
        let (drawn, children) = (io.read(self.drawn), io.read(self.children));
        let (drawn, children) = (drawn.view(), children.view());
        let icons = io.read(self.icons);
        let mut boxes = Vec::new();
        let mut stack = vec![root];
        while let Some(entity) = stack.pop() {
            if let Some((world, mesh, skinned, sprite, text, string, terrain)) = drawn.get(entity) {
                let sprite = sprite.filter(|_| !icons.contains(&entity));
                boxes.extend(own_boxes(world.matrix(), mesh, skinned, sprite, text, string, terrain));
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
        let views = io.read(self.tabs);
        let views = views.view();
        let geometry = |tab: Entity| views.get(tab).and_then(|(_, v)| v).is_some_and(|v| v.painting() && v.geometry());
        // (its scene, its eye, geometry edit)
        let tabs: Vec<(Entity, okami_visual::PlacedCamera, bool)> = io
            .read(self.edited)
            .iter()
            .filter_map(|(&tab, edited)| Some((edited.root?, super::tab_view(&view, tab), geometry(tab))))
            .collect();
        let parents = io.read(self.parents);
        let parents = parents.view();
        let layer_cameras = io.read(self.layer_cameras);
        let world_of = parents.world();
        let layer_of = |entity| world_of.map_or("", |world| self.layers.name_of(world, entity));
        let (selected, hovered) = (io.read(self.selected), io.read(self.hovered));
        let (selected, hovered) = (selected.view(), hovered.view());
        // What's selected, then what's only hovered (drawn over it).
        let outlined = selected
            .iter()
            .map(|(entity, (selected, world, sprite))| (entity, Some(selected), world, sprite))
            .chain(hovered.iter().filter_map(|(entity, (_, selected, world, sprite))| selected.is_none().then_some((entity, None, world, sprite))));
        let (meshes, objects) = (io.read(self.meshes), io.read(self.csg_objects));
        let (meshes, objects) = (meshes.view(), objects.view());
        let pointed = io.read(self.pointed);
        let colliders = io.read(self.colliders);
        let colliders = colliders.view();
        let mut draw = io.write(self.draw);
        // CSG objects with something of theirs selected: (object, its scene).
        let mut csg = Vec::new();
        for (entity, selected, world, sprite) in outlined {
            let root = parents.scene_of(entity);
            let Some(&(_, view, geometry)) = tabs.iter().find(|(r, ..)| *r == root) else { continue };
            let layer = &mut draw.layer(root, layer_of(entity)).on_top;
            let pointed_at = hovered.get(entity).is_some();
            let active = selected.is_some_and(|s| s.active);
            let color = match (pointed_at, active) {
                (true, _) => HOVERED,
                (false, true) => SELECTED_ACTIVE,
                (false, false) => SELECTED,
            };
            if let (Some(world), Some(range)) = (world_of.filter(|_| selected.is_some()), world_of.and_then(|w| w.get::<VisibleRange>(entity))) {
                let (from, scale) = VisibleRange::measured_from(world, entity);
                for away in [range.from, range.to].into_iter().filter(|away| *away > 0.0 && away.is_finite()) {
                    let at = |i: u32| {
                        let (sin, cos) = (i as f32 / RING as f32 * std::f32::consts::TAU).sin_cos();
                        from + Vec3::new(cos, 0.0, sin) * away * scale
                    };
                    for i in 0..RING {
                        layer.line_width(at(i), at(i + 1), OUTLINE_WIDTH, RANGE);
                    }
                }
            }
            let composed = objects.get(entity).is_some_and(|(_, _, composite, _)| composite.is_some());
            // Mesh data (a CSG primitive's): its edges. An object's are what
            // it makes: that has a box, as other meshes drawn do.
            if let Some((points, edges, world, _, parent)) = meshes.get(entity).filter(|_| !composed) {
                let world = world.map_or(Mat4::IDENTITY, |w| w.matrix());
                for (a, b) in mesh_edges(points, edges, world) {
                    layer.line_width(a, b, OUTLINE_WIDTH, color);
                }
                if let (Some(face), Some(parent)) = (selected.and_then(|s| s.face), parent) {
                    self.draw_face(io, parent.get(), entity, face, layer);
                }
                csg.extend(parent.filter(|_| selected.is_some()).map(|p| (p.get(), root)));
                continue;
            }
            if composed {
                if selected.is_some() {
                    csg.push((entity, root));
                }
                if geometry && !pointed_at {
                    continue;
                }
            }
            let boxes = self.drawn_boxes(io, entity);
            // A point set whose points are being edited: `elements` draws them.
            let points = pointed.view().get(entity).is_some_and(|(points, ..)| !points.positions.is_empty());
            if geometry && active && !pointed_at && points && boxes.is_empty() {
                continue;
            }
            // Its collider: a trigger's always, as nothing else says how far it reaches.
            let collider = colliders.get(entity).and_then(|(solid, flat, at, terrain, textures)| {
                Some((effective_collider(solid, flat)?, at, terrain.zip(textures.and_then(TextureCollection::heights))))
            });
            if let Some(((collider, flat), at, ground)) = collider.filter(|((c, _), ..)| c.trigger || boxes.is_empty()) {
                let at = at.map_or(Mat4::IDENTITY, |w| w.matrix());
                draw_collider(draw.layer(root, layer_of(entity)), &collider, ground, if flat { flattened(at) } else { at });
                if boxes.is_empty() {
                    continue;
                }
            }
            let layer = &mut draw.layer(root, layer_of(entity)).on_top;
            match boxes[..] {
                [one] => {
                    layer.box_lines_width(one, OUTLINE_WIDTH, color);
                }
                [] => {
                    let at = world.map_or(Vec3::ZERO, |w| w.matrix().w_axis.truncate());
                    // Not one round the eye (the scene's camera, looked
                    // through or from Home): it would cross the whole view.
                    let size = sprite.map_or(MARKER, |icon| icon.size.max_element());
                    let eye = world_of.map_or(view, |w| okami_visual::seen_from(&self.layers, w, &layer_cameras, root, entity, view)).eye;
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
        csg.sort();
        csg.dedup();
        for (object, root) in csg {
            let Some((_, Some(children), ..)) = objects.get(object) else { continue };
            for child in children.iter() {
                let Some((points, edges, world, Some(csg), _)) = meshes.get(child) else { continue };
                let color = match csg.op {
                    CsgOp::Union => continue,
                    CsgOp::Subtract => SUBTRACT,
                    CsgOp::Intersect => INTERSECT,
                };
                let world = world.map_or(Mat4::IDENTITY, |w| w.matrix());
                for (a, b) in mesh_edges(points, edges, world) {
                    draw.layer(root, layer_of(child)).on_top.line_width(a, b, CUTTER_WIDTH, color);
                }
            }
        }
    }
}

/// The boxes of what one entity draws, placed by `world`, each as what
/// places a unit cube (−0.5..0.5) round it (a mesh's once it's loaded).
pub(super) fn own_boxes(
    world: Mat4,
    mesh: Option<&MeshDraw>,
    skinned: Option<&SkinnedDraw>,
    sprite: Option<&SpriteDraw>,
    text: Option<&TextDraw>,
    string: Option<&TextString>,
    terrain: Option<&Terrain>,
) -> impl Iterator<Item = Mat4> {
    let bounds = |mesh: &Mesh| (mesh.vertices > 0).then_some((mesh.min, mesh.max));
    let sprite = sprite.map(|sprite| sprite_box(sprite, world));
    let text = text.zip(string).and_then(|(text, string)| text.local_bounds(string.as_str()));
    let text = text.map(|bounds| world * unit_cube_round(bounds.min, bounds.max));
    let terrain = terrain.map(|terrain| {
        // As high as it could be: the heightmap needn't use it all.
        let half = Vec3::new(terrain.size.x, 0.0, terrain.size.y) / 2.0;
        world * unit_cube_round(-half, half + Vec3::Y * terrain.height)
    });
    let mesh = match (mesh, skinned) {
        (Some(draw), _) => draw.mesh.get().and_then(bounds),
        (None, Some(draw)) => draw.mesh.get().and_then(bounds),
        (None, None) => None,
    };
    let mesh = mesh.map(|(min, max)| world * unit_cube_round(min, max));
    [sprite, text, terrain, mesh].into_iter().flatten()
}

/// What places a unit cube (−0.5..0.5) round `min..max`.
fn unit_cube_round(min: Vec3, max: Vec3) -> Mat4 {
    // Something flat (a floor, a sprite) still gets a box to see.
    Mat4::from_translation((min + max) * 0.5) * Mat4::from_scale((max - min).max(Vec3::splat(1e-3)))
}

/// A sprite's box, as the world matrix of a unit cube: its quad, turned
/// and spun with it. A billboard's holds it whichever way it faces.
fn sprite_box(sprite: &SpriteDraw, world: Mat4) -> Mat4 {
    if sprite.billboard != Billboard::Fixed {
        let bounds = sprite.world_bounds(world);
        return unit_cube_round(bounds.min, bounds.max);
    }
    let corner = |at: Vec2| ((at - sprite.anchor) * sprite.size).extend(0.0);
    let (a, b) = (corner(Vec2::ZERO), corner(Vec2::ONE));
    world * Mat4::from_rotation_z(sprite.spin) * unit_cube_round(a.min(b), a.max(b))
}

/// Mesh data's edges, placed by `world`.
fn mesh_edges(points: &Points, edges: &EdgeTopology, world: Mat4) -> Vec<(Vec3, Vec3)> {
    let at = |point: u32| points.positions.get(point as usize).map(|&p| world.transform_point3(p));
    (0..edges.len() as u32).filter_map(|edge| edges.ends(edge)).filter_map(|[a, b]| Some((at(a)?, at(b)?))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use okami_visual::okami_asset::{ContentPort, Registry, import::MaterialImporter};

    /// Where a box's low and high corners are.
    fn corners(sprite: &SpriteDraw, world: Mat4) -> (Vec3, Vec3) {
        let cube = sprite_box(sprite, world);
        (cube.transform_point3(Vec3::splat(-0.5)), cube.transform_point3(Vec3::splat(0.5)))
    }

    fn near(a: Vec3, b: Vec3) -> bool {
        a.abs_diff_eq(b, 2e-3) // a flat box is 1e-3 thick
    }

    #[test]
    fn a_sprites_box_is_its_quad() {
        // Hanging from its top middle, as the menu's pictures do.
        let material = Registry::new().load(&ContentPort::direct::<MaterialImporter>("", |_| {}), "none");
        let sprite = SpriteDraw::new(material).with_size(Vec2::new(4.0, 2.0)).with_anchor(Vec2::new(0.5, 1.0));
        let (low, high) = corners(&sprite, Mat4::from_translation(Vec3::new(10.0, 5.0, 0.0)));
        assert!(near(low, Vec3::new(8.0, 3.0, 0.0)) && near(high, Vec3::new(12.0, 5.0, 0.0)), "{low} {high}");

        // Spun a quarter turn about its anchor: it reaches out to +X.
        let spun = sprite.clone().with_spin(std::f32::consts::FRAC_PI_2);
        let (low, high) = corners(&spun, Mat4::IDENTITY);
        assert!(near(low, Vec3::new(2.0, -2.0, 0.0)) && near(high, Vec3::new(0.0, 2.0, 0.0)), "{low} {high}");
    }
}
