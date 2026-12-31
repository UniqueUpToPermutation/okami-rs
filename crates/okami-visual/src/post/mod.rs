//! Post-processing: effects over the whole picture (docs/design/render-stack.md §5).
//!
//! An effect is a material of the domain `post`: one triangle over the
//! screen whose graph reads the picture so far (the nodes `picture` and
//! `picture_distance`, or `okami_picture(uv)` in a function in WGSL) and
//! gives each pixel its new colour. Which a view has is its scene's to say:
//! a [`PostProcess`] on an entity under the camera, usually from a prefab.
//! [`PostEffects`] draws them where the project's stack has `post`, before
//! tone mapping or after it.

mod effects;

use okami_asset::{AssetKey, Material, Resource};
use okami_ecs::{Component, Entity, EvenDisabled, Query, Shown, World};

use crate::{
    Camera, InstanceValues,
    params::{ParamName, ParamValue},
};

pub use effects::PostEffects;

/// The WGSL contract prepended to every post shader (after the globals and
/// material declarations): the picture, and the vertex stage.
pub const PRELUDE: &str = include_str!("prelude.wgsl");

/// The effects over the picture seen through the camera it's on or under,
/// in order. Usually a prefab's, placed under the camera, so that many
/// scenes share one:
///
/// ```toml
/// # prefabs/post.prefab.toml
/// [[entity]]
/// name = "post"
/// [[entity.PostProcess.effects]]
/// material = "post/fog.material.toml#fog.material"
/// [[entity.PostProcess.effects]]
/// material = "post/vignette.material.toml#vignette.material"
/// after_tonemap = true
/// values = { strength = 0.5 }
/// ```
///
/// A camera has one: the nearest (its own, else the least deep under it,
/// the first of those). One under another camera is that one's; one that's
/// [`Hidden`](okami_ecs::Hidden) or disabled doesn't count, which switches
/// it off. A camera from outside the scene it shows (the scene editor's
/// orbit view) takes the scene camera's.
///
/// [`InstanceValues`] on the same entity set its effects' values too, over
/// `values`: what a game changes while it runs, shown smoothly between two
/// ticks.
#[derive(Debug, Clone, Default, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct PostProcess {
    pub effects: Vec<PostEffect>,
}

impl Component for PostProcess {}

/// One of a [`PostProcess`]'s effects.
#[derive(Debug, Clone, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub struct PostEffect {
    /// Of the domain `post` (another does nothing).
    pub material: Resource<Material>,
    /// Over the screen's colours, once tone mapped (a vignette, film grain),
    /// not over light (fog, glow).
    #[serde(default)]
    pub after_tonemap: bool,
    /// Its material's `per = "instance"` parameters that are this one's own,
    /// by name. (Ones it doesn't have, or of another type, change nothing.)
    #[serde(default, skip_serializing_if = "InstanceValues::is_empty")]
    pub values: InstanceValues,
}

impl PostEffect {
    /// Over the light, before tone mapping.
    pub fn new(material: Resource<Material>) -> Self {
        Self { material, after_tonemap: false, values: InstanceValues::new() }
    }

    /// Over the screen's colours.
    pub fn after_tonemap(material: Resource<Material>) -> Self {
        Self { after_tonemap: true, ..Self::new(material) }
    }

    pub fn with_values(mut self, values: InstanceValues) -> Self {
        self.values = values;
        self
    }
}

/// Every [`PostProcess`], with its entity's own values.
pub type PostQuery = Query<EvenDisabled<(PostProcess, Option<Shown<InstanceValues>>)>>;

/// An effect of a view's, this frame ([`FrameView::effects`](crate::FrameView::effects)).
#[derive(Clone, Debug, PartialEq)]
pub struct ViewEffect {
    pub material: AssetKey,
    pub after_tonemap: bool,
    pub(crate) values: Vec<(ParamName, ParamValue)>,
}

