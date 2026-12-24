//! [`SkyPrep`]: the sky's draw, for the colour pass.

use okami_asset::{AssetKey, ShaderKind};
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::Assets;

use crate::{
    MaterialBackend,
    draws::{DrawList, SKY_DRAWS},
    instancing::ViewRanges,
    frame::{FRAME, FrameInfo},
};

/// Gets the background ready: the sky behind everything, from its
/// material.
///
/// The scene's sky ([`Sky`](crate::Sky)), once its material has a backend
/// of kind `sky`: one fullscreen triangle. Output `list` (tag
/// [`SKY_DRAWS`]); it covers the target unless the shader `discard`s.
#[derive(Ports, Default)]
pub struct SkyPrep {
    #[input(requests = FRAME)]
    pub frame: In<Option<FrameInfo>>,
    #[input]
    pub materials: In<Assets<MaterialBackend>>,
    #[output(provides = SKY_DRAWS)]
    pub list: Out<DrawList>,
}

#[okami_block::block]
impl Block for SkyPrep {
    fn process(&mut self, io: &Io) {
        let mut list = io.write(self.list);
        list.clear();
        let frame = io.read(self.frame);
        let materials = io.read(self.materials);
        let materials = materials.view();
        let Some(frame) = &*frame else { return };
        // Each view's scene's sky: a draw per sky, in the frustums of the
        // views showing it.
        let mut skies: Vec<AssetKey> = frame.views.iter().filter_map(|view| view.sky).collect();
        skies.sort_unstable();
        skies.dedup();
        let mut covers = true;
        for key in skies {
            let Some(material) = materials.get(key).filter(|material| material.kind == ShaderKind::Sky) else { continue };
            let mut instances = ViewRanges::default();
            for view in frame.views.iter().filter(|view| view.sky == Some(key)) {
                instances.set(view.frustum, 0..1);
            }
            list.pipeline(&material.pipelines);
            list.bind_group(1, &material.bind_group);
            list.draw(0..3, instances);
            covers &= !material.discards;
        }
        list.covers_target = covers && !list.is_empty();
    }
}
