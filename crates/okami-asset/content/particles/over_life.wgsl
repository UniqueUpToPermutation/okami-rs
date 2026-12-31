// As the engine's `update`, but size and colour are tracks, keyed over each
// particle's life in the effect's inspector.
// `engine:particles/over_life`.
fn over_life(
    p: Particle,
    dt: f32,
    time: f32,
    gravity: vec3<f32>,     //= [0.0, 0.0, 0.0]
    drag: f32,              //= 0.0
    turbulence: f32,        //= 0.0
    turbulence_scale: f32,  //= 1.0
    size: TrackF32,         //= [{ time = 0.0, value = 0.2 }, { time = 1.0, value = 0.0 }]
    color: TrackVec4,       //= [{ time = 0.0, value = [1.0, 1.0, 1.0, 1.0] }, { time = 1.0, value = [1.0, 1.0, 1.0, 0.0] }]
) -> Particle {
    var q = p;
    q.velocity += (gravity + turbulence * okami_swirl(q.position * turbulence_scale, time)) * dt;
    q.velocity *= exp(-drag * dt);
    q.position += q.velocity * dt;
    let t = okami_life(p);
    q.size = okami_track_f32(size, t);
    q.color = okami_track_vec4(color, t);
    return q;
}
