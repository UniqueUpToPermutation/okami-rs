// Diffuse plus a shiny highlight (Blinn-Phong): every light, by the angle it
// meets the surface at, and how near the half vector is to the normal.
// `engine:functions/blinn_phong`. As bright as lambert for the diffuse part.
fn blinn_phong(
    base_color: vec3<f32>,
    specular: vec3<f32>,  //= [0.5, 0.5, 0.5]
    shininess: f32,       //= 32.0
    normal: vec3<f32>,    //= world_normal
    position: vec3<f32>,  //= world_position
    view: vec3<f32>,      //= view_dir
    occlusion: f32,       //= 1.0
) -> vec3<f32> {          //= color
    // `specular`: the highlight's colour. Higher `shininess`: a smaller, sharper
    // one. `occlusion`, 0..1: how much of the ambient light reaches.
    //
    // The scene's ambient light, diffused (no highlight: it comes from
    // everywhere).
    var light = base_color * (okami_ambient() * occlusion);
    for (var i = 0u; i < okami_light_count(); i += 1u) {
        let item = okami_light(i);
        let l = okami_light_direction(item, position);
        // Halfway between the light and the eye: the highlight is where it
        // lines up with the normal.
        let h = normalize(l + view);
        let n_dot_l = saturate(dot(normal, l));
        let n_dot_h = saturate(dot(normal, h));
        // Fading with n_dot_l too, so it can't shine past the terminator.
        let shine = pow(n_dot_h, shininess) * n_dot_l;
        let radiance = item.color * (item.intensity * okami_light_attenuation(item, position));
        light += (base_color * n_dot_l + specular * shine) * radiance;
    }
    return light;
}
