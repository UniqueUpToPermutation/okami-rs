//! [`AnimationTree`]: which clips a character plays when, and how they're
//! blended (docs/design/third-person.md §2).

use okami_animation::tree::Tree;
use okami_block::Tag;

use crate::{Asset, LoadRequest, Loaded, PoseClip, Release, Resource};

/// A `.animation.toml` file: its [`Tree`] and the clips it plays, one for each
/// of [`Tree::clips`]. The front end is all there is: the sim poses from it.
#[derive(Debug, Clone, PartialEq)]
pub struct AnimationTree {
    pub tree: Tree,
    pub clips: Vec<Resource<PoseClip>>,
}

impl Asset for AnimationTree {
    type Data = ();
    const KIND: &'static str = "animation";
    const LOAD: Tag<LoadRequest<Self>> = Tag::named("okami_asset::animation::load");
    const LOADED: Tag<Loaded<Self>> = Tag::named("okami_asset::animation::loaded");
    const RELEASE: Tag<Release<Self>> = Tag::named("okami_asset::animation::release");
}
