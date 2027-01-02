//! Point and edge brushes, and the trees over mesh data, in a real sim
//! (docs/design/data-and-brushes.md §3).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use okami_block::Workstream;
use okami_ecs::{Ecs, Entity, Name, Parent, Prefab, PrefabInstance};
use okami_geometry::{BRUSH, CsgOp, EdgeTopology, FaceBvh, MeshRef, PointBvh, Points, PrimitiveShape, Ray};
use okami_sim::{
    Csg, SimParallel, SimSettings,
    brush::{BrushMade, BrushOverride, BrushTypes, EdgeBrushes, ElementChange, ID, MadeEntity, MadeKey, Output, PointBrushes, ROTATION, SCALE},
};
use okami_visual::{
    TextureCollection, Transform,
    glam::{self, Vec2, Vec3},
    okami_asset::{ContentPort, Heightmap, Material, Registry, import::LoadContext},
    terrain::Terrain,
};

/// What ran, in order: `p1 Created`, `e0 Touched`.
type Ran = Arc<Mutex<Vec<String>>>;

#[derive(Default, serde::Deserialize)]
#[serde(deny_unknown_fields, default)]
struct Post {
    lift: f32,
}

#[derive(Default, serde::Deserialize)]
struct Nothing {}

fn types(ran: &Ran) -> BrushTypes {
    let mut types = BrushTypes::default();
    let log = |ran: &Ran, what: String| ran.lock().unwrap().push(what);
    let r = ran.clone();
    types.points.add::<Post>("post", 1, move |p, point| {
        log(&r, format!("p{} {:?} {:?}", point.index, point.change, point.neighbours.iter().map(|n| n.index).collect::<Vec<_>>()));
        Output::Replace(vec![MadeEntity::new("post").with(Transform::from_translation(point.position + Vec3::Y * p.lift))])
    });
    let r = ran.clone();
    types.points.add::<Nothing>("alone", 0, move |_, point| {
        assert!(point.neighbours.is_empty());
        log(&r, format!("alone{} {:?}", point.index, point.change));
        // Made once, then left where the game has it.
        if point.change == ElementChange::Created { Output::Replace(vec![MadeEntity::new("alone").with(Transform::default())]) } else { Output::Keep }
    });
    let r = ran.clone();
    types.edges.add::<Nothing>("rail", 1, move |_, edge| {
        let near: Vec<_> = edge.neighbours.iter().map(|n| (n.index, n.at)).collect();
        log(&r, format!("e{} {:?} {near:?}", edge.index, edge.change));
        Output::Replace(vec![MadeEntity::new("rail").with(Transform::from_translation(edge.middle()))])
    });
    types
}

struct Game {
    ecs: Ecs,
    ws: Workstream,
    ran: Ran,
}

impl Game {
    fn new(fill: impl FnOnce(&mut okami_ecs::World)) -> Self {
        let (ecs, ran) = (Ecs::new(), Ran::default());
        fill(&mut ecs.world_mut());
        let settings = SimSettings { deltas: 1000, fixed_dt: Some(0.1), ..SimSettings::default() };
        let sim = SimParallel::default().with_voxels(types(&ran));
        let ws = okami_sim::workstream_with_parallel(&settings, &ecs, sim).unwrap();
        Self { ecs, ws, ran }
    }

    /// What ran in the next steps.
    fn step(&mut self) -> Vec<String> {
        self.ws.step();
        self.ws.step();
        std::mem::take(&mut *self.ran.lock().unwrap())
    }

    /// What's made on `on`: each key's entity and where it is.
    fn made(&self, on: Entity) -> BTreeMap<String, (Entity, Vec3)> {
        let world = self.ecs.world();
        let made = world.entities().filter_map(|e| Some((e, world.get::<BrushMade>(e)?)));
        made.filter(|(e, m)| m.grid == on && world.get::<Parent>(*e).unwrap().get() == on)
            .filter_map(|(e, m)| {
                let key = match m.key {
                    MadeKey::Point { point } => format!("p{point}"),
                    MadeKey::PointId { id } => format!("i{id}"),
                    MadeKey::Edge { edge } => format!("e{edge}"),
                    _ => return None,
                };
                Some((key, (e, world.get::<Transform>(e)?.translation)))
            })
            .collect()
    }
}

fn points_set(text: &str) -> PointBrushes {
    toml::from_str(text).unwrap()
}

