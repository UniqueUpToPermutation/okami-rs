//! The sub-blocks a kind's renderer has for the colour, transparent, ID and shadow
//! passes (design/render-passes.md P5). The colour and ID ones each record the kind's draw list as a
//! [`PassBundle`](crate::draws::PassBundle) for their pass; the transparent
//! one hands its draws over to be sorted with the other kinds'
//! ([`TransparentSort`](crate::TransparentSort)).
//!
//! Every kind's are the same but for their tag (a pass block requests one
//! tag per kind, to play them in draw order), so they're made by these
//! macros: `color_pass!(MeshColorPass, MESH_COLOR, "mesh", "the meshes")`
//! defines the tag and the block. (A `macro_rules!` macro writes Rust code
//! from a pattern at compile time; each block is still a struct of its
//! own, shown in VS Code's graph like any other.)

/// Defines a kind's colour pass sub-block and its tag.
macro_rules! color_pass {
    ($name:ident, $tag:ident, $kind:literal, $what:literal) => {
        #[doc = concat!("The tag of [`", stringify!($name), "`]'s bundle: the colour pass plays it.")]
        pub const $tag: okami_block::Tag<$crate::draws::PassBundle> =
            okami_block::Tag::named(concat!("okami_visual::render::color::", $kind));

        #[doc = concat!("Draws ", $what, " in the colour pass: records the kind's list (input `list`, \
            linked by its renderer) as a render bundle for [`ColorPass`](crate::ColorPass) \
            (the HDR image and the depth buffer, through the scene's camera, each material's \
            main shader), but for blended materials, which are the transparent pass's. Output `bundle`.")]
        #[derive(okami_block::Ports, Default)]
        pub struct $name {
            #[input(requests = $crate::frame::FRAME)]
            pub frame: okami_block::In<Option<$crate::frame::FrameInfo>>,
            #[input]
            pub list: okami_block::In<$crate::draws::DrawList>,
            #[output(provides = $tag)]
            pub bundle: okami_block::Out<$crate::draws::PassBundle>,
        }

        #[okami_block::block]
        impl okami_block::Block for $name {
            fn process(&mut self, io: &okami_block::Io) {
                let frame = io.read(self.frame);
                let bundle = frame.as_ref().map(|frame| {
                    let what = $crate::draws::Recorded {
                        variant: $crate::Variant::Main,
                        draws: $crate::Draws::Opaque,
                        color_format: frame.context.color_format,
                        into: $crate::draws::DrawnInto::Picture,
                        view: None,
                    };
                    $crate::draws::record(frame, &io.read(self.list), &what, concat!("okami ", $kind, " colour"))
                });
                *io.write(self.bundle) = bundle.unwrap_or_default();
            }
        }
    };
}

/// Defines a kind's ID pass sub-block and its tag.
macro_rules! id_pass {
    ($name:ident, $tag:ident, $kind:literal, $what:literal) => {
        #[doc = concat!("The tag of [`", stringify!($name), "`]'s bundle: the ID pass plays it.")]
        pub const $tag: okami_block::Tag<$crate::id_pass::IdBundles> =
            okami_block::Tag::named(concat!("okami_visual::render::id::", $kind));

        #[doc = concat!("Draws ", $what, " in the ID pass, only in a frame with a click to \
            answer (input `picks`): records the kind's list (input `list`, linked by its \
            renderer) as render bundles for [`IdPass`](crate::IdPass) (the ID image, \
            through the same cameras as the picture, each material's ID shader), what's \
            opaque and what's blended apart, as the stack's passes are. Output `bundles`.")]
        #[derive(okami_block::Ports, Default)]
        pub struct $name {
            #[input(requests = $crate::frame::FRAME)]
            pub frame: okami_block::In<Option<$crate::frame::FrameInfo>>,
            #[input(requests = $crate::id_pass::PICKS)]
            pub picks: okami_block::In<Vec<$crate::Ask>>,
            #[input]
            pub list: okami_block::In<$crate::draws::DrawList>,
            #[output(provides = $tag)]
            pub bundles: okami_block::Out<$crate::id_pass::IdBundles>,
        }

        #[okami_block::block]
        impl okami_block::Block for $name {
            fn process(&mut self, io: &okami_block::Io) {
                let frame = io.read(self.frame);
                let picks = io.read(self.picks);
                let bundles = frame.as_ref().and_then(|frame| {
                    let view = $crate::id_pass::picked_view(frame, &picks)?;
                    Some($crate::id_pass::IdBundles::record(frame, &io.read(self.list), view, concat!("okami ", $kind, " ids")))
                });
                *io.write(self.bundles) = bundles.unwrap_or_default();
            }
        }
    };
}