/// The effects of the picture seen through `camera`: the nearest
/// [`PostProcess`]'s. Another of that camera's goes into `ignored`.
pub(crate) fn effects_of(posts: &PostQuery, world: &World, camera: Entity, ignored: &mut Vec<Entity>) -> Vec<ViewEffect> {
    let parent = |e: Entity| world.get::<okami_ecs::Parent>(e).map(|p| p.get());
    let depth = |e: Entity| std::iter::successors(Some(e), |&e| parent(e)).take_while(|&e| e != camera).count();
    let posts = posts.view();
    let mut its: Vec<_> = posts
        .iter()
        .filter(|&(e, _)| world.marked_by::<Camera>(e) == Some(camera) && !world.is_hidden(e))
        .map(|(e, found)| (depth(e), e, found))
        .collect();
    // (A stable sort: the first of the nearest.)
    its.sort_by_key(|(depth, ..)| *depth);
    let mut its = its.into_iter();
    let Some((_, _, (post, own))) = its.next() else { return Vec::new() };
    ignored.extend(its.map(|(_, e, _)| e));
    let own = own.as_deref().map_or(&[][..], |own| &own.0);
    post.effects
        .iter()
        .map(|effect| ViewEffect {
            material: effect.material.key(),
            after_tonemap: effect.after_tonemap,
            values: effect.values.0.iter().chain(own).copied().collect(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Param;
    use okami_ecs::{Ecs, Hidden, Parent};

    #[test]
    fn a_camera_has_the_nearest_under_it() {
        let registry = okami_asset::Registry::new();
        let port = okami_asset::ContentPort::<Material>::made_in_code(|_| {});
        let post = |name: &str| {
            let material = registry.load(&port, name);
            (material.key(), PostProcess { effects: vec![PostEffect::new(material)] })
        };
        let ((far_key, far_post), (near_key, near_post), (_, lens_post)) = (post("far"), post("near"), post("lens"));
        let ecs = Ecs::new();
        let [root, camera, group, far, near, lens] = std::array::from_fn(|_| ecs.world_mut().spawn());
        let of = |camera| {
            let (mut posts, mut ignored) = (PostQuery::default(), Vec::new());
            posts.refresh_from(&ecs);
            let effects = effects_of(&posts, &ecs.world(), camera, &mut ignored);
            (effects.iter().map(|e| e.material).collect::<Vec<_>>(), ignored)
        };
        {
            let mut world = ecs.world_mut();
            for (e, parent) in [(camera, root), (group, camera), (far, group), (near, camera), (lens, camera)] {
                world.insert(e, Parent::new(parent));
            }
            world.insert(camera, Camera::default());
            // Another camera under it: what's there is that one's.
            world.insert(lens, Camera::default());
            world.insert(lens, lens_post);
            world.insert(far, far_post);
        }
        assert_eq!(of(camera), (vec![far_key], vec![]));
        ecs.world_mut().insert(near, near_post);
        assert_eq!(of(camera), (vec![near_key], vec![far]), "nearer, though later");
        ecs.world_mut().insert(near, Hidden {});
        assert_eq!(of(camera), (vec![far_key], vec![]), "switched off");
        assert_eq!(of(root), (vec![], vec![]), "not a camera");
    }

    /// Its entity's own values come after the effect's: they win.
    #[test]
    fn its_entitys_values_win() {
        let registry = okami_asset::Registry::new();
        let port = okami_asset::ContentPort::<Material>::made_in_code(|_| {});
        let strength = Param::<f32>::new("strength");
        let ecs = Ecs::new();
        let camera = ecs.world_mut().spawn();
        let effect = PostEffect::after_tonemap(registry.load(&port, "a")).with_values(InstanceValues::new().with(strength, 0.25));
        ecs.world_mut().insert(camera, Camera::default());
        ecs.world_mut().insert(camera, PostProcess { effects: vec![effect] });
        ecs.world_mut().insert(camera, InstanceValues::new().with(strength, 0.75));
        let mut posts = PostQuery::default();
        posts.refresh_from(&ecs);
        let effects = effects_of(&posts, &ecs.world(), camera, &mut Vec::new());
        assert!(effects[0].after_tonemap);
        assert_eq!(effects[0].values, [strength.value(0.25), strength.value(0.75)]);
    }
}