fn edges_set(text: &str) -> EdgeBrushes {
    toml::from_str(text).unwrap()
}

/// A chain of five points, 0–1–2–3–4, two apart along x.
fn chain(first: Vec3) -> Points {
    Points::new((0..5).map(|i| if i == 0 { first } else { Vec3::X * 2.0 * i as f32 }).collect::<Vec<_>>())
}

#[test]
fn a_change_runs_the_brushes_on_it_and_on_what_is_joined_to_it() {
    let mut fence = None;
    let mut g = Game::new(|world| {
        let e = world.spawn();
        world.insert(e, Transform::default());
        world.insert(e, chain(Vec3::ZERO));
        world.insert(e, EdgeTopology::from_pairs(&[[0, 1], [1, 2], [2, 3], [3, 4]]));
        world.insert(e, points_set("brush = 1\npalette.1 = { type = \"post\", lift = 1.0 }\npalette.2 = { type = \"alone\" }"));
        world.insert(e, edges_set("brush = 1\npalette.1 = { type = \"rail\" }"));
        fence = Some(e);
    });
    let fence = fence.unwrap();
    assert_eq!(g.step().len(), 9);
    let first = g.made(fence);
    assert_eq!(first.len(), 9);
    assert_eq!((first["p1"].1, first["e1"].1), (Vec3::new(2.0, 1.0, 0.0), Vec3::X * 3.0));
    assert!(g.step().is_empty(), "nothing changed");

    // The first point moves: it and the one joined to it; its edge and the next.
    g.ecs.world_mut().insert(fence, chain(Vec3::Z));
    let mut ran = g.step();
    ran.sort();
    assert_eq!(ran, ["e0 Changed [(1, 1)]", "e1 Touched [(0, 0), (2, 1)]", "p0 Changed [1]", "p1 Touched [0, 2]"]);
    let second = g.made(fence);
    assert_eq!(second["p0"].1, Vec3::new(0.0, 1.0, 1.0));
    for far in ["p2", "p3", "p4", "e2", "e3"] {
        assert_eq!(second[far], first[far], "{far}");
    }

    // Another brush, which looks at itself alone; its neighbours hear of it.
    let numbered = |first: Vec3, brush: [u32; 5]| {
        let mut points = chain(first);
        points.channels.set(BRUSH, brush.to_vec());
        points
    };
    g.ecs.world_mut().insert(fence, numbered(Vec3::Z, [0, 0, 0, 0, 2]));
    let mut ran = g.step();
    ran.sort();
    assert_eq!(ran, ["alone4 Created", "p3 Touched [2, 4]"]);
    let kept = g.made(fence)["p4"].0;
    g.ecs.world_mut().insert(kept, Transform::from_translation(Vec3::Y * 9.0));
    let mut points = numbered(Vec3::Z, [0, 0, 0, 0, 2]);
    points.positions = (0..5).map(|i| if i == 4 { Vec3::NEG_X } else { points.positions[i] }).collect();
    g.ecs.world_mut().insert(fence, points);
    assert!(g.step().contains(&"alone4 Changed".to_owned()));
    assert_eq!(g.made(fence)["p4"], (kept, Vec3::Y * 9.0), "it kept it, where the game moved it");

    // An edge taken out: its ends have others beside them now.
    g.ecs.world_mut().insert(fence, EdgeTopology::from_pairs(&[[0, 1], [1, 2], [2, 3]]));
    let ran = g.step();
    assert!(ran.contains(&"p3 Changed [2]".to_owned()) && ran.contains(&"e2 Touched [(1, 0)]".to_owned()), "{ran:?}");
    assert!(!g.made(fence).contains_key("e3"));

    // A set gone takes what it made, and no other's; the points gone, the rest.
    g.ecs.world_mut().remove::<PointBrushes>(fence);
    g.step();
    assert_eq!(g.made(fence).into_keys().collect::<Vec<_>>(), ["e0", "e1", "e2"]);
    g.ecs.world_mut().remove::<Points>(fence);
    g.step();
    assert!(g.made(fence).is_empty());
}

