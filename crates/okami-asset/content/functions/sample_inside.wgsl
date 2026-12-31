// A texture read without its other side showing at the edges: sampling
// wraps round, so at an edge it mixes in the opposite one (a thin line down a
// sprite's side). For a picture shown once, not repeated.
// `engine:functions/sample_inside`.
fn sample_inside(
    texture: texture_2d<f32>,
    uv: vec2<f32>,  //= uv
) -> vec4<f32> {    //= color
    // Not past the outer texels' middles. Drawn small, a smaller mip is
    // read, whose texels are about a pixel wide.
    let texel = max(1.0 / vec2<f32>(textureDimensions(texture)), 2.0 * fwidth(uv));
    let edge = min(0.5 * texel, vec2<f32>(0.5));
    return okami_sample(texture, clamp(uv, edge, 1.0 - edge));
}
