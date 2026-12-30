// The light past white round `uv`, up to `radius` (of the picture's
// height) away, nearer counting more: 48 places on a spiral. A small glow;
// a wide one would want a smaller picture to blur.
fn spill(uv: vec2<f32>, radius: f32) -> vec3<f32> {
    let size = okami_picture_size();
    let round = vec2<f32>(size.y / size.x, 1.0) * radius;
    var sum = vec3<f32>(0.0);
    var weights = 0.0;
    for (var k = 0; k < 48; k++) {
        let out = (f32(k) + 0.5) / 48.0;
        let angle = f32(k) * 2.399963; // the golden angle
        let weight = 1.0 - out;
        let light = okami_picture(uv + vec2<f32>(cos(angle), sin(angle)) * sqrt(out) * round).rgb;
        sum += max(light - 1.0, vec3<f32>(0.0)) * weight;
        weights += weight;
    }
    return sum / weights;
}
