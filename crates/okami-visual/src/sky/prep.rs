//! [`SkyPrep`]: the sky's draw, for the colour pass.

use okami_asset::ShaderKind;
use okami_block::{Block, In, Io, Out, Ports};
use okami_ecs::Assets;

use crate::{
    MaterialBackend,
    draws::{DrawList, SKY_DRAWS},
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
        let sky = frame.as_ref().and_then(|frame| frame.sky);
        let material = sky.and_then(|key| materials.get(key)).filter(|material| material.kind == ShaderKind::Sky);
        let Some(material) = material else { return };
        list.pipeline(&material.pipelines);
        list.bind_group(1, &material.bind_group);
        list.draw(0..3, 0..1);
        list.covers_target = !material.discards;
    }
}