#[test]
fn bad_sets_and_meshes_make_nothing_and_stop_nothing() {
    let mut on = None;
    let mut g = Game::new(|world| {
        let e = world.spawn();
        let mut points = Points::new(vec![Vec3::ZERO; 4]);
        points.channels.set(BRUSH, vec![1u32, 2, 3, 9]);
        world.insert(e, points);
        // An edge to a point there isn't, one from a point to itself.
        world.insert(e, EdgeTopology::from_pairs(&[[0, 7], [1, 1], [0, 1]]));
        world.insert(e, points_set("palette.1 = { type = \"post\", lit = 1 }\npalette.2 = { type = \"nobody\" }\npalette.3 = { type = \"post\" }"));
        world.insert(e, edges_set("brush = 1\npalette.1 = { type = \"rail\" }"));
        on = Some(e);
    });
    g.step();
    assert_eq!(g.made(on.unwrap()).into_keys().collect::<Vec<_>>(), ["e1", "e2", "p2"]);
    assert!(toml::from_str::<PointBrushes>("palette.0 = { type = \"post\" }").is_err());
    assert!(toml::from_str::<EdgeBrushes>("palette.1 = { lift = 1 }").is_err());
}

#[test]
fn on_a_csg_object_they_run_on_what_its_pieces_make() {
    let (mut room, mut cutter) = (None, None);
    let mut g = Game::new(|world| {
        let object = world.spawn();
        world.insert(object, Transform::default());
        world.insert(object, Csg::default());
        world.insert(object, points_set("palette.1 = { type = \"post\" }"));
        world.insert(object, edges_set("palette.1 = { type = \"rail\" }"));
        for (at, op, brush) in [(Vec3::ZERO, CsgOp::Union, true), (Vec3::splat(1.0), CsgOp::Subtract, false)] {
            let piece = world.spawn();
            world.insert(piece, Parent::new(object));
            world.insert(piece, Transform::from_translation(at));
            world.insert(piece, Csg::piece(op));
            let mut mesh = PrimitiveShape::Box { size: Vec3::splat(2.0) }.to_mesh().data().unwrap();
            if brush {
                // The corners -x-y-z and +x+y+z (cut off), and the edges at each.
                mesh.points.channels.set(BRUSH, (0..8).map(|i| u32::from(i == 0 || i == 7)).collect::<Vec<u32>>());
                let at = |edge| mesh.edges.ends(edge).unwrap();
                let numbers: Vec<u32> = (0..12).map(|e| u32::from(at(e).contains(&0) || at(e).contains(&7))).collect();
                mesh.edges.channels.set(BRUSH, numbers);
            } else {
                cutter = Some(piece);
            }
            world.insert(piece, mesh.points);
            world.insert(piece, mesh.edges);
            world.insert(piece, mesh.faces);
        }
        room = Some(object);
    });
    let (room, cutter) = (room.unwrap(), cutter.unwrap());
    // In the very step it's combined.
    g.ws.step();
    let places = |g: &Game| {
        let mut places: Vec<(char, [f32; 3])> = g.made(room).iter().map(|(key, (_, at))| (key.chars().next().unwrap(), at.to_array())).collect();
        places.sort_by(|a, b| a.partial_cmp(b).unwrap());
        places
    };
    // One corner's left, and each edge of the cut one's to where the cutter begins.
    let whole = [('e', [-1.0, -1.0, 0.0]), ('e', [-1.0, 0.0, -1.0]), ('e', [0.0, -1.0, -1.0])];
    let cut = [('e', [-0.5, 1.0, 1.0]), ('e', [1.0, -0.5, 1.0]), ('e', [1.0, 1.0, -0.5])];
    let mut want: Vec<_> = whole.into_iter().chain(cut).chain([('p', [-1.0; 3])]).collect();
    want.sort_by(|a, b| a.partial_cmp(b).unwrap());
    assert_eq!(places(&g), want);
    g.step();
    assert_eq!(places(&g), want, "and there once it's in the world");

    // The cutter away: the corner is back, with its brush.
    g.ecs.world_mut().insert(cutter, Transform::from_translation(Vec3::X * 9.0));
    g.step();
    assert!(places(&g).contains(&('p', [1.0; 3])));
    // No object any more: its mesh goes, and what was on it.
    g.ecs.world_mut().remove::<Csg>(room);
    g.step();
    assert!(g.made(room).is_empty());
}

