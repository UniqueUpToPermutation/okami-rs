// Physically based shading (Cook-Torrance): a GGX microfacet highlight,
// Smith's shadowing (Schlick-GGX), Schlick's Fresnel, and the diffuse light
// metals don't have. `engine:functions/cook_torrance`.
//
// Scaled by pi, so a rough non-metal is about as bright as lambert under
// the same light: switching models keeps the exposure.

const PI: f32 = 3.14159265;

// GGX: how many microfacets face the half vector.
fn ggx(n_dot_h: f32, alpha2: f32) -> f32 {
    let denom = n_dot_h * n_dot_h * (alpha2 - 1.0) + 1.0;
    return alpha2 / (PI * denom * denom);
}

// Smith: how many of those one direction (the light's, the eye's) reaches.
fn smith(n_dot_x: f32, k: f32) -> f32 {
    return n_dot_x / (n_dot_x * (1.0 - k) + k);
}

// Schlick's Fresnel: f0 seen head-on, all of the light at a grazing angle.
fn fresnel(f0: vec3<f32>, cos_theta: f32) -> vec3<f32> {
    return f0 + (1.0 - f0) * pow(saturate(1.0 - cos_theta), 5.0);
}

fn cook_torrance(
    base_color: vec3<f32>,
    metallic: f32,        //= 0.0
    roughness: f32,       //= 0.5
    normal: vec3<f32>,    //= world_normal
    position: vec3<f32>,  //= world_position
    view: vec3<f32>,      //= view_dir
    occlusion: f32,       //= 1.0
) -> vec3<f32> {          //= color
    // Reflected head-on: 4% for non-metals, the base colour for metals.
    let f0 = mix(vec3<f32>(0.04), base_color, metallic);
    // A perfect mirror's highlight would be infinitely small and bright.
    let rough = max(roughness, 0.045);
    let alpha2 = pow(rough, 4.0);
    let k = (rough + 1.0) * (rough + 1.0) / 8.0;
    let n_dot_v = max(dot(normal, view), 0.0001);
    let g_view = smith(n_dot_v, k);
    // Metals diffuse nothing.
    let diffuse = base_color * (1.0 - metallic);

    var light = vec3<f32>(0.0);
    for (var i = 0u; i < okami_light_count(); i += 1u) {
        let item = okami_light(i);
        let l = okami_light_direction(item, position);
        let h = normalize(l + view);
        let n_dot_l = saturate(dot(normal, l));
        let n_dot_h = saturate(dot(normal, h));
        let v_dot_h = saturate(dot(view, h));

        let d = ggx(n_dot_h, alpha2);
        let g = smith(n_dot_l, k) * g_view;
        let f = fresnel(f0, v_dot_h);
        let spec = f * (d * g) / (4.0 * n_dot_l * n_dot_v + 0.0001);
        // What isn't reflected is diffused.
        let brdf = (1.0 - f) * diffuse + spec * PI;

        let radiance = item.color * item.intensity * okami_light_attenuation(item, position);
        light += brdf * radiance * n_dot_l;
    }

    // The scene's ambient light, from everywhere alike: the highlight's
    // share by the environment BRDF table (docs/design/ambient.md), the
    // rest diffused, all of it darkened by occlusion.
    let table = okami_env_brdf(n_dot_v, rough);
    let reflected = f0 * table.x + table.y;
    let from_ambient = okami_ambient() * occlusion * (diffuse * (1.0 - reflected) + reflected);
    return light + from_ambient;
}
