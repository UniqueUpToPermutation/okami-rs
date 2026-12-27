//! Navigation: places joined to each other, and the shortest way between two of them (A*).
//!
//! A graph is **entities**: one with a [`NavGraph`], its places ([`NavNode`]) under it, and what joins them
//! ([`NavEdge`]). What a game knows of a place or an edge (whose it is, whether it's shut) is a component of its
//! own on that entity. The [`NavKeeper`] works out a [`NavIndex`] from them, which is what's searched: by
//! behaviours' `find_path` node, or [`NavIndex::find_path`]. What each
//! edge costs now, or that it can't be taken, the game's rules can say ([`NavCosts`]).

use std::{
    cmp::{Ordering, Reverse},
    collections::{BinaryHeap, HashMap, HashSet},
};

use glam::{Mat4, Vec3};
use okami_block::{Block, In, Io, Out, Ports};
use okami_behaviour::NavAlgorithm;
use okami_ecs::{Changed, Component, Despawn, Disabled, Entity, Parent, Query, Store};
use okami_visual::Transform;
use serde::{Deserialize, Serialize};

use crate::{BehaviourEnum, BlockContext};

/// A navigation graph: the entities right under it with a [`NavNode`] are its places. They move, turn and scale
/// with it.
///
/// It can be changed while the game runs, like any entities: spawn a node or an edge, move a node's
/// [`Transform`], despawn either (an edge goes with its node). `find_path` knows a step later.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NavGraph {}

impl Component for NavGraph {}

/// A place in the [`NavGraph`] it's right under, where its [`Transform`] puts it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NavNode {}

impl Component for NavNode {}

/// Two nodes of a graph joined, both ways. It's best put under the graph, to go with it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct NavEdge {
    pub a: Entity,
    pub b: Entity,
    /// What going along it costs; `None`: its length.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<f32>,
}

impl Component for NavEdge {
    fn map_entities(&mut self, map: &mut dyn FnMut(Entity) -> Entity) {
        self.a = map(self.a);
        self.b = map(self.b);
    }
}

/// Who a way is looked for ([`NavCosts`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NavSearch {
    /// Who would go it.
    pub mover: Entity,
}

/// One step of a way: along `edge`, `from` a node `to` the next.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NavStep {
    pub edge: Entity,
    pub from: Entity,
    pub to: Entity,
    /// What the edge itself costs ([`NavEdge::cost`], or its length).
    pub cost: f32,
}

/// What a search asks of each step it could take: what it costs. Infinity: it can't be taken (as with a cost that
/// can't be, below 0 or NaN).
pub type StepCost<'a> = Box<dyn FnMut(&NavStep) -> f32 + 'a>;

/// The game's rules for what going somewhere costs: an enum whose variants `find_path`'s `costs` takes
/// ([`Game::nav_costs`](crate::Game::nav_costs)).
///
/// ```
/// use okami_ecs::Component;
/// use okami_sim::{BehaviourEnum, BlockContext, NavCosts, NavSearch, StepCost};
///
/// /// On an edge: a door, shut to all who haven't its key.
/// #[derive(Clone)]
/// struct Locked;
/// impl Component for Locked {}
/// #[derive(Clone)]
/// struct Key;
/// impl Component for Key {}
///
/// #[derive(Clone, Copy, BehaviourEnum)]
/// enum Walking {
///     /// Through doors that aren't locked, or with a key.
///     Unlocked,
///     /// Climbing costs three times as much.
///     Tired,
/// }
///
/// impl NavCosts for Walking {
///     fn begin<'a>(self, cx: &BlockContext<'a>, search: &NavSearch) -> StepCost<'a> {
///         let cx = *cx;
///         match self {
///             Walking::Unlocked => {
///                 let key = cx.get::<Key>(search.mover).is_some();
///                 Box::new(move |step| {
///                     if key || cx.get::<Locked>(step.edge).is_none() { step.cost } else { f32::INFINITY }
///                 })
///             }
///             Walking::Tired => {
///                 let height = move |node| cx.world(node).map_or(0.0, |at| at.w_axis.y);
///                 Box::new(move |step| if height(step.to) > height(step.from) { step.cost * 3.0 } else { step.cost })
///             }
///         }
///     }
/// }
/// ```
///
/// Costs lower than the edges' own can mislead [`NavAlgorithm::AStar`]: search by [`NavAlgorithm::Dijkstra`] then.
///
/// A rule only reads the world, and goes by nothing else: every program playing must come to the same.
pub trait NavCosts: BehaviourEnum + Send + Sync {
    /// Called once a search: what's asked of each step it could take. So what holds for the whole search is worked
    /// out once.
    fn begin<'a>(self, cx: &BlockContext<'a>, search: &NavSearch) -> StepCost<'a>;
}

