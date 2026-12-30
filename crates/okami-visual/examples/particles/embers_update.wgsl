// Embers rising in swirling air, flickering as they burn out
// (embers.particles.toml).
fn embers_update(
    p: Particle,
    dt: f32,
    time: f32,
    heat: f32,
    swirls: f32,
) -> Particle {
    var q = p;
    let push = vec3<f32>(0.0, 0.8 * heat, 0.0) + swirls * okami_swirl(q.position * 4.0, time);
    q.velocity = (q.velocity + push * dt) * exp(-0.8 * dt);
    q.position += q.velocity * dt;

    let burnt = q.age / q.life;
    q.size = mix(0.09, 0.02, burnt);
    // Each at a pace of its own (0 to 7 are what the engine's `start` used).
    let flicker = 0.7 + 0.3 * sin(q.age * mix(10.0, 25.0, okami_random(q.seed, 8u)));
    q.color = mix(vec4<f32>(1.0, 0.7, 0.25, 1.0), vec4<f32>(1.0, 0.1, 0.0, 0.0), burnt);
    q.color.a *= flicker;
    return q;
}