#[test]
fn trees_are_kept_for_what_asks_for_one() {
    let mut cube = None;
    let mesh = |size: f32| PrimitiveShape::Box { size: Vec3::splat(size) }.to_mesh().data().unwrap();
    let mut g = Game::new(|world| {
        for asks in [true, false] {
            let e = world.spawn();
            let mesh = mesh(2.0);
            world.insert(e, mesh.points);
            world.insert(e, mesh.edges);
            world.insert(e, mesh.faces);
            if asks {
                world.insert(e, PointBvh::default());
                world.insert(e, FaceBvh::default());
                cube = Some(e);
            }
        }
    });
    let cube = cube.unwrap();
    let down = Ray::new(Vec3::Y * 10.0, Vec3::NEG_Y);
    let seen = |g: &Game| {
        let world = g.ecs.world();
        let (points, faces) = (world.get::<PointBvh>(cube).unwrap(), world.get::<FaceBvh>(cube).unwrap());
        (points.nearest(Vec3::splat(1.1), 0.5).map(|(point, _)| point), faces.raycast(down, 100.0).map(|hit| hit.t))
    };
    g.step();
    assert_eq!(seen(&g), (Some(7), Some(9.0)));
    let bigger = mesh(4.0);
    MeshRef::new(&bigger.points, &bigger.edges, &bigger.faces).unwrap();
    g.ecs.world_mut().insert(cube, bigger.points);
    g.step();
    assert_eq!(seen(&g), (None, Some(8.0)));
    g.ecs.world_mut().remove::<Points>(cube);
    g.step();
    assert_eq!(seen(&g), (None, None));
    let world = g.ecs.world();
    assert_eq!(world.entities().filter(|&e| world.get::<PointBvh>(e).is_some() || world.get::<FaceBvh>(e).is_some()).count(), 1);
}

/// `positions` with the lasting numbers `ids`, all of brush 1.
fn numbered(positions: &[Vec3], ids: &[u32]) -> Points {
    let mut points = Points::new(positions.to_vec());
    assert!(points.channels.set(ID, ids.to_vec()) && points.channels.set(BRUSH, vec![1u32; ids.len()]));
    points
}

#[test]
fn points_with_lasting_numbers_keep_what_they_made() {
    let mut on = None;
    let at = |x: f32| Vec3::X * x;
    let mut g = Game::new(|world| {
        let e = world.spawn();
        world.insert(e, Transform::default());
        world.insert(e, numbered(&[at(0.0), at(1.0), at(2.0)], &[4, 7, 9]));
        world.insert(e, points_set("palette.1 = { type = \"post\" }"));
        on = Some(e);
    });
    let on = on.unwrap();
    assert_eq!(g.step().len(), 3);
    let first = g.made(on);
    assert_eq!(first.keys().collect::<Vec<_>>(), ["i4", "i7", "i9"]);
    // One in the middle is gone: nothing else runs, or is made anew.
    g.ecs.world_mut().insert(on, numbered(&[at(0.0), at(2.0)], &[4, 9]));
    assert!(g.step().is_empty());
    let second = g.made(on);
    assert_eq!((second.len(), second["i4"], second["i9"]), (2, first["i4"], first["i9"]));
    // In another order, one moved, one new: those two.
    g.ecs.world_mut().insert(on, numbered(&[at(5.0), at(0.0), at(3.0)], &[9, 4, 10]));
    let mut ran = g.step();
    ran.sort();
    assert_eq!(ran, ["p0 Changed []", "p2 Created []"]);
    // Two of one number, or 0: by their places, and nothing breaks.
    g.ecs.world_mut().insert(on, numbered(&[at(0.0), at(1.0), at(2.0)], &[4, 4, 0]));
    g.step();
    assert_eq!(g.made(on).keys().collect::<Vec<_>>(), ["i4", "p1", "p2"]);
}

