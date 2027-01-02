//! Feet that stay where they're put down (docs/design/third-person.md §5): a
//! tree with `[feet]` ([`PlayTrees`](crate::PlayTrees)) has each leg bent after its pose is worked
//! out, so that a foot that's down keeps its place in the world while the body goes on over it, and
//! stands on the ground that is there: steps, slopes.

use glam::{Mat4, Quat, Vec2, Vec3};
use okami_animation::tree::Feet as FeetNames;
use okami_ecs::Entity;
use okami_visual::okami_asset::{ClipBinding, PoseClip, Skeleton, Transform};

/// How many moments of a clip are looked at, to know when its feet are down.
const LOOKS: usize = 64;
/// As low as this over its lowest in a clip, a foot is down, as parts of the leg's length.
const LOW: f32 = 0.05;
/// What a clip that goes nowhere says of it, next to 1 of one that does.
const STILL: f32 = 0.1;
/// As far as a foot is held from where the clip has it, in legs; further, it's dragged along.
const FURTHEST: f32 = 0.4;
/// And turned from how the clip has it, in radians.
const MOST_TURNED: f32 = 0.9;
/// Ground this far above or below the character is for its feet to reach, in legs.
const REACH: f32 = 0.6;
/// How fast (a second) a foot let go goes back to its clip, one finds the ground, and the hips follow.
const LET_GO: f32 = 14.0;
const SETTLE: f32 = 20.0;
const HIPS: f32 = 12.0;
/// Standing, a foot this far from where the clip has it (in legs, and radians) steps there, for so
/// long (seconds), lifted so high (legs).
const TOO_FAR: f32 = 0.08;
const TOO_TURNED: f32 = 0.35;
const STEP: f32 = 0.25;
const LIFT: f32 = 0.08;
/// The hips go this much lower (in legs) for a foot to reach; further, its heel comes up.
const LOWER: f32 = 0.05;
/// Standing, they go lower, so that both feet are flat.
const LOWER_STILL: f32 = 0.25;
/// As near to straight as a leg gets to reach.
const STRAIGHT: f32 = 0.995;
/// How long holding takes to come and go, in seconds.
const FADE: f32 = 0.12;
/// How much shorter or longer than recorded steps are made at most, and what's too little to bother with:
/// how fast a clip goes isn't measured better.
const STRIDES: std::ops::RangeInclusive<f32> = 0.3..=1.6;
const NEAR: f32 = 0.15;
/// Ground steeper than this, feet don't lie flat on (the cosine).
const STEEPEST: f32 = 0.64;

/// The joints of a leg, from the hip down.
#[derive(Debug, Clone, Copy)]
struct Leg {
    thigh: usize,
    shin: usize,
    foot: usize,
    toe: usize,
}

impl Leg {
    /// Bends it in `pose` (its joints at `places` as it is), its hip moved by `raise`, for its ankle to
    /// get to `goal`; its sole turned by `about` from how it was.
    fn reach(&self, skeleton: &Skeleton, pose: &mut [Transform], places: &[Mat4], raise: Vec3, goal: Vec3, about: Quat) {
        let turned = |m: &Mat4| m.to_scale_rotation_translation().1;
        let [hip, knee, ankle] = [self.thigh, self.shin, self.foot].map(|j| places[j].w_axis.truncate() + raise);
        let ahead = places[self.toe].w_axis.truncate() + raise - ankle;
        let (bent, end) = bend(hip, knee, ankle, goal, ahead);
        let over = skeleton.parents[self.thigh].map_or(Quat::IDENTITY, |p| turned(&places[p]));
        let thigh = Quat::from_rotation_arc((knee - hip).normalize_or(Vec3::Y), (bent - hip).normalize_or(Vec3::Y)) * turned(&places[self.thigh]);
        let shin = Quat::from_rotation_arc((ankle - knee).normalize_or(Vec3::Y), (end - bent).normalize_or(Vec3::Y)) * turned(&places[self.shin]);
        let sole = about * turned(&places[self.foot]);
        pose[self.thigh].rotation = (over.inverse() * thigh).normalize();
        pose[self.shin].rotation = (thigh.inverse() * shin).normalize();
        pose[self.foot].rotation = (shin.inverse() * sole).normalize();
    }
}