/// Defines a kind's transparent pass sub-block and its tag.
macro_rules! transparent_pass {
    ($name:ident, $tag:ident, $kind:literal, $what:literal) => {
        #[doc = concat!("The tag of [`", stringify!($name), "`]'s draws: [`TransparentSort`](crate::TransparentSort) sorts them in.")]
        pub const $tag: okami_block::Tag<$crate::TransparentDraws> =
            okami_block::Tag::named(concat!("okami_visual::render::transparent::", $kind));

        #[doc = concat!("Hands ", $what, " whose material is blended to the transparent pass: \
            the draws of the kind's list (input `list`, linked by its renderer), and which of \
            their instances each camera sees, back to front. Output `draws`, for \
            [`TransparentSort`](crate::TransparentSort) to put in order with the other kinds'.")]
        #[derive(okami_block::Ports, Default)]
        pub struct $name {
            #[input(requests = $crate::frame::FRAME)]
            pub frame: okami_block::In<Option<$crate::frame::FrameInfo>>,
            #[input]
            pub list: okami_block::In<$crate::draws::DrawList>,
            #[output(provides = $tag)]
            pub draws: okami_block::Out<$crate::TransparentDraws>,
        }

        #[okami_block::block]
        impl okami_block::Block for $name {
            fn process(&mut self, io: &okami_block::Io) {
                let frame = io.read(self.frame);
                io.write(self.draws).set(frame.as_ref(), &io.read(self.list));
            }
        }
    };
}

/// Defines a kind's occlusion depth sub-block and its tag.
macro_rules! occlusion_depth {
    ($name:ident, $tag:ident, $kind:literal, $what:literal) => {
        #[doc = concat!("The tag of [`", stringify!($name), "`]'s output: [`OcclusionPass`](crate::OcclusionPass) waits for it.")]
        pub const $tag: okami_block::Tag<bool> = okami_block::Tag::named(concat!("okami_visual::render::occlusion::", $kind));

        #[doc = concat!("Draws how far away ", $what, " are, for ambient occlusion: the kind's list \
            (input `list`, linked by its renderer), depth only, what's opaque of the first layer, \
            into the depth of each view whose scene asks for it \
            ([`Ambient::occlusion_radius`](crate::Ambient)), submitted. Output `drawn`.")]
        #[derive(okami_block::Ports, Default)]
        pub struct $name {
            #[input(requests = $crate::frame::FRAME)]
            pub frame: okami_block::In<Option<$crate::frame::FrameInfo>>,
            #[input]
            pub list: okami_block::In<$crate::draws::DrawList>,
            #[output(provides = $tag)]
            pub drawn: okami_block::Out<bool>,
        }

        #[okami_block::block]
        impl okami_block::Block for $name {
            fn process(&mut self, io: &okami_block::Io) {
                let frame = io.read(self.frame);
                let drawn = frame.as_ref().is_some_and(|frame| {
                    $crate::occlusion::draw_depth(frame, &io.read(self.list), concat!("okami ", $kind, " occlusion depth"))
                });
                *io.write(self.drawn) = drawn;
            }
        }
    };
}

/// Defines a kind's shadow pass sub-block and its tag.
macro_rules! shadow_pass {
    ($name:ident, $tag:ident, $kind:literal, $what:literal) => {
        #[doc = concat!("The tag of [`", stringify!($name), "`]'s output: [`HdrPasses`](crate::HdrPasses) waits for it.")]
        pub const $tag: okami_block::Tag<bool> = okami_block::Tag::named(concat!("okami_visual::render::shadow::", $kind));

        #[doc = concat!("Draws the shadows of ", $what, ": the kind's list (input `list`, linked by \
            its renderer), depth only, through the casting light, into the shadow map.")]
        ///
        /// When a light casts shadows: a render pass into each map (cleared
        /// by `Frame`), the list replayed as the materials' shadow variant
        /// (cut-outs and blended materials' clear parts let light through),
        /// submitted. Output `drawn`.
        #[derive(okami_block::Ports, Default)]
        pub struct $name {
            #[input(requests = $crate::frame::FRAME)]
            pub frame: okami_block::In<Option<$crate::frame::FrameInfo>>,
            #[input]
            pub list: okami_block::In<$crate::draws::DrawList>,
            #[output(provides = $tag)]
            pub drawn: okami_block::Out<bool>,
        }

        #[okami_block::block]
        impl okami_block::Block for $name {
            fn process(&mut self, io: &okami_block::Io) {
                let frame = io.read(self.frame);
                let drawn = frame.as_ref().is_some_and(|frame| {
                    $crate::shadow::draw_shadow(frame, &io.read(self.list), concat!("okami ", $kind, " shadow"))
                });
                *io.write(self.drawn) = drawn;
            }
        }
    };
}

pub(crate) use {color_pass, id_pass, occlusion_depth, shadow_pass, transparent_pass};
