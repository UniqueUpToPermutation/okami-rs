use okami_asset::functions::math::*;

/// A cobblestone's colour: each stone lighter or darker by its own random
/// number `id`, darker towards its edge, mortar where two meet (`edge` near
/// 0), and grime over all.
#[output(color)]
pub fn cobble(stone: Vec3, mortar: Vec3, id: f32, edge: f32, grime: f32) -> Vec3 {
    let shade = mix(0.7, 1.2, id);
    let round = mix(0.55, 1.0, smoothstep(0.0, 0.25, edge));
    let face = stone * shade * round;
    mix(mortar, face, smoothstep(0.02, 0.06, edge)) * mix(0.75, 1.1, grime)
}