/// Which joints a tree's feet are on a skeleton, and when each of its clips has them down.
pub(crate) struct Legs {
    hips: usize,
    each: [Leg; 2],
    length: f32,
    /// For each clip, a flag a moment and foot.
    down: Vec<Vec<[bool; 2]>>,
    /// Whether each goes somewhere.
    moves: Vec<bool>,
    /// For each clip, the way it goes, and how much longer its steps are made (less than 0: shorter)
    /// to cover the ground its tree says, as fast as it's played.
    longer: Vec<(Vec2, f32)>,
    /// How high an ankle and a toe are, standing.
    low: [f32; 2],
}

/// How much each foot is down, in a blend of clips. Each says so as much as it shows, but one that
/// stands still little next to one that walks: both its feet are down all the time.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Down {
    feet: [f32; 2],
    says: f32,
    /// The way it goes, and how much longer its steps are to be.
    way: Vec2,
    longer: f32,
}

impl Down {
    pub fn blend(&mut self, over: Down, share: f32) {
        for (foot, over) in self.feet.iter_mut().zip(over.feet) {
            *foot += (over - *foot) * share;
        }
        self.says += (over.says - self.says) * share;
        self.way += (over.way - self.way) * share;
        self.longer += (over.longer - self.longer) * share;
    }

    /// Standing: nothing that goes anywhere shows much.
    fn still(&self) -> bool {
        self.says < 2.0 * STILL
    }

    /// Which are down.
    pub fn feet(&self) -> [bool; 2] {
        self.feet.map(|foot| foot > 0.5 * self.says)
    }
}

impl Legs {
    /// `None`: the skeleton hasn't such legs. `clips`: each with the way it moves, if it does, and how fast it's played.
    pub fn new<'a>(
        names: &FeetNames,
        skeleton: &Skeleton,
        joint: impl Fn(&String) -> Option<usize>,
        clips: impl Iterator<Item = (&'a PoseClip, &'a ClipBinding, Option<Vec2>, f32)>,
    ) -> Option<Self> {
        let leg = |side: usize| {
            let (foot, toe) = (joint(&names.joints[side])?, joint(&names.toes[side])?);
            let shin = skeleton.parents[foot]?;
            let thigh = skeleton.parents[shin]?;
            Some((Leg { thigh, shin, foot, toe }, skeleton.parents[thigh]?))
        };
        let ((left, hips), (right, other)) = (leg(0)?, leg(1)?);
        if hips != other {
            log::warn!("an animation tree's feet `{}` and `{}` don't hang from the same hips", names.joints[0], names.joints[1]);
            return None;
        }
        let mut places = Vec::new();
        skeleton.model_space(&skeleton.rest_pose, &mut places);
        let at = |joint: usize| places[joint].w_axis.truncate();
        let length = at(left.thigh).distance(at(left.shin)) + at(left.shin).distance(at(left.foot));
        if length <= 1e-4 || !length.is_finite() {
            return None;
        }
        let each = [left, right];
        let low = [at(left.foot).y, at(left.toe).y];
        let (mut down, mut goes, mut longer) = (Vec::new(), Vec::new(), Vec::new());
        for (clip, binding, moves, speed) in clips {
            // (Played backwards, its feet go the other way.)
            let recorded_way = moves.map(|moves| moves * speed.signum());
            let (flags, recorded) = when_down(clip, binding, recorded_way, skeleton, &each, length);
            let by = moves.zip(recorded).map_or(0.0, |(moves, recorded)| {
                let by = (moves.length() / (recorded * speed.abs())).clamp(*STRIDES.start(), *STRIDES.end()) - 1.0;
                if by.abs() < NEAR { 0.0 } else { by }
            });
            down.push(flags);
            goes.push(moves.is_some());
            longer.push((moves.unwrap_or_default().normalize_or_zero(), by));
        }
        Some(Self { hips, each, length, down, moves: goes, longer, low })
    }

    /// Whether each foot is down in `clip` at `part` (0 to 1) of it.
    pub fn down(&self, clip: usize, part: f32) -> Down {
        let at = ((part.clamp(0.0, 1.0) * LOOKS as f32) as usize).min(LOOKS - 1);
        let says = if self.moves[clip] { 1.0 } else { STILL };
        let (way, longer) = self.longer[clip];
        Down { feet: self.down[clip][at].map(|down| if down { says } else { 0.0 }), says, way, longer }
    }

    /// Makes the steps of `pose` as long as `says`: each foot nearer to under its hip, or further from it,
    /// along the way it goes, as high and turned as it was.
    pub fn stride(&self, skeleton: &Skeleton, pose: &mut [Transform], places: &mut Vec<Mat4>, says: Down) {
        // (What stands still has no steps to make longer.)
        let by = says.longer / says.says.max(STILL);
        let way = Vec3::new(-says.way.x, 0.0, says.way.y).normalize_or_zero();
        if by.abs() < 1e-3 || way == Vec3::ZERO {
            return;
        }
        skeleton.model_space(pose, places);
        for leg in &self.each {
            let [hip, ankle] = [leg.thigh, leg.foot].map(|j| places[j].w_axis.truncate());
            let goal = ankle + way * (ankle - hip).dot(way) * by;
            leg.reach(skeleton, pose, places, Vec3::ZERO, goal, Quat::IDENTITY);
        }
    }

    /// The joints of both feet.
    pub fn feet(&self) -> [usize; 2] {
        self.each.map(|leg| leg.foot)
    }
}