/// One rule, whichever enum it's from.
pub(crate) type NavCostsFn = dyn for<'a> Fn(&BlockContext<'a>, &NavSearch) -> StepCost<'a> + Send + Sync;

/// A [`NavGraph`]'s nodes and edges as they're searched, on its entity. The [`NavKeeper`] works it out: nothing
/// else writes it, and it's neither saved nor sent.
///
/// Its nodes are in the order of their places, not of their entities, so equally good ways are chosen between
/// alike in every program.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct NavIndex {
    nodes: Vec<(Entity, Vec3)>,
    /// Each edge, and its nodes' places in `nodes`.
    edges: Vec<(Entity, u32, u32)>,
    /// Each node's neighbours.
    next: Vec<Vec<Next>>,
    /// The least any edge costs for each unit it crosses: how little a
    /// distance still to go can cost.
    least: f32,
}

impl Component for NavIndex {}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Next {
    node: u32,
    cost: f32,
    edge: Entity,
}

/// A way through a [`NavGraph`].
#[derive(Debug, Clone, PartialEq)]
pub struct NavPath {
    /// The nodes it goes by, in order, the first and the last included
    /// (their place in [`NavIndex::nodes`]).
    pub nodes: Vec<usize>,
    /// What its edges cost together: 0 if it starts where it ends.
    pub cost: f32,
}

