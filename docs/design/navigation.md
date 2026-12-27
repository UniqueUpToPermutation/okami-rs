# Navigation

**Status: built (2026-12-11).**

> I would like to introduce a navigation graph into the engine. The
> navigation graph is a component that lives on an entity and it consists of
> nodes connected to each other. It should implement a behavior find_path
> that finds the two closest nodes in the graph to the from and to inputs
> and finds the shortest path between them using A*. (Owner, 2026-12-11)

**Nodes and edges are entities since 2026-12-27** (owner: "we should store the
NavGraph nodes and edges as entities and have the corresponding data types stored
as components in the ECS"), so a graph can be changed while the game runs, and the
game's own rules can say what each edge costs now, or that it can't be taken.

## The graph

Entities (okami-sim, `navigation.rs`):

| Component | |
|---|---|
| `NavGraph {}` | A graph. Its nodes move, turn and scale with it |
| `NavNode {}` | A place, right under the graph, where its `Transform` puts it |
| `NavEdge { a, b, cost }` | Two nodes joined, both ways; `cost` is its length if none is given. Best put under the graph, to go with it |

What a game knows of a node or an edge (whose it is, whether it's shut) is a component of its own on that entity.

Scene files hold graphs and nodes; edges are made by the game, as files can't name entities in a component yet.

**Changing one** is changing entities: spawn a node or an edge, move a node, despawn either (an edge goes with its
node). A disabled node is out of the graph with its edges until it's enabled. `nav keeper` (`NavKeeper`) works out a `NavIndex` from them, on the graph's
entity, when they change: the compact form that's searched, neither saved nor sent. So what's made in one step is
found from the second step after. A game that makes a graph from something else changes only what differs, and
what's on the other nodes stays.

**Playing together**, one of two:

- The graph follows from the level, as the blocks game's: leave it unmarked, made through derived pins; each program makes its own, and
  nothing is sent.
- The graph is part of the game: mark it `Server`. The host changes it, and its nodes and edges are sent as anything
  the host makes is.

An index's nodes are in the order of their places, and its edges of their nodes, so two ways as good are chosen between
alike in every program, whatever order the entities were made in.

## `find_path { graph, from, to, mover?, costs?, algorithm? }`

A pure node. `graph` is the entity with the `NavGraph`; `from` and `to` are
places in the world. It goes from the node nearest `from` to the node nearest
`to`:

| Output | |
|---|---|
| `found` | Whether something joins them. False too with no graph there, or an empty one |
| `path` | The nodes' places in the world, in order, **both ends included** (a list of points) |
| `cost` | What the steps cost together; 0: both are nearest the same node |

`cost > 0` asks "is there a way, and somewhere to go" at once (it's none
when nothing is found, and a branch takes none as false).

**`costs`** is one of the game's rules, asked what each step the search would take costs. **Infinity: it can't be taken**
(as with a cost that can't be: below 0, NaN). Without a rule, each edge costs its own. `mover` is who would go (this entity,
if left out): the blocks game's controller looks for its player.

**`algorithm`**, how it searches (`NavAlgorithm`):

| | |
|---|---|
| `a_star` (if left out) | Towards the end first, so it looks at fewer nodes. It guesses what's still ahead from the **edges' own costs**: with `costs` that never says less than those (dearer, or shut) it finds the cheapest way. With one that does, it may find a dearer one: at your own risk |
| `dijkstra` | The cheapest to reach first, in every direction. The cheapest way, whatever `costs` says |

The rules are an enum of the game's, given to the engine as its signals are (owner: "the user could define it in
rust and register it as a custom enum type and that enum type could be fed as a parameter into find_path"):

```rust
#[derive(Clone, Copy, BehaviourEnum)]
enum Walking {
    /// Through doors that aren't locked for them; mud costs double.
    Careful,
}

impl NavCosts for Walking {
    fn begin<'a>(self, cx: &BlockContext<'a>, search: &NavSearch) -> StepCost<'a> {
        match self {
            Walking::Careful => {
                // Once a search: what holds for all of it.
                let (cx, key) = (*cx, cx.get::<Key>(search.mover).copied());
                // Then for each step: its edge, the nodes it goes from and to, and the edge's own cost.
                Box::new(move |step| {
                    if cx.get::<Lock>(step.edge).is_some_and(|lock| Some(lock.key) != key) {
                        return f32::INFINITY;
                    }
                    if cx.get::<Mud>(step.to).is_some() { step.cost * 2.0 } else { step.cost }
                })
            }
        }
    }
}

game.nav_costs::<Walking>()?;   // then, in a scene: costs = "careful"
```

A rule only reads the world as the step began, and goes by nothing else: every program playing must come to the same. A scene naming one
that isn't there doesn't load, and the editor lists them with their doc comments ([behaviours](behaviours.md) §9).

From Rust: `index.find_path(placed, from, to, algorithm, cost)` (`|step| step.cost`: the edges' own), `nearest`, `path_between`, on the graph entity's `NavIndex`.

## Seeing it

VS Code's **okami Debugging** tab → *Visualizers* → **Navigation graphs**
draws every graph over the scene, in a running game and in the scene editor
([debug-draw](debug-draw.md) §4). One a game makes when it runs shows only
while it does.

## How

A*: nodes by what reaching them cost plus the least that can be ahead, the
straight distance to the end times the graph's cheapest cost for each unit
(1 if no edge has a cost of its own). So it's right whatever edges cost of
their own; the nearer costs are to lengths, the fewer nodes it looks at. By
`dijkstra` nothing is guessed. Ties go the same way every time.

## Not yet

- The nearest node is found by looking at every one: a tree (okami-geometry
  has one) if graphs get large.
- Edges in scene files (naming nodes), for editing a graph in the scene editor; making
  one from a scene's colliders.