/// When each foot is down in `clip`: while it's low and, in one that goes somewhere, goes back under the body. And how fast
/// the ground goes by under them then, m/s as recorded.
fn when_down(clip: &PoseClip, binding: &ClipBinding, moves: Option<Vec2>, skeleton: &Skeleton, legs: &[Leg; 2], length: f32) -> (Vec<[bool; 2]>, Option<f32>) {
    let (mut pose, mut places) = (Vec::new(), Vec::new());
    // (By the foot's middle, and its lower end: heel or toe.)
    let looks: Vec<[(Vec3, f32, f32); 2]> = (0..LOOKS).map(|look| {
        clip.pose((look as f32 + 0.5) / LOOKS as f32 * clip.length, skeleton, binding, &mut pose);
        skeleton.model_space(&pose, &mut places);
        legs.map(|leg| {
            let [foot, toe] = [leg.foot, leg.toe].map(|j| places[j].w_axis.truncate());
            (toe, foot.y, toe.y)
        })
    }).collect();
    let way = moves.map(|m| Vec3::new(-m.x, 0.0, m.y).normalize_or_zero());
    let lowest = [0, 1].map(|side| looks.iter().fold((f32::INFINITY, f32::INFINITY), |low, l| (low.0.min(l[side].1), low.1.min(l[side].2))));
    // (From the look before to the one after.)
    let went = |i: usize, side: usize| looks[(i + 1) % LOOKS][side].0 - looks[(i + LOOKS - 1) % LOOKS][side].0;
    let down: Vec<[bool; 2]> = (0..LOOKS).map(|i| [0, 1].map(|side| {
        let (_, heel, toe) = looks[i][side];
        let low = (heel - lowest[side].0).min(toe - lowest[side].1) < LOW * length;
        low && way.is_none_or(|way| went(i, side).dot(way) < 0.0)
    })).collect();
    let speed = way.and_then(|way| {
        let took = 2.0 * clip.length / LOOKS as f32;
        let all = (0..LOOKS).flat_map(|i| [(i, 0), (i, 1)]).filter(|&(i, side)| down[i][side]);
        let mut all: Vec<f32> = all.map(|(i, side)| -went(i, side).dot(way) / took).collect();
        all.sort_by(f32::total_cmp);
        all.get(all.len() / 2).copied().filter(|speed| *speed > 0.05)
    });
    (down, speed)
}

