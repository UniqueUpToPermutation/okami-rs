// How particles start unless their `start` says otherwise: anywhere in a
// ball round the emitter, leaving in a cone about its up.
// `engine:particles/start`.
fn start(
    p: Particle,
    speed: vec2<f32>,  //= [1.0, 2.0]
    spread: f32,       //= 20.0
    radius: f32,       //= 0.0
) -> Particle {
    // `speed`: units a second, between the two. `spread`: degrees from up, 180
    // every way.
    var q = p;
    q.position = okami_ball(okami_random(p.seed, 1u), okami_random(p.seed, 2u), okami_random(p.seed, 3u)) * radius;
    q.velocity = okami_cone(spread, okami_random(p.seed, 4u), okami_random(p.seed, 5u))
        * mix(speed.x, speed.y, okami_random(p.seed, 6u));
    return q;
}
