// Particles along a way keyed in the Timeline (path.particles.toml), from
// where they were born.
fn along_path(
    p: Particle,
    dt: f32,
    way: TrackVec3,
    size: TrackF32,
    tint: TrackVec4,  //= [0.2, 0.9, 0.7, 1.0]
) -> Particle {
    var q = p;
    let life = okami_life(p);
    // The way gone since the last frame.
    let before = clamp((p.age - dt) / p.life, 0.0, 1.0);
    q.position += okami_track_vec3(way, life) - okami_track_vec3(way, before);
    q.size = okami_track_f32(size, life);
    q.color = okami_track_vec4(tint, life);
    return q;
}