/// Where a character's feet are held: what [`stand`] goes on from.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct Feet {
    /// 0: the pose as it is, 1: held.
    hold: f32,
    /// How far the hips are moved up.
    hips: f32,
    each: [Foot; 2],
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Foot {
    /// Where it was put down.
    held: Option<Held>,
    /// How far from where the clip has it, level, and turned (to its left).
    aside: Vec3,
    turned: f32,
    /// The ground under it, over the character's own height.
    height: f32,
    normal: Vec3,
    /// `aside` as it was put down.
    began: Vec3,
    /// How far from where the clip has it it's put down next, as the model sees it: ahead by half of
    /// how far it fell behind the last time, so that it's as far off at both ends of its stand.
    lead: Vec3,
    /// What's left (1 to 0) of a step to where the clip has it, standing.
    step: f32,
}

impl Default for Foot {
    fn default() -> Self {
        Self { held: None, aside: Vec3::ZERO, turned: 0.0, height: 0.0, normal: Vec3::Y, began: Vec3::ZERO, lead: Vec3::ZERO, step: 0.0 }
    }
}

/// In the space of what it's on, which may move.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Held {
    on: Option<Entity>,
    at: Vec3,
    facing: Vec3,
}

/// What's under a foot, in the world.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Ground {
    pub on: Entity,
    pub height: f32,
    pub normal: Vec3,
}

/// The world, to a character's feet.
pub(crate) trait Footing {
    /// The ground nearest under `from`, at most `reach` below.
    fn under(&self, from: Vec3, reach: f32) -> Option<Ground>;
    /// Where what's stood on is now.
    fn place_of(&self, on: Entity) -> Option<Mat4>;
}

/// The angle about the vertical from `a` to `b`, to the left.
fn turn(a: Vec3, b: Vec3) -> f32 {
    (a.z * b.x - a.x * b.z).atan2(a.x * b.x + a.z * b.z)
}

