// How particles go on unless their `update` says otherwise: pulled, pushed
// by swirling air, slowed; their size and colour from birth to death.
// `engine:particles/update`.
fn update(
    p: Particle,
    dt: f32,
    time: f32,
    gravity: vec3<f32>,     //= [0.0, 0.0, 0.0]
    drag: f32,              //= 0.0
    turbulence: f32,        //= 0.0
    turbulence_scale: f32,  //= 1.0
    size: vec2<f32>,        //= [0.2, 0.0]
    color: vec4<f32>,       //= [1.0, 1.0, 1.0, 1.0]
    end_color: vec4<f32>,   //= [1.0, 1.0, 1.0, 0.0]
) -> Particle {
    // `gravity`: units a second squared. `drag`: 1, about two thirds of the
    // speed lost a second. `turbulence_scale`: 2, swirls half as big.
    var q = p;
    q.velocity += (gravity + turbulence * okami_swirl(q.position * turbulence_scale, time)) * dt;
    q.velocity *= exp(-drag * dt);
    q.position += q.velocity * dt;
    let t = min(p.age / p.life, 1.0);
    q.size = mix(size.x, size.y, t);
    q.color = mix(color, end_color, t);
    return q;
}