/// Trees stand on the ground, go with it when it's sculpted (the same
/// entities, as changed since), and one overridden keeps what's its own.
#[test]
fn prefabs_at_points_on_a_terrain_follow_the_ground() {
    let registry = Registry::new();
    let heights = registry.load(&ContentPort::from_fn(|_| {}), "slope.heightmap.png");
    let material = registry.load::<Material>(&ContentPort::made_in_code(|_| {}), "ground.material.toml");
    let cx = LoadContext::new(registry);
    cx.set_port(ContentPort::<Prefab>::made_in_code(|_| {}));
    let set = "brush = 1\npalette.1 = { type = \"prefab\", prefab = \"trees/oak.prefab.toml\" }\npalette.2 = { type = \"prefab\", prefab = \"rock.prefab.toml\", lean = true }";
    let set: PointBrushes = cx.enter(|| toml::from_str(set)).unwrap();
    let mut points = numbered(&[Vec3::ZERO, Vec3::new(4.0, 0.5, 0.0), Vec3::new(-4.0, 0.0, 0.0)], &[1, 2, 3]);
    points.channels.set(BRUSH, vec![0u32, 1, 2]);
    points.channels.set(ROTATION, vec![Vec3::Y * 90.0; 3]);
    points.channels.set(SCALE, vec![Vec3::ONE, Vec3::splat(2.0), Vec3::ONE]);
    let mut on = None;
    let mut g = Game::new(|world| {
        let land = world.spawn();
        world.insert(land, Transform::default());
        // Over 16 × 8 metres, 4 high.
        world.insert(land, Terrain::new(material, Vec2::new(16.0, 8.0), 4.0));
        world.insert(land, TextureCollection::of_heights(heights.clone()));
        world.insert(land, points.clone());
        world.insert(land, set);
        // The second's own: one thing more, and where it is the brush's.
        let own = world.spawn();
        world.insert(own, Parent::new(land));
        world.insert(own, toml::from_str::<BrushOverride>("point = 2\nname = \"oak\"").unwrap());
        world.insert(own, Name::new("mine"));
        on = Some((land, own));
    });
    let (land, own) = on.unwrap();
    g.step();
    assert!(g.made(land).is_empty(), "the ground hasn't come");
    // Rising along x, from 0 to 1.
    assert!(heights.fulfil(Heightmap::from_fn(33, 17, |at| at.x).unwrap()));
    g.step();
    let first = g.made(land);
    assert_eq!(first.len(), 3);
    assert_eq!(first["i2"].0, own);
    for (key, height) in [("i1", 2.0), ("i2", 3.5), ("i3", 1.0)] {
        assert!((first[key].1.y - height).abs() < 1e-3, "{key}: {}", first[key].1);
    }
    let (oak, rock) = (first["i1"].0, first["i3"].0);
    {
        let mut world = g.ecs.world_mut();
        let up = |e| world.get::<Transform>(e).unwrap().rotation * Vec3::Y;
        assert!(up(oak).distance(Vec3::Y) < 1e-4 && up(rock).distance(Vec3::new(-1.0, 4.0, 0.0).normalize()) < 1e-3, "{}", up(rock));
        assert_eq!(world.get::<Transform>(own).unwrap().scale, Vec3::splat(2.0));
        assert!(world.get::<PrefabInstance>(oak).is_some_and(|p| p.prefab.path() == "trees/oak.prefab.toml"));
        // (Changed since.)
        world.insert(oak, Name::new("the old oak"));
        assert!(world.get_mut::<TextureCollection>(land).unwrap().edit_heights(glam::UVec2::ZERO, glam::UVec2::new(33, 17), |_, _| 0));
    }
    g.step();
    let second = g.made(land);
    for (key, height) in [("i1", 0.0), ("i2", 0.5), ("i3", 0.0)] {
        assert_eq!(second[key].0, first[key].0, "the same entity");
        assert!((second[key].1.y - height).abs() < 1e-3, "{key}: {}", second[key].1);
    }
    let world = g.ecs.world();
    assert_eq!(world.get::<Name>(oak).unwrap().as_str(), "the old oak");
    assert!((world.get::<Transform>(rock).unwrap().rotation * Vec3::Y).distance(Vec3::Y) < 1e-4);
}

