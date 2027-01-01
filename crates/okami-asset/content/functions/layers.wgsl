// A terrain's painted ground (docs/design/terrain-brushes.md): the material's
// `[[layers]]`, as much of each as is painted there; where nothing is, the
// first. `engine:functions/layers`, in materials of the domain `terrain`.

struct Layers {
    color: vec3<f32>,
    normal: vec3<f32>,      // in the world, the layers' normal maps on it
    roughness: f32,
    occlusion: f32,
};

fn layers(
    contrast: f32,        //= 4.0
    normal: vec3<f32>,    //= world_normal
    uv: vec2<f32>,        //= uv
) -> Layers {
    // `contrast`: how sharply the higher of two layers that meet (the blue
    // of their `surface`) shows through the other; 0: they just fade.
    let ground = okami_ground(uv, normal, contrast);
    return Layers(ground.color, ground.normal, ground.roughness, ground.occlusion);
}