impl NavIndex {
    /// From nodes, where they are in the graph's space, and edges. Left out: a node that's no place, an edge to a
    /// node that isn't among them or that costs less than 0.
    pub fn new(nodes: impl IntoIterator<Item = (Entity, Vec3)>, edges: impl IntoIterator<Item = (Entity, NavEdge)>) -> Self {
        let mut nodes: Vec<_> = nodes.into_iter().filter(|(_, at)| at.is_finite()).collect();
        nodes.sort_by(|(_, a), (_, b)| {
            a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y)).then(a.z.total_cmp(&b.z))
        });
        let place: HashMap<Entity, u32> = nodes.iter().enumerate().map(|(i, (e, _))| (*e, i as u32)).collect();
        let mut joined: Vec<(Entity, u32, u32, f32)> = Vec::new();
        for (edge, NavEdge { a, b, cost }) in edges {
            let (Some(&a), Some(&b)) = (place.get(&a), place.get(&b)) else { continue };
            let cost = cost.unwrap_or_else(|| nodes[a as usize].1.distance(nodes[b as usize].1));
            if cost.is_finite() && cost >= 0.0 {
                joined.push((edge, a.min(b), a.max(b), cost));
            }
        }
        joined.sort_by(|x, y| (x.1, x.2).cmp(&(y.1, y.2)).then(x.3.total_cmp(&y.3)));
        let mut next = vec![Vec::new(); nodes.len()];
        let mut least = f32::INFINITY;
        for &(edge, a, b, cost) in &joined {
            let length = nodes[a as usize].1.distance(nodes[b as usize].1);
            if length > 0.0 {
                least = least.min(cost / length);
            }
            next[a as usize].push(Next { node: b, cost, edge });
            next[b as usize].push(Next { node: a, cost, edge });
        }
        let edges = joined.into_iter().map(|(edge, a, b, _)| (edge, a, b)).collect();
        Self { nodes, edges, next, least: if least.is_finite() { least } else { 0.0 } }
    }

    /// Its nodes, and where they are in the graph's space.
    pub fn nodes(&self) -> &[(Entity, Vec3)] {
        &self.nodes
    }

    /// Its edges, each with the nodes it joins (their places in [`nodes`](Self::nodes)).
    pub fn edges(&self) -> &[(Entity, u32, u32)] {
        &self.edges
    }

    /// The node nearest `point`, a place in the world, with the graph's
    /// entity at `placed` (the first, if several are as near). `None` if it
    /// has no nodes. Looks at every node.
    pub fn nearest(&self, placed: Mat4, point: Vec3) -> Option<usize> {
        let away = |(_, node): &(Entity, Vec3)| placed.transform_point3(*node).distance_squared(point);
        let all = self.nodes.iter().map(away).enumerate().filter(|(_, d)| d.is_finite());
        all.min_by(|(_, a), (_, b)| a.total_cmp(b)).map(|(i, _)| i)
    }

    /// The cheapest way from the node nearest `from` to the one nearest
    /// `to` (places in the world, the graph's entity at `placed`), as [`path_between`](Self::path_between)
    /// finds it. `None` if there's none.
    pub fn find_path(
        &self,
        placed: Mat4,
        from: Vec3,
        to: Vec3,
        algorithm: NavAlgorithm,
        cost: impl FnMut(&NavStep) -> f32,
    ) -> Option<NavPath> {
        self.path_between(self.nearest(placed, from)?, self.nearest(placed, to)?, algorithm, cost)
    }

    /// The cheapest way from node `start` to node `end`, each step costing what `cost` says (`|step| step.cost`:
    /// the edges' own). One that costs infinity can't be taken, nor one whose cost can't be (below 0, NaN).
    ///
    /// Nodes are looked at in order of what reaching them cost and, by [`NavAlgorithm::AStar`], the least that
    /// could still be ahead: the straight distance to the end, at the graph's cheapest cost for each unit. While
    /// that never says too much, the first way to reach the end is the cheapest. It goes by the edges' own costs:
    /// if `cost` says less than they do, it may say too much, and the way found may not be the cheapest.
    /// [`NavAlgorithm::Dijkstra`] is right whatever `cost` says.
    pub fn path_between(
        &self,
        start: usize,
        end: usize,
        algorithm: NavAlgorithm,
        mut cost_of: impl FnMut(&NavStep) -> f32,
    ) -> Option<NavPath> {
        let goal = self.nodes.get(end)?.1;
        self.nodes.get(start)?;
        let least = match algorithm {
            // A hair less, so rounding never makes it too much.
            NavAlgorithm::AStar => self.least * 0.9999,
            NavAlgorithm::Dijkstra => 0.0,
        };
        let ahead = |node: usize| self.nodes[node].1.distance(goal) * least;
        // For each node, the cheapest found so far and from where.
        let mut reached: Vec<(f32, usize)> = vec![(f32::INFINITY, usize::MAX); self.nodes.len()];
        reached[start].0 = 0.0;
        let mut open = BinaryHeap::from([Reverse(Open { total: ahead(start), cost: 0.0, node: start })]);
        while let Some(Reverse(Open { cost, node, .. })) = open.pop() {
            if node == end {
                let mut nodes = vec![end];
                let mut at = end;
                while at != start {
                    at = reached[at].1;
                    nodes.push(at);
                }
                nodes.reverse();
                return Some(NavPath { nodes, cost });
            }
            if cost > reached[node].0 {
                continue; // a cheaper way here was found since
            }
            for next in &self.next[node] {
                let to = next.node as usize;
                if cost >= reached[to].0 {
                    continue; // no step costs less than nothing: this one can't help
                }
                let step_cost = cost_of(&NavStep { edge: next.edge, from: self.nodes[node].0, to: self.nodes[to].0, cost: next.cost });
                // (NaN isn't.)
                let can_be = step_cost >= 0.0;
                let cost = cost + step_cost;
                if can_be && cost < reached[to].0 {
                    reached[to] = (cost, node);
                    open.push(Reverse(Open { total: cost + ahead(to), cost, node: to }));
                }
            }
        }
        None
    }
}

/// A node to look at: ordered by its least possible total, then (so the
/// answer is always the same) the furthest along, then its place.
struct Open {
    total: f32,
    cost: f32,
    node: usize,
}

impl Ord for Open {
    fn cmp(&self, other: &Self) -> Ordering {
        self.total.total_cmp(&other.total).then(other.cost.total_cmp(&self.cost)).then(self.node.cmp(&other.node))
    }
}