/// Many points are made over several steps, the nearest the camera first;
/// what's edited, gone back to or taken away meanwhile comes out as if all
/// had been made at once.
#[test]
fn many_are_made_over_several_steps_nearest_the_camera_first() {
    const MANY: u32 = 5000;
    let at = |i: u32| Vec3::X * i as f32;
    let all = |ids: std::ops::Range<u32>| numbered(&ids.clone().map(at).collect::<Vec<_>>(), &ids.map(|i| i + 1).collect::<Vec<_>>());
    let set = || points_set("palette.1 = { type = \"post\" }\npalette.2 = { type = \"post\", lift = 1.0 }");
    let wood = |points: Points| {
        let mut on = None;
        let g = Game::new(|world| {
            let eye = world.spawn();
            world.insert(eye, Transform::from_translation(at(MANY)));
            world.insert(eye, okami_visual::Camera::default());
            let e = world.spawn();
            world.insert(e, Transform::default());
            // (A snapshot leaves what's local alone.)
            world.insert(e, okami_ecs::Server { predicted: true });
            world.insert(e, points);
            world.insert(e, set());
            on = Some(e);
        });
        (g, on.unwrap())
    };
    let (mut g, on) = wood(all(0..MANY));
    let part = {
        g.step();
        g.made(on)
    };
    assert!(okami_sim::brush::is_making(&g.ecs.world()));
    assert!(part.len() > 1000 && part.len() < MANY as usize, "{}", part.len());
    // The nearest to the camera, at the far end.
    let nearest = MANY - part.len() as u32;
    assert!(part.keys().all(|key| key[1..].parse::<u32>().unwrap() > nearest), "{nearest}");

    let (snapshot, came) = (g.ecs.world_mut().snapshot(), part.len());
    // Meanwhile one that's there and one that isn't yet are raised, and the last of all goes.
    let mut edited = all(0..MANY - 1);
    let mut brushes = vec![1u32; MANY as usize - 1];
    (brushes[0], brushes[MANY as usize - 2]) = (2, 2);
    edited.channels.set(BRUSH, brushes);
    g.ecs.world_mut().insert(on, edited.clone());
    (0..10).for_each(|_| drop(g.step()));
    let whole = g.made(on);
    assert_eq!(whole.len(), MANY as usize - 1);
    assert_eq!((whole["i1"].1.y, whole["i2"].1.y, whole["i4999"].1.y), (1.0, 0.0, 1.0));
    assert!(part.iter().filter(|(key, _)| !["i4999", "i5000"].contains(&key.as_str())).all(|(key, made)| whole[key] == *made), "made once");
    assert!(g.step().is_empty(), "nothing is left");
    assert!(!okami_sim::brush::is_making(&g.ecs.world()));

    // Gone back to, it goes on from there.
    g.ecs.world_mut().load_snapshot(&snapshot);
    assert_eq!(g.made(on).len(), came);
    (0..10).for_each(|_| drop(g.step()));
    assert_eq!(g.made(on).len(), MANY as usize);

    // Taken away half made: nothing comes after.
    let (mut g, on) = wood(all(0..MANY));
    g.step();
    g.ecs.world_mut().remove::<PointBrushes>(on);
    (0..3).for_each(|_| drop(g.step()));
    assert!(g.made(on).is_empty() && !okami_sim::brush::is_making(&g.ecs.world()));
}

/// A client goes back a few steps each tick and steps them again, ahead of its host: what it predicts
/// goes back too. Each tick still makes one step's more, and all come.
#[test]
fn steps_stepped_again_make_no_more() {
    const MANY: u32 = 9000;
    let mut on = None;
    let mut g = Game::new(|world| {
        let e = world.spawn();
        world.insert(e, Transform::default());
        world.insert(e, okami_ecs::Server { predicted: true });
        world.insert(e, numbered(&(0..MANY).map(|i| Vec3::X * i as f32).collect::<Vec<_>>(), &(1..=MANY).collect::<Vec<_>>()));
        world.insert(e, points_set("palette.1 = { type = \"post\" }"));
        on = Some(e);
    });
    let on = on.unwrap();
    let mut kept = std::collections::VecDeque::new();
    for _ in 0..3 {
        kept.push_back(g.ecs.world().snapshot());
        g.ws.step();
    }
    let mut before = g.made(on).len();
    g.ran.lock().unwrap().clear();
    for tick in 0..12 {
        g.ecs.world_mut().load_snapshot(&kept[1]);
        kept.truncate(2);
        for again in [true, true, false] {
            g.ws.step();
            assert_eq!(g.ecs.world().is_again(), again);
            kept.push_back(g.ecs.world().snapshot());
        }
        kept.pop_back();
        kept.pop_front();
        let (ran, now) = (std::mem::take(&mut *g.ran.lock().unwrap()).len(), g.made(on).len());
        assert!(ran <= 2000 && now <= before.max(2000) + 2000, "tick {tick}: {ran} made, {before} to {now}");
        before = now;
    }
    assert_eq!(before, MANY as usize);
}
