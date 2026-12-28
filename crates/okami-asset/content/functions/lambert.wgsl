// Diffuse light: each light adds its colour, by how squarely it meets the
// surface and how far it is, and the scene's ambient light adds to them.
// `engine:functions/lambert`.
fn lambert(
    base_color: vec3<f32>,
    normal: vec3<f32>,    //= world_normal
    position: vec3<f32>,  //= world_position
    occlusion: f32,       //= 1.0
) -> vec3<f32> {          //= color
    // `occlusion`, 0..1: how much of the ambient light reaches (an occlusion map).
    var light = okami_ambient() * occlusion;
    for (var i = 0u; i < okami_light_count(); i += 1u) {
        let item = okami_light(i);
        // 1 when the light hits head-on, 0 at a grazing angle or from behind.
        let n_dot_l = saturate(dot(normal, okami_light_direction(item, position)));
        // Fading with distance (a directional light doesn't), and shadowed.
        let strength = item.intensity * okami_light_attenuation(item, position);
        light += item.color * n_dot_l * strength;
    }
    return base_color * light;
}
