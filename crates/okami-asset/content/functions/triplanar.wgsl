// A texture on a mesh without UVs: sampled along each world axis and
// blended by how much the surface faces it. `engine:functions/triplanar`.
fn triplanar(
    texture: texture_2d<f32>,
    scale: f32,           //= 1.0
    sharpness: f32,       //= 4.0
    position: vec3<f32>,  //= world_position
    normal: vec3<f32>,    //= world_normal
) -> vec4<f32> {          //= color
    // How much each axis counts. Higher sharpness: narrower blends.
    let facing = pow(abs(normal), vec3<f32>(sharpness));
    // Together they make 1.
    let weights = facing / (facing.x + facing.y + facing.z);
    // `scale`: repeats per world unit.
    let p = position * scale;
    let along_x = okami_sample(texture, p.zy);
    let along_y = okami_sample(texture, p.xz);
    let along_z = okami_sample(texture, p.xy);
    return along_x * weights.x + along_y * weights.y + along_z * weights.z;
}
