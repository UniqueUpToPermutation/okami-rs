
// ---- drawing in part (`VisibleRange`'s `fade`; `Fade` in Rust) ----
//
// An instance's `entity` is two things: its low 24 bits the entity's index + 1, its
// high byte how much of it is drawn. 0: all of it. Else a step, 1 to 127, of the
// 128 it comes in, or, with 128 added, goes in.

// Set in the pipelines of what's fading: the others have no `discard`.
override okami_fading: bool = false;
// And where it's there or not, by which there's more of: the depth ambient occlusion
// is worked out from, where a surface full of holes would shade itself.
override okami_fade_at_once: bool = false;

// Which entity that is: what the ID pass writes.
fn okami_entity(entity: u32) -> u32 {
    return entity & 0xffffffu;
}

// Whether `step` of 128 (from 0) is one of those drawn.
fn okami_step_drawn(entity: u32, step: u32) -> bool {
    let fade = entity >> 24u;
    if fade == 0u {
        return true;
    }
    return (step < (fade & 127u)) != (fade >= 128u);
}

// Leave out the pixel at `position` (a fragment's `@builtin(position)`), if it isn't
// one of those drawn. The pattern is Jimenez's interleaved gradient noise:
// any few pixels beside each other have steps spread evenly, without the
// grid of an ordered one. Something coming and something going at the same
// step share the pixels out between them.
fn okami_fade(position: vec4<f32>, entity: u32) {
    if okami_fading {
        let noise = fract(52.9829189 * fract(dot(floor(position.xy), vec2<f32>(0.06711056, 0.00583715))));
        let step = select(min(u32(noise * 128.0), 127u), 63u, okami_fade_at_once);
        if !okami_step_drawn(entity, step) {
            discard;
        }
    }
}

// Leave out what's half gone: for the ID pass, where a click is on one thing.
fn okami_fade_whole(entity: u32) {
    if !okami_step_drawn(entity, 63u) {
        discard;
    }
}

// ---- drawn in a colour (VS Code's *Mesh levels*) ----

// Set in the pipelines of what is: its instance's colour is the one.
override okami_tinted: bool = false;

// What a material gave, `color`; or `tint`, as bright as that was.
fn okami_tint(color: vec4<f32>, tint: vec4<f32>) -> vec4<f32> {
    if okami_tinted {
        let light = saturate(dot(color.rgb, vec3<f32>(0.2126, 0.7152, 0.0722)));
        return vec4<f32>(tint.rgb * (0.25 + 0.75 * sqrt(light)), color.a);
    }
    return color;
}