impl PartialOrd for Open {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl PartialEq for Open {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Open {}

type NodeQuery = Query<(NavNode, Option<Transform>, Option<Parent>)>;
/// A graph's nodes and edges.
type Parts = (Vec<(Entity, Vec3)>, Vec<(Entity, NavEdge)>);

/// Keeps each [`NavGraph`]'s [`NavIndex`]: worked out again when its nodes or edges change. An edge whose node is
/// gone goes too.
#[derive(Ports, Default)]
pub struct NavKeeper {
    #[input]
    pub graphs_changed: In<Changed<NavGraph>>,
    #[input]
    pub nodes_changed: In<Changed<NavNode>>,
    #[input]
    pub edges_changed: In<Changed<NavEdge>>,
    #[input]
    pub moved: In<Changed<Transform>>,
    #[input]
    pub reparented: In<Changed<Parent>>,
    #[input]
    pub disabled: In<Changed<Disabled>>,
    #[input]
    pub graphs: In<Query<(NavGraph, Option<NavIndex>)>>,
    #[input]
    pub nodes: In<NodeQuery>,
    #[input]
    pub edges: In<Query<(NavEdge,)>>,
    #[output(initial = Store::derived())]
    pub indices: Out<Store<NavIndex>>,
    #[output(initial = Despawn::derived())]
    pub despawn: Out<Despawn>,
    /// The nodes there were: one that loses its place is known by this.
    #[state]
    known: HashSet<Entity>,
}

#[okami_block::block]
impl Block for NavKeeper {
    /// Graphs are drawn in the scene editor too (*Navigation*).
    fn in_editor(&self) -> bool {
        true
    }

