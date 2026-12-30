// A soft round dot in a sprite's middle: how opaque it is at `at`.
fn soft_dot(
    at: vec2<f32>,  //= uv
) -> f32 {
    let from_edge = max(1.0 - distance(at, vec2<f32>(0.5)) * 2.0, 0.0);
    return from_edge * from_edge;
}
