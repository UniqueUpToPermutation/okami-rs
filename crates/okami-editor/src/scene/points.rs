//! What's placed on a terrain (docs/design/terrain-brushes.md §6), as the
//! scene has it: its `Points`, each with a lasting number, and the
//! overrides of what those made.

use glam::{EulerRot, Quat, Vec2, Vec3};
use okami_geometry::{Channels, ChannelValue, Points};
use okami_sim::brush::{Ground, ID, ROTATION, SCALE};
use okami_visual::{Transform, glam};
use toml::Value;

use super::{Change, SceneId, SceneModel, tools::tidy};

const POINTS: &str = "Points";

/// `entity`'s points, as the scene has them.
fn read(scene: &SceneModel, entity: SceneId) -> Option<Points> {
    Value::Table(scene.get(entity).ok()?.component(POINTS)?.clone()).try_into().ok()
}

fn set(entity: SceneId, points: &Points) -> Option<Change> {
    let Ok(Value::Table(mut value)) = Value::try_from(points) else { return None };
    value.iter_mut().for_each(|(key, value)| tidy(value, key == "positions"));
    Some(Change::Set { entity, component: POINTS.into(), value, at: None })
}

/// The point an entity of the scene's overrides what it made, and the entity it's on.
pub fn overridden(scene: &SceneModel, id: SceneId) -> Option<(SceneId, u32)> {
    let entity = scene.entities.get(&id)?;
    let point = entity.component("BrushOverride")?.get("point")?.as_integer()?;
    Some((entity.parent?, u32::try_from(point).ok()?))
}

/// The numbers of `entity`'s points that overrides name.
pub fn overrides(scene: &SceneModel, entity: SceneId) -> impl Iterator<Item = (SceneId, u32)> + '_ {
    let named = scene.entities.keys().filter_map(move |&id| Some((id, overridden(scene, id)?)));
    named.filter(move |&(_, (on, _))| on == entity).map(|(id, (_, point))| (id, point))
}

/// The overrides of points `entity` hasn't (`points`: what it has now): gone with them.
pub fn orphans(scene: &SceneModel, entity: SceneId, points: &Points) -> Vec<Change> {
    let before = read(scene, entity);
    let before = before.as_ref().and_then(|points| points.channels.get::<u32>(ID)).unwrap_or_default();
    let now = points.channels.get::<u32>(ID).unwrap_or_default();
    let gone = overrides(scene, entity).filter(|(_, point)| before.contains(point) && !now.contains(point));
    gone.map(|(id, _)| Change::Despawn(id)).collect()
}

/// `points` without those `gone` says (by place).
pub fn without(points: &Points, gone: impl Fn(u32) -> bool) -> Points {
    let kept: Vec<(u32, u32)> = (0..points.positions.len() as u32).filter(|&i| !gone(i)).map(|i| (0, i)).collect();
    Points {
        positions: kept.iter().map(|&(_, i)| points.positions[i as usize]).collect(),
        channels: Channels::gathered(&[&points.channels], &kept),
    }
}

/// `entity`'s point `number` taken away, with the overrides of what it made.
pub(super) fn remove(scene: &SceneModel, entity: SceneId, number: u32) -> Result<Vec<Change>, String> {
    let points = read(scene, entity).ok_or("it has no Points")?;
    let ids = points.channels.get::<u32>(ID).unwrap_or_default();
    let at = ids.iter().position(|&id| id == number).ok_or_else(|| format!("there's no point {number}"))?;
    let left = without(&points, |i| i as usize == at);
    Ok(orphans(scene, entity, &left).into_iter().chain(set(entity, &left)).collect())
}

fn put<T: ChannelValue>(channels: &mut Channels, name: &str, usual: T, at: usize, value: T) {
    let mut values = channels.get::<T>(name).map_or_else(|| vec![usual; channels.items()], <[T]>::to_vec);
    values[at] = value;
    channels.set(name, values);
}

/// To three places: a millimetre.
pub fn round(v: Vec3) -> Vec3 {
    (v * 1000.0).round() / 1000.0
}

/// What `entity`'s point `number` made is now at `to`: so the point is.
/// `ground`: what the points are on; `lean`: what it makes is tilted with it.
pub fn moved(scene: &SceneModel, entity: SceneId, number: u32, to: &Transform, ground: Option<&Ground>, lean: bool) -> Option<Change> {
    let mut points = read(scene, entity)?;
    let at = points.channels.get::<u32>(ID)?.iter().position(|&id| id == number)?;
    let over = Vec2::new(to.translation.x, to.translation.z);
    let mut positions = points.positions.to_vec();
    positions[at] = round(to.translation - Vec3::Y * ground.map_or(0.0, |ground| ground.height(over)));
    points.positions = positions.into();
    let tilt = ground.filter(|_| lean).map_or(Quat::IDENTITY, |ground| Quat::from_rotation_arc(Vec3::Y, ground.normal(over)));
    let (x, y, z) = (tilt.inverse() * to.rotation).to_euler(EulerRot::XYZ);
    put(&mut points.channels, ROTATION, Vec3::ZERO, at, round(Vec3::new(x, y, z).map(f32::to_degrees)));
    put(&mut points.channels, SCALE, Vec3::ONE, at, round(to.scale));
    set(entity, &points)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{Authored, NewEntity};

    fn scene() -> SceneModel {
        let table = |text: &str| text.parse::<toml::Table>().unwrap();
        let points = table("positions = [[1, 0, 2], [3, 0, 4]]\nbrush = [1, 1]\nchannels.id = { type = \"u32\", values = [4, 9] }");
        let entity = |parent, components| Change::Spawn(NewEntity { id: None, entity: Authored { name: None, parent, components }, before: None });
        let mut scene = SceneModel::default();
        scene.apply(&[entity(None, vec![("Points".into(), points)])]).unwrap();
        let land = *scene.entities.keys().next().unwrap();
        scene.apply(&[entity(Some(land), vec![("BrushOverride".into(), table("point = 9\nname = \"oak\""))])]).unwrap();
        scene
    }

    #[test]
    fn a_point_is_moved_by_what_it_made_and_taken_away_with_its_override() {
        let mut scene = scene();
        let before = scene.clone();
        let land = scene.order[0];
        let to = Transform { translation: Vec3::new(5.0, 0.5, 6.0), rotation: Quat::from_rotation_y(0.5), scale: Vec3::splat(2.0) };
        let change = moved(&scene, land, 9, &to, None, false).unwrap();
        scene.apply(&[change]).unwrap();
        let points = read(&scene, land).unwrap();
        assert_eq!(*points.positions, [Vec3::new(1.0, 0.0, 2.0), Vec3::new(5.0, 0.5, 6.0)]);
        assert_eq!(points.channels.get::<Vec3>(SCALE).unwrap(), [Vec3::ONE, Vec3::splat(2.0)]);
        assert!((points.channels.get::<Vec3>(ROTATION).unwrap()[1].y - 28.648).abs() < 1e-3);

        let mut scene = before.clone();
        let undo = scene.apply(&[Change::RemovePoint { entity: land, point: 9 }]).unwrap();
        assert_eq!((scene.entities.len(), read(&scene, land).unwrap().positions.len()), (1, 1));
        scene.apply(&undo).unwrap();
        assert!(SceneDiff::between(&before, &scene) == SceneDiff::default());
        assert!(scene.apply(&[Change::RemovePoint { entity: land, point: 5 }]).is_err());
    }

    use crate::scene::SceneDiff;
}