    fn process(&mut self, io: &Io) {
        let nodes = io.read(self.nodes);
        let nodes = nodes.view();
        let is_node = |e: &Entity| self.known.contains(e) || nodes.get(*e).is_some();
        let (moved, reparented, graphs_changed) = (io.read(self.moved), io.read(self.reparented), io.read(self.graphs_changed));
        let changed = !graphs_changed.is_empty()
            || !io.read(self.nodes_changed).is_empty()
            || !io.read(self.edges_changed).is_empty()
            || !io.read(self.disabled).is_empty()
            || moved.set().iter().chain(moved.removed()).chain(reparented.set()).chain(reparented.removed()).any(is_node);
        if !changed {
            return;
        }

        let edges = io.read(self.edges);
        let edges = edges.view();
        let mut by_graph: HashMap<Entity, Parts> = HashMap::new();
        let mut graph_of = HashMap::new();
        for (node, (_, at, parent)) in nodes.iter() {
            let Some(parent) = parent else { continue };
            graph_of.insert(node, parent.get());
            by_graph.entry(parent.get()).or_default().0.push((node, at.map_or(Vec3::ZERO, |t| t.translation)));
        }
        let mut despawn = io.write(self.despawn);
        for (edge, (joins,)) in edges.iter() {
            if edges.world().is_some_and(|w| !w.contains(joins.a) || !w.contains(joins.b)) {
                despawn.despawn(edge);
            } else if let (Some(a), Some(b)) = (graph_of.get(&joins.a), graph_of.get(&joins.b))
                && a == b
            {
                by_graph.entry(*a).or_default().1.push((edge, *joins));
            }
        }
        let mut indices = io.write(self.indices);
        for &graph in graphs_changed.removed() {
            indices.remove(graph);
        }
        for (graph, (_, index)) in io.read(self.graphs).view().iter() {
            let (nodes, edges) = by_graph.remove(&graph).unwrap_or_default();
            let new = NavIndex::new(nodes, edges);
            if index != Some(&new) {
                indices.set(graph, new);
            }
        }
        self.known = graph_of.into_keys().collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use okami_ecs::World;

    /// Edges between nodes by their place in a list, each with a cost.
    type Joined<'a> = &'a [(usize, usize, Option<f32>)];

    /// A graph with entities of its own; its nodes too, as listed.
    fn graph(nodes: &[Vec3], edges: Joined<'_>) -> (NavIndex, Vec<Entity>, Vec<Entity>) {
        let mut world = World::new();
        let of: Vec<Entity> = nodes.iter().map(|_| world.spawn()).collect();
        let joining: Vec<Entity> = edges.iter().map(|_| world.spawn()).collect();
        let edges = edges.iter().zip(&joining).map(|(&(a, b, cost), e)| (*e, NavEdge { a: of[a], b: of[b], cost }));
        (NavIndex::new(of.iter().copied().zip(nodes.iter().copied()), edges), of, joining)
    }

    /// A square with a long way round: 0 ─ 1 ─ 2 along two sides, 0 ─ 3 ─ 2
    /// by a far corner; 4 alone.
    fn square() -> (NavIndex, Vec<Entity>, Vec<Entity>) {
        let nodes = [Vec3::ZERO, Vec3::X, Vec3::new(1.0, 0.0, 1.0), Vec3::new(0.0, 0.0, 9.0), Vec3::splat(50.0)];
        graph(&nodes, &[(0, 1, None), (1, 2, None), (0, 3, None), (3, 2, None)])
    }

    fn place(index: &NavIndex, node: Entity) -> usize {
        index.nodes().iter().position(|(e, _)| *e == node).unwrap()
    }

    /// The cheapest way between two nodes, as entities, and its cost.
    fn cheapest(
        index: &NavIndex,
        (from, to): (Entity, Entity),
        algorithm: NavAlgorithm,
        cost: impl FnMut(&NavStep) -> f32,
    ) -> Option<(Vec<Entity>, f32)> {
        let way = index.path_between(place(index, from), place(index, to), algorithm, cost)?;
        Some((way.nodes.iter().map(|&n| index.nodes()[n].0).collect(), way.cost))
    }

    /// The same by the edges' own costs, along those that are `open`: both algorithms find one as cheap.
    fn way(index: &NavIndex, from: Entity, to: Entity, open: impl Fn(&NavStep) -> bool) -> Option<(Vec<Entity>, f32)> {
        let cost = |step: &NavStep| if open(step) { step.cost } else { f32::INFINITY };
        let [a_star, dijkstra] =
            [NavAlgorithm::AStar, NavAlgorithm::Dijkstra].map(|by| cheapest(index, (from, to), by, cost));
        match (&a_star, &dijkstra) {
            (Some((_, a)), Some((_, b))) => assert!((a - b).abs() < 1e-3, "{a} against {b}"),
            _ => assert_eq!(a_star, dijkstra),
        }
        a_star
    }

    fn own(step: &NavStep) -> f32 {
        step.cost
    }

    #[test]
    fn the_shortest_way_between_the_nearest_nodes() {
        let (index, n, _) = square();
        let found = index.find_path(Mat4::IDENTITY, Vec3::new(-0.3, 0.2, 0.0), Vec3::new(1.2, 0.0, 1.1), NavAlgorithm::AStar, own).unwrap();
        assert_eq!(found.nodes.iter().map(|&i| index.nodes()[i].0).collect::<Vec<_>>(), [n[0], n[1], n[2]]);
        assert_eq!(found.cost, 2.0);
        // Both ways.
        assert_eq!(way(&index, n[2], n[0], |_| true).unwrap().0, [n[2], n[1], n[0]]);
        // Already there: that node alone, for nothing.
        assert_eq!(way(&index, n[1], n[1], |_| false), Some((vec![n[1]], 0.0)));
        assert_eq!(way(&index, n[0], n[4], |_| true), None, "nothing joins them");
        assert_eq!(index.path_between(0, 5, NavAlgorithm::AStar, own), None, "no such node");
        assert_eq!(index.find_path(Mat4::IDENTITY, Vec3::NAN, Vec3::ZERO, NavAlgorithm::AStar, own), None);
        assert_eq!(NavIndex::default().find_path(Mat4::IDENTITY, Vec3::ZERO, Vec3::ZERO, NavAlgorithm::AStar, own), None);
    }

    #[test]
    fn not_by_steps_that_cost_infinity() {
        let (index, n, e) = square();
        let round = Some((vec![n[0], n[3], n[2]], 9.0 + 65f32.sqrt()));
        assert_eq!(way(&index, n[0], n[2], |step| step.edge != e[1]), round, "an edge shut");
        assert_eq!(way(&index, n[0], n[2], |step| step.to != n[1]), round, "a place taken");
        assert_eq!(way(&index, n[0], n[2], |step| step.to != n[2]), None);
        // One way only: a step says which way it goes.
        let down = |step: &NavStep| (step.from, step.to) != (n[1], n[0]);
        assert_eq!(way(&index, n[0], n[1], down).unwrap().1, 1.0);
        assert!(way(&index, n[1], n[0], down).unwrap().1 > 1.0);
    }

    /// Costs of the game's. Lower than the edges' own they can mislead A*, whose guess goes by those; never Dijkstra.
    #[test]
    fn what_a_step_costs_can_be_said() {
        let (index, n, _) = square();
        let ends = (n[0], n[2]);
        let round = vec![n[0], n[3], n[2]];
        // Dearer through 1: round by 3, by either.
        let dear = |step: &NavStep| if step.to == n[1] { step.cost + 50.0 } else { step.cost };
        for by in [NavAlgorithm::AStar, NavAlgorithm::Dijkstra] {
            assert_eq!(cheapest(&index, ends, by, dear).unwrap().0, round);
            // What can't be can't be taken.
            for never in [f32::NAN, -1.0, f32::NEG_INFINITY] {
                let cost = |step: &NavStep| if step.to == n[1] { never } else { step.cost };
                assert_eq!(cheapest(&index, ends, by, cost).unwrap().0, round, "{never}");
            }
        }
        // Nearly free by 3, which is far off: A* takes the short way before it looks there.
        let cheap = |step: &NavStep| if step.from == n[3] || step.to == n[3] { 0.1 } else { step.cost };
        assert_eq!(cheapest(&index, ends, NavAlgorithm::Dijkstra, cheap), Some((round, 0.2)));
        assert_eq!(cheapest(&index, ends, NavAlgorithm::AStar, cheap).unwrap().1, 2.0);
    }

    #[test]
    fn it_moves_with_its_entity() {
        let placed = Mat4::from_translation(Vec3::new(10.0, 0.0, 0.0)) * Mat4::from_scale(Vec3::splat(2.0));
        let (index, n, _) = square();
        assert_eq!(index.nearest(placed, Vec3::new(11.9, 0.0, 0.1)), Some(place(&index, n[1])));
    }

    #[test]
    fn an_edge_can_cost_other_than_its_length() {
        let nodes = [Vec3::ZERO, Vec3::X, Vec3::X * 2.0, Vec3::Y * 9.0];
        // The long way round is cheaper than the short one.
        let (index, n, _) = graph(&nodes, &[(0, 1, Some(5.0)), (1, 2, Some(5.0)), (0, 3, Some(1.0)), (3, 2, Some(1.0))]);
        assert_eq!(way(&index, n[0], n[2], |_| true), Some((vec![n[0], n[3], n[2]], 2.0)));
        // Free edges too.
        let (index, n, _) = graph(&nodes, &[(0, 2, None), (0, 3, Some(0.0)), (3, 2, Some(0.0))]);
        assert_eq!(way(&index, n[0], n[2], |_| true).unwrap().0, [n[0], n[3], n[2]]);
        // What can't be isn't there.
        let (index, _, _) = graph(&[Vec3::ZERO, Vec3::X, Vec3::NAN], &[(0, 1, Some(-1.0)), (0, 1, Some(f32::NAN)), (0, 2, None)]);
        assert_eq!((index.nodes().len(), index.edges().len()), (2, 0));
    }

    /// The same places joined alike, whatever order their entities came in: the same way of several as good.
    #[test]
    fn equal_ways_are_chosen_between_alike() {
        let at = |x: i32, z: i32| Vec3::new(x as f32, 0.0, z as f32);
        let nodes: Vec<Vec3> = (0..25).map(|i| at(i % 5, i / 5)).collect();
        let mut edges = Vec::new();
        for i in 0..25 {
            edges.extend((i % 5 < 4).then_some((i, i + 1, None)));
            edges.extend((i < 20).then_some((i, i + 5, None)));
        }
        let ways = |index: &NavIndex| {
            let found = index.find_path(Mat4::IDENTITY, at(0, 0), at(4, 4), NavAlgorithm::AStar, own).unwrap();
            found.nodes.iter().map(|&n| index.nodes()[n].1).collect::<Vec<_>>()
        };
        let there = ways(&graph(&nodes, &edges).0);
        let backwards: Vec<Vec3> = nodes.iter().rev().copied().collect();
        let mut turned: Vec<_> = edges.iter().map(|&(a, b, cost)| (24 - b, 24 - a, cost)).collect();
        turned.rotate_left(7);
        assert_eq!(ways(&graph(&backwards, &turned).0), there);
    }

    /// Against trying every way (Bellman-Ford), on scattered graphs with
    /// costs both above and below their edges' lengths, some edges shut.
    #[test]
    fn as_cheap_as_any_way_there_is() {
        let mut seed = 1u32;
        let mut random = move || {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (seed >> 8) as f32 / (1u32 << 24) as f32
        };
        for _ in 0..40 {
            let nodes: Vec<Vec3> = (0..25).map(|_| Vec3::new(random(), random(), random()) * 10.0).collect();
            let edges: Vec<(usize, usize, Option<f32>)> = (0..55)
                .map(|_| {
                    let (a, b) = ((random() * 25.0) as usize, (random() * 25.0) as usize);
                    (a, b, (random() < 0.5).then(|| random() * 20.0))
                })
                .collect();
            let (index, n, e) = graph(&nodes, &edges);
            let shut: HashSet<Entity> = e.iter().copied().step_by(6).collect();
            let mut best = [f32::INFINITY; 25];
            best[0] = 0.0;
            for _ in 0..25 {
                for (&(a, b, cost), _) in edges.iter().zip(&e).filter(|(_, e)| !shut.contains(e)) {
                    let cost = cost.unwrap_or(nodes[a].distance(nodes[b]));
                    best[a] = best[a].min(best[b] + cost);
                    best[b] = best[b].min(best[a] + cost);
                }
            }
            for (end, &best) in best.iter().enumerate() {
                match way(&index, n[0], n[end], |step| !shut.contains(&step.edge)) {
                    Some((_, cost)) => assert!((cost - best).abs() < 1e-3, "{cost} against {best}"),
                    None => assert!(best.is_infinite()),
                }
            }
        }
    }

    /// A graph that's part of the game (`Server`): what the host makes of it reaches a client, whose edges join
    /// its own copies of the nodes.
    #[test]
    fn a_shared_graph_is_the_hosts() {
        use okami_ecs::{PrefabIndex, Role, Server, StateReader, StateWriter};
        crate::register_components();
        let scene = |before: usize| {
            let mut world = World::new();
            (0..before).for_each(|_| _ = world.spawn());
            let (root, map) = (world.spawn(), world.spawn());
            world.insert(map, Parent::new(root));
            world.insert(map, PrefabIndex { instance: root, index: 0 });
            world.insert(map, Server::default());
            world.insert(map, NavGraph {});
            (world, root, map)
        };
        let ((mut host, h_root, h_map), (mut guest, root, map)) = (scene(0), scene(5));
        guest.set_role(Role::Client { player: 2 });
        let (mut writer, mut reader) = (StateWriter::default(), StateReader::default());
        writer.follow(&host, h_root);
        let nodes = [0.0, 1.0, 2.0].map(|x| {
            let node = host.spawn();
            host.insert(node, Parent::new(h_map));
            host.insert(node, NavNode {});
            host.insert(node, Transform::from_translation(Vec3::X * x));
            node
        });
        let edges = [(0, 1), (1, 2)].map(|(a, b)| {
            let edge = host.spawn();
            host.insert(edge, Parent::new(h_map));
            host.insert(edge, NavEdge { a: nodes[a], b: nodes[b], cost: Some(2.0) });
            edge
        });
        let mut sent = |host: &World, guest: &mut World| {
            assert!(reader.read(guest, root, &writer.write(host, 1, 0.1).since(None)).is_some());
            let places: Vec<(Entity, Vec3)> = guest
                .storage::<NavNode>()
                .map(|all| all.iter().map(|(e, _)| (e, guest.get::<Transform>(e).unwrap().translation)).collect())
                .unwrap_or_default();
            assert!(places.iter().all(|(e, _)| guest.get::<Parent>(*e).unwrap().get() == map));
            NavIndex::new(places, guest.storage::<NavEdge>().unwrap().iter().map(|(e, edge)| (e, *edge)))
        };
        let there = |index: &NavIndex| index.find_path(Mat4::IDENTITY, Vec3::ZERO, Vec3::X * 2.0, NavAlgorithm::AStar, own).map(|way| way.cost);
        assert_eq!(there(&sent(&host, &mut guest)), Some(4.0));
        host.insert(edges[1], NavEdge { a: nodes[0], b: nodes[2], cost: Some(1.0) });
        assert_eq!(there(&sent(&host, &mut guest)), Some(1.0));
        host.despawn(edges[1]);
        let index = sent(&host, &mut guest);
        assert_eq!((index.nodes().len(), index.edges().len(), there(&index)), (3, 1, None));
    }
}