/// Bend the legs of `pose`, so that its feet stay where they're put down.
/// `says`: which are down, in the clips. `dt` 0 (or no `was`): at once.
#[allow(clippy::too_many_arguments)]
pub(crate) fn stand(
    legs: &Legs,
    skeleton: &Skeleton,
    pose: &mut [Transform],
    places: &mut Vec<Mat4>,
    place: Mat4,
    was: Option<Feet>,
    (says, holds): (Down, bool),
    dt: f32,
    world: &impl Footing,
) -> Feet {
    let at_once = was.is_none() || dt <= 0.0;
    let mut now = was.unwrap_or_default();
    let goal = if holds { 1.0 } else { 0.0 };
    now.hold = if at_once { goal } else { now.hold + (goal - now.hold).clamp(-dt / FADE, dt / FADE) };
    let to_model = place.inverse();
    if now.hold <= 0.0 || !to_model.is_finite() {
        return Feet::default();
    }
    let down = says.feet();
    // How much of the way to go in this step, at `rate` a second.
    let share = |rate: f32| if at_once { 1.0 } else { 1.0 - (-rate * dt).exp() };
    skeleton.model_space(pose, places);
    let scale = place.y_axis.truncate().length();
    let length = legs.length * scale;
    let base = place.w_axis.y;
    let point = |joint: usize| place.transform_point3(places[joint].w_axis.truncate());
    let turned = |m: &Mat4| m.to_scale_rotation_translation().1;

    // It stopped in the middle of a stride: one foot after the other steps to where it's to stand.
    if says.still() && holds && down == [true; 2] && now.each.iter().all(|f| f.step <= 0.0) {
        let off = |f: &Foot| (f.aside.length() / (TOO_FAR * length)).max(f.turned.abs() / TOO_TURNED);
        let side = usize::from(off(&now.each[1]) > off(&now.each[0]));
        if off(&now.each[side]) > 1.0 {
            now.each[side].step = 1.0;
        }
    }

    // Where each foot stands, in the world.
    for (side, leg) in legs.each.iter().enumerate() {
        let foot = &mut now.each[side];
        let toe = point(leg.toe);
        let facing = (toe - point(leg.foot)).with_y(0.0).normalize_or(Vec3::Z);
        // Put down, and not on its way: it stays.
        let stays = holds && down[side] && foot.step <= 0.0;
        let back = if foot.step > 0.0 {
            let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
            let was = smooth(foot.step);
            foot.step = (foot.step - dt / STEP).max(0.0);
            smooth(foot.step) / was.max(1e-6)
        } else {
            1.0 - share(LET_GO)
        };
        let held = foot.held.filter(|_| stays);
        let on = held.and_then(|held| held.on.map(|on| world.place_of(on)));
        match (held, on) {
            (Some(held), None | Some(Some(_))) => {
                let on = on.flatten().unwrap_or(Mat4::IDENTITY);
                let at = on.transform_point3(held.at);
                foot.aside = (at - toe).with_y(0.0).clamp_length_max(FURTHEST * length);
                foot.turned = turn(facing, on.transform_vector3(held.facing)).clamp(-MOST_TURNED, MOST_TURNED);
                foot.height = at.y - base;
            }
            _ => {
                if says.still() {
                    foot.lead = Vec3::ZERO;
                } else if foot.held.is_some() {
                    foot.lead = to_model.transform_vector3(-0.5 * (foot.aside - foot.began));
                }
                let lead = place.transform_vector3(foot.lead).with_y(0.0);
                foot.aside = lead + (foot.aside - lead) * back;
                foot.turned *= back;
            }
        }
        let stands = toe + foot.aside;
        let ground = world.under(stands.with_y(base + REACH * length), 2.0 * REACH * length);
        let (height, normal) = ground.map_or((0.0, Vec3::Y), |g| (g.height - base, if g.normal.y > STEEPEST { g.normal } else { Vec3::Y }));
        foot.height += (height - foot.height) * share(SETTLE);
        foot.normal = foot.normal.lerp(normal, share(SETTLE)).normalize_or(Vec3::Y);
        if held.is_none() {
            foot.began = foot.aside;
        }
        foot.held = stays.then(|| {
            let on = ground.and_then(|g| Some((g.on, world.place_of(g.on)?.inverse()))).filter(|(_, to)| to.is_finite());
            let to = on.map_or(Mat4::IDENTITY, |(_, to)| to);
            let facing = Quat::from_rotation_y(foot.turned) * facing;
            Held { on: on.map(|(on, _)| on), at: to.transform_point3(stands.with_y(base + foot.height)), facing: to.transform_vector3(facing) }
        });
    }

    // Where its ankles go, each sole turned with the ground, about the toes.
    let mut goals = [0, 1].map(|side| {
        let (leg, foot) = (&legs.each[side], &now.each[side]);
        let about = Quat::IDENTITY.slerp(Quat::from_rotation_arc(Vec3::Y, foot.normal) * Quat::from_rotation_y(foot.turned), now.hold);
        let (ankle, toe) = (point(leg.foot), point(leg.toe));
        // (Blended, a pose may have it in the ground.)
        let low = (legs.low[0] - places[leg.foot].w_axis.y).max(legs.low[1] - places[leg.toe].w_axis.y).max(0.0) * scale;
        let lift = LIFT * length * (foot.step * std::f32::consts::PI).sin();
        (toe + (foot.aside + Vec3::Y * (foot.height + low + lift)) * now.hold + about * (ankle - toe), about)
    });

    // The hips are as high over the feet that are down as the clip has them, or a little lower for both to reach.
    let stood = || (0..2).filter(|&side| down[side]);
    if stood().next().is_some() {
        let mean = stood().map(|side| now.each[side].height).sum::<f32>() / stood().count() as f32;
        let most = stood().map(|side| {
            let to = goals[side].0 - point(legs.each[side].thigh);
            let reach = STRAIGHT * length;
            to.y + (reach * reach - to.with_y(0.0).length_squared()).max(0.0).sqrt()
        });
        let lower = if says.still() { LOWER_STILL } else { LOWER };
        let to = most.fold(mean, f32::min).max(mean - lower * length).clamp(-REACH * length, REACH * length);
        now.hips += (to - now.hips) * share(HIPS);
    }
    // A foot that's still too far goes up on its toes.
    for (leg, (goal, about)) in legs.each.iter().zip(&mut goals) {
        let hip = point(leg.thigh) + Vec3::Y * now.hips * now.hold;
        let sole = *about * (point(leg.toe) - point(leg.foot));
        let up = heel_up(hip, *goal, sole, STRAIGHT * length);
        *goal += sole - up * sole;
        *about = up * *about;
    }
    let raise = to_model.transform_vector3(Vec3::Y * now.hips * now.hold);
    let above = skeleton.parents[legs.hips].map_or(Mat4::IDENTITY, |p| places[p]);

    for (leg, (goal, about)) in legs.each.iter().zip(goals) {
        let goal = to_model.transform_point3(goal);
        let to_place = turned(&place);
        let about = to_place.inverse() * about * to_place;
        leg.reach(skeleton, pose, places, raise, goal, about);
    }
    pose[legs.hips].translation += above.inverse().transform_vector3(raise);
    now
}

/// How a foot turns about its toes for its ankle, at `ankle`, to be within `reach` of `hip`; `sole`:
/// from the ankle to the toes.
fn heel_up(hip: Vec3, ankle: Vec3, sole: Vec3, reach: f32) -> Quat {
    /// At most this much of the way to pointing at the hip.
    const MOST: f32 = 0.8;
    if ankle.distance(hip) <= reach || sole.length() < 1e-4 {
        return Quat::IDENTITY;
    }
    let toe = ankle + sole;
    let full = Quat::from_rotation_arc((-sole).normalize(), (hip - toe).normalize_or((-sole).normalize()));
    let turn = |share: f32| Quat::IDENTITY.slerp(full, share);
    let (mut short, mut enough) = (0.0, MOST);
    for _ in 0..8 {
        let half = 0.5 * (short + enough);
        if (toe - turn(half) * sole).distance(hip) > reach { short = half } else { enough = half }
    }
    turn(enough)
}

/// Where the knee and the ankle go for the ankle to get to `goal`, or as near as the leg is long. The
/// knee keeps to the side it bends to; a straight leg's goes the way `ahead`.
fn bend(hip: Vec3, knee: Vec3, ankle: Vec3, goal: Vec3, ahead: Vec3) -> (Vec3, Vec3) {
    let (upper, lower) = (hip.distance(knee), knee.distance(ankle));
    let (was, to) = (ankle - hip, goal - hip);
    let way = to.normalize_or(was.normalize_or(Vec3::NEG_Y));
    let far = to.length().clamp((upper - lower).abs() + 1e-4, ((upper + lower) * 0.9998).max((upper - lower).abs() + 2e-4));
    let line = was.normalize_or(Vec3::NEG_Y);
    let side = (knee - hip).reject_from_normalized(line);
    let side = if side.length() > 1e-3 * upper { side } else { ahead };
    let side = (Quat::from_rotation_arc(line, way) * side).reject_from_normalized(way).normalize_or(way.any_orthonormal_vector());
    let along = (upper * upper - lower * lower + far * far) / (2.0 * far);
    let out = (upper * upper - along * along).max(0.0).sqrt();
    (hip + way * along + side * out, hip + way * far)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Level ground to the left of x = 0 (the model's left is +X), a step `high` to the right, leaning by `normal`.
    struct Step(f32, Vec3);
    impl Footing for Step {
        fn under(&self, from: Vec3, reach: f32) -> Option<Ground> {
            let height = if from.x < 0.0 { self.0 } else { 0.0 };
            (from.y >= height && from.y - height <= reach).then_some(Ground { on: Entity::from_bits(1), height, normal: self.1 })
        }
        fn place_of(&self, _: Entity) -> Option<Mat4> {
            Some(Mat4::IDENTITY)
        }
    }

    fn person() -> (Skeleton, Legs) {
        let joint = |x, y, z| Transform { translation: Vec3::new(x, y, z), ..Default::default() };
        let leg = |x| [joint(x, 0.0, 0.0), joint(0.0, -0.45, 0.15), joint(0.0, -0.45, -0.15), joint(0.0, -0.1, 0.15)];
        let skeleton = Skeleton {
            parents: vec![None, Some(0), Some(1), Some(2), Some(3), Some(0), Some(5), Some(6), Some(7)],
            rest_pose: [vec![joint(0.0, 0.93, 0.0)], leg(0.1).to_vec(), leg(-0.1).to_vec()].concat(),
            names: ["hips", "tl", "sl", "fl", "bl", "tr", "sr", "fr", "br"].map(String::from).to_vec(),
            ..Default::default()
        };
        let names = FeetNames { joints: ["fl", "fr"].map(String::from), toes: ["bl", "br"].map(String::from), when: Vec::new() };
        let legs = Legs::new(&names, &skeleton, |n| skeleton.names.iter().position(|s| s == n), std::iter::empty()).unwrap();
        (skeleton, legs)
    }

    fn step(at: &Mat4, was: Option<Feet>, feet: [bool; 2], world: &Step) -> (Feet, [Vec3; 2]) {
        let (skeleton, legs) = person();
        let (mut pose, mut places) = (skeleton.rest_pose.clone(), Vec::new());
        let down = Down { feet: feet.map(|f| if f { 1.0 } else { 0.0 }), says: 1.0, ..Default::default() };
        let feet = stand(&legs, &skeleton, &mut pose, &mut places, *at, was, (down, true), 1.0 / 60.0, world);
        skeleton.model_space(&pose, &mut places);
        (feet, [4, 8].map(|toe| (*at * places[toe]).w_axis.truncate()))
    }

    #[test]
    fn a_foot_put_down_stays_while_the_body_goes_on_and_turns() {
        let flat = Step(0.0, Vec3::Y);
        let (mut feet, then) = step(&Mat4::IDENTITY, None, [true, false], &flat);
        let mut toes = then;
        for i in 1..=10 {
            let at = Mat4::from_rotation_translation(Quat::from_rotation_y(0.03 * i as f32), Vec3::Z * 0.02 * i as f32);
            let next = step(&at, Some(feet), [true, false], &flat);
            (feet, toes) = next;
        }
        assert!(toes[0].distance(then[0]) < 1e-3, "{} {}", toes[0], then[0]);
        assert!(toes[1].distance(then[1]) > 0.15, "the other goes along");
        // Let go, it's soon ahead of where the clip has it, by half of how far it fell behind.
        let at = Mat4::from_translation(Vec3::Z * 0.2);
        for _ in 0..40 {
            (feet, toes) = step(&at, Some(feet), [false, false], &flat);
        }
        assert!((toes[0].z - then[0].z - 0.3).abs() < 2e-2, "{}", toes[0]);
    }

    #[test]
    fn standing_its_feet_step_to_where_they_belong_one_by_one() {
        let flat = Step(0.0, Vec3::Y);
        let (mut feet, then) = step(&Mat4::IDENTITY, None, [true, true], &flat);
        let at = Mat4::from_translation(Vec3::Z * 0.2);
        (feet, _) = step(&at, Some(feet), [true, true], &flat);
        let (skeleton, legs) = person();
        let (mut places, mut toes, mut lifted) = (Vec::new(), then, [0.0f32; 2]);
        for _ in 0..60 {
            let mut pose = skeleton.rest_pose.clone();
            let still = Down { feet: [STILL; 2], says: STILL, ..Default::default() };
            feet = stand(&legs, &skeleton, &mut pose, &mut places, at, Some(feet), (still, true), 1.0 / 60.0, &flat);
            skeleton.model_space(&pose, &mut places);
            toes = [4, 8].map(|toe| (at * places[toe]).w_axis.truncate());
            assert!(feet.each.iter().filter(|f| f.step > 0.0).count() <= 1);
            lifted = [0, 1].map(|side| lifted[side].max(toes[side].y - then[side].y));
        }
        for side in 0..2 {
            assert!((toes[side].z - then[side].z - 0.2).abs() < 1e-3 && lifted[side] > 0.05, "{} {lifted:?}", toes[side]);
        }
    }

    #[test]
    fn on_a_step_each_foot_is_on_its_own_ground() {
        let (_, toes) = step(&Mat4::from_translation(Vec3::Y * 0.2), None, [true, true], &Step(0.2, Vec3::Y));
        // (The toes are at 0 to the model's feet's height.)
        let (_, flat) = step(&Mat4::IDENTITY, None, [true, true], &Step(0.0, Vec3::Y));
        assert!((toes[0].y - flat[0].y).abs() < 1e-3, "{}", toes[0]);
        assert!((toes[1].y - flat[1].y - 0.2).abs() < 1e-3, "{}", toes[1]);
    }

    #[test]
    fn steps_made_shorter_keep_each_foot_as_high_and_level() {
        let (skeleton, legs) = person();
        let (mut pose, mut places) = (skeleton.rest_pose.clone(), Vec::new());
        pose[1].rotation = Quat::from_rotation_x(-0.5); // the left one ahead
        pose[5].rotation = Quat::from_rotation_x(0.4);
        let feet = |pose: &[Transform], places: &mut Vec<Mat4>| {
            skeleton.model_space(pose, places);
            [[3, 1], [7, 5]].map(|[ankle, hip]| (places[ankle].w_axis - places[hip].w_axis).truncate())
        };
        let before = feet(&pose, &mut places);
        // Half stands still, which has no steps: the other half's alone are shortened.
        let mut says = Down { feet: [1.0, 0.0], says: 1.0, way: Vec2::Y, longer: -0.3 };
        says.blend(Down::default(), 0.5);
        legs.stride(&skeleton, &mut pose, &mut places, says);
        let after = feet(&pose, &mut places);
        for side in 0..2 {
            let wanted = before[side] * Vec3::new(1.0, 1.0, 0.7);
            assert!(before[side].z.abs() > 0.2 && after[side].distance(wanted) < 1e-3, "{} → {}", before[side], after[side]);
        }
    }

    #[test]
    fn a_foot_too_far_goes_up_on_its_toes() {
        let (hip, ankle, sole) = (Vec3::Y, Vec3::new(0.0, 0.1, -0.5), Vec3::new(0.0, -0.1, 0.15));
        let up = heel_up(hip, ankle, sole, 0.95);
        let raised = ankle + sole - up * sole;
        assert!(raised.distance(hip) < 0.951 && raised.y > ankle.y, "{raised}");
        assert_eq!(heel_up(hip, ankle, sole, 1.2), Quat::IDENTITY);
    }

    #[test]
    fn a_leg_bends_to_its_goal_or_reaches_as_far_as_it_can() {
        let (hip, knee, ankle) = (Vec3::Y, Vec3::new(0.0, 0.5, 0.1), Vec3::ZERO);
        let goal = Vec3::new(0.1, 0.3, 0.1);
        let (bent, end) = bend(hip, knee, ankle, goal, Vec3::Z);
        assert!(end.distance(goal) < 1e-5 && bent.z > goal.z / 2.0, "knee ahead: {bent}");
        assert!((bent.distance(hip) - knee.distance(hip)).abs() < 1e-5 && (bent.distance(end) - knee.distance(ankle)).abs() < 1e-5);
        let (_, end) = bend(hip, knee, ankle, Vec3::NEG_Y * 5.0, Vec3::Z);
        assert!(end.y > -0.1 && end.is_finite());
        assert!(bend(hip, hip, hip, hip, Vec3::ZERO).0.is_finite());
    }
}
