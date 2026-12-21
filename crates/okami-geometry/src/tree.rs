//! [`DynamicTree`]: a bounding volume hierarchy kept good as objects come,
//! go and move (Erin Catto, *Dynamic Bounding Volume Hierarchies*, GDC
//! 2019; slide numbers in brackets).
//!
//! A binary tree of boxes [17–21]: leaves hold the objects (each an
//! enlarged box around the object and the caller's `T`), internal nodes
//! the union of their two children, there only to make queries skip whole
//! groups. Its quality is the **surface area heuristic** [67–74]: the sum
//! of the internal nodes' areas (leaves and the root are the same in any
//! tree of the same objects). Lower is better.
//!
//! - **Insertion** [53–60, 77–88]: the new leaf's sibling is the node that
//!   adds the least area to the tree, found by branch and bound; a new
//!   internal node becomes their parent; the ancestors are refitted.
//! - **Rotations** [111–127]: while refitting, each ancestor tries the
//!   four swaps of a child with a grandchild and keeps the best, so input
//!   in sorted order doesn't make a linked list.
//! - **Moving** [89–97]: a leaf's box is enlarged; a move inside it costs
//!   nothing, one outside removes and inserts it again.
//!
//! The nodes live in one `Vec`, linked by `u32` index (not `Box`es: a node
//! that knows its parent would have two owners; indices keep them together
//! in memory and make a handle a plain number). Freed nodes are reused.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use glam::Vec3;

use crate::{Aabb, Containment, Frustum};

/// No node.
const NULL: u32 = u32::MAX;

/// A leaf of a [`DynamicTree`]: its node's index. It stays the leaf's
/// while the leaf lives (moves and rotations keep it); after
/// [`DynamicTree::remove`] it may be given to a new leaf.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ProxyId(u32);

impl ProxyId {
    pub fn index(self) -> u32 {
        self.0
    }
}

#[derive(Clone, Debug)]
struct Node<T> {
    /// A leaf's enlarged box; an internal node's children's union.
    aabb: Aabb,
    /// The parent (`NULL` at the root); a free node's next free node.
    parent: u32,
    /// `NULL` in a leaf.
    child1: u32,
    child2: u32,
    /// 0 for a leaf, 1 + the taller child's for an internal node, -1 when
    /// free.
    height: i32,
    /// A leaf's (`None` in other nodes).
    data: Option<T>,
}

impl<T> Node<T> {
    fn is_leaf(&self) -> bool {
        self.child1 == NULL
    }

    fn is_free(&self) -> bool {
        self.height < 0
    }
}

/// A node to look at in the sibling search, ordered by its lower bound,
/// the smallest first (`BinaryHeap` is a max-heap, so it's reversed).
#[derive(Clone, Copy, Debug)]
struct Candidate {
    /// The least any node in this one's subtree (itself included) can cost.
    lower: f32,
    node: u32,
    /// How much this node's ancestors grow if the new leaf goes under it.
    inherited: f32,
}

impl PartialEq for Candidate {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Candidate {}

impl PartialOrd for Candidate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Candidate {
    // `f32` isn't `Ord` (NaN compares with nothing); `total_cmp` orders
    // every value, NaN included, so the heap can't be confused by one.
    fn cmp(&self, other: &Self) -> Ordering {
        other.lower.total_cmp(&self.lower)
    }
}

/// The working memory of a query, kept by the caller between queries so
/// nothing allocates once it's grown.
#[derive(Clone, Debug, Default)]
pub struct QueryStack {
    /// Nodes to visit, and whether they're known to be wholly inside (no
    /// more tests: every leaf under them is a hit).
    nodes: Vec<(u32, bool)>,
}

/// A dynamic bounding volume hierarchy: boxes, each with a `T` (an entity,
/// an index), queried by box or frustum. See the module's documentation.
#[derive(Clone, Debug)]
pub struct DynamicTree<T: Copy> {
    nodes: Vec<Node<T>>,
    root: u32,
    /// The first free node (`NULL`: none), linked through `parent`.
    free: u32,
    leaves: u32,
    /// The margin on each axis: this fraction of the box's size there…
    margin_fraction: f32,
    /// …but at least this.
    margin_min: f32,
    rotations: bool,
    /// The sibling search's queue, kept between insertions.
    heap: BinaryHeap<Candidate>,
}

impl<T: Copy> Default for DynamicTree<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Copy> DynamicTree<T> {
    /// An empty tree; margins of a tenth of a box's size, at least 0.05,
    /// on each axis; rotations on.
    pub fn new() -> Self {
        Self {
            nodes: Vec::new(),
            root: NULL,
            free: NULL,
            leaves: 0,
            margin_fraction: 0.1,
            margin_min: 0.05,
            rotations: true,
            heap: BinaryHeap::new(),
        }
    }

    /// The enlarged boxes' margin on each axis: `fraction` of the box's
    /// size there, but at least `min`. Bigger margins mean fewer
    /// reinsertions of moving leaves and looser boxes (more false hits).
    /// Applies to leaves inserted or moved from now on.
    pub fn with_margin(mut self, fraction: f32, min: f32) -> Self {
        self.margin_fraction = if fraction.is_finite() { fraction.max(0.0) } else { 0.0 };
        self.margin_min = if min.is_finite() { min.max(0.0) } else { 0.0 };
        self
    }

    /// Turn tree rotations off (they're on by default): for comparing
    /// trees, as the tests do.
    pub fn without_rotations(mut self) -> Self {
        self.rotations = false;
        self
    }

    /// How many leaves.
    pub fn len(&self) -> usize {
        self.leaves as usize
    }

    pub fn is_empty(&self) -> bool {
        self.leaves == 0
    }

    /// The longest path from the root to a leaf, in edges (0: one leaf or
    /// none).
    pub fn height(&self) -> u32 {
        if self.root == NULL { 0 } else { self.nodes[self.root as usize].height as u32 }
    }

    /// The root's box: around every leaf's enlarged box (so a little bigger
    /// than their tight boxes). `None` when empty.
    pub fn root_bounds(&self) -> Option<Aabb> {
        (self.root != NULL).then(|| self.nodes[self.root as usize].aabb)
    }

    /// The surface area heuristic's cost: the internal nodes' areas
    /// summed (slide 74).
    pub fn cost(&self) -> f32 {
        self.nodes.iter().filter(|n| !n.is_free() && !n.is_leaf()).map(|n| n.aabb.area()).sum()
    }

    /// The leaf's data, if `id` is a leaf.
    pub fn data(&self, id: ProxyId) -> Option<T> {
        self.leaf(id).and_then(|n| n.data)
    }

    /// The leaf's enlarged box (what queries test), if `id` is a leaf.
    pub fn fat_aabb(&self, id: ProxyId) -> Option<Aabb> {
        self.leaf(id).map(|n| n.aabb)
    }

    /// Every node's box with its height (0: a leaf), for drawing the tree.
    pub fn for_each_node(&self, mut f: impl FnMut(Aabb, u32)) {
        for n in self.nodes.iter().filter(|n| !n.is_free()) {
            f(n.aabb, n.height as u32);
        }
    }

    /// Add a leaf for `tight` (the object's box; [`Aabb::repaired`] if it
    /// isn't valid) holding `data`.
    pub fn insert(&mut self, tight: Aabb, data: T) -> ProxyId {
        let fat = self.enlarged(tight.repaired());
        let leaf = self.allocate();
        let node = &mut self.nodes[leaf as usize];
        node.aabb = fat;
        node.height = 0;
        node.data = Some(data);
        self.insert_leaf(leaf);
        self.leaves += 1;
        ProxyId(leaf)
    }

    /// Remove a leaf, giving back its data. `None` if `id` isn't a leaf
    /// (removed already: a bug, caught in debug builds).
    pub fn remove(&mut self, id: ProxyId) -> Option<T> {
        debug_assert!(self.leaf(id).is_some(), "{id:?} isn't a leaf of the tree");
        let data = self.leaf(id)?.data;
        self.remove_leaf(id.0);
        self.release(id.0);
        self.leaves -= 1;
        data
    }

    /// The object of leaf `id` is now in `tight`. If its enlarged box still
    /// holds it (and isn't far too big for it), nothing changes; otherwise
    /// the leaf gets a new enlarged box and is inserted again. `true` if it
    /// was; `false` too if `id` isn't a leaf.
    pub fn move_proxy(&mut self, id: ProxyId, tight: Aabb) -> bool {
        let Some(leaf) = self.leaf(id) else {
            debug_assert!(false, "{id:?} isn't a leaf of the tree");
            return false;
        };
        let tight = tight.repaired();
        let fat = leaf.aabb;
        // Still inside, and not so loose that it's mostly empty (the object
        // shrank, or a big move of a small object): leave it.
        let loose = self.enlarged(tight).expanded(self.margin(tight) * 3.0);
        if fat.contains(tight) && loose.contains(fat) {
            return false;
        }
        self.remove_leaf(id.0);
        self.nodes[id.0 as usize].aabb = self.enlarged(tight);
        self.insert_leaf(id.0);
        true
    }

    /// Every leaf whose enlarged box overlaps `aabb`.
    pub fn query_aabb(&self, aabb: Aabb, stack: &mut QueryStack, mut hit: impl FnMut(ProxyId, T)) {
        self.query_aabb_while(aabb, stack, |id, data| {
            hit(id, data);
            true
        });
    }

    /// [`DynamicTree::query_aabb`] until `hit` returns false (nothing more
    /// is visited). Returns false if it was stopped.
    pub fn query_aabb_while(&self, aabb: Aabb, stack: &mut QueryStack, mut hit: impl FnMut(ProxyId, T) -> bool) -> bool {
        self.walk(stack, &mut hit, |b| {
            if !aabb.overlaps(b) {
                Containment::Outside
            } else if aabb.contains(b) {
                Containment::Inside
            } else {
                Containment::Intersects
            }
        })
    }

    /// Every leaf whose enlarged box is inside or crosses `frustum`. A node
    /// wholly inside gives all its leaves with no more tests; one wholly
    /// outside is skipped with everything under it.
    pub fn query_frustum(&self, frustum: &Frustum, stack: &mut QueryStack, mut hit: impl FnMut(ProxyId, T)) {
        self.walk(
            stack,
            &mut |id, data| {
                hit(id, data);
                true
            },
            |b| frustum.test(b),
        );
    }

    /// The nearest leaf along `ray` within `max_t` (in lengths of its
    /// `dir`), by the caller's own test: `hit` gets each leaf whose
    /// enlarged box the ray crosses before the nearest hit so far, and says
    /// where the ray really meets what the leaf holds (`None`: it
    /// doesn't). Returns that nearest one and its `t`.
    ///
    /// Only nodes the ray reaches before the best hit so far are opened,
    /// nearer child first, so a ray into a crowd opens few.
    pub fn query_ray(
        &self,
        ray: crate::Ray,
        max_t: f32,
        stack: &mut QueryStack,
        mut hit: impl FnMut(ProxyId, T) -> Option<f32>,
    ) -> Option<(ProxyId, T, f32)> {
        let stack = &mut stack.nodes;
        stack.clear();
        if self.root != NULL {
            stack.push((self.root, false));
        }
        let mut best: Option<(ProxyId, T, f32)> = None;
        let mut reach = max_t;
        while let Some((i, _)) = stack.pop() {
            let n = &self.nodes[i as usize];
            if n.aabb.ray_interval(ray, reach).is_none() {
                continue;
            }
            if n.is_leaf() {
                if let Some(data) = n.data
                    && let Some(t) = hit(ProxyId(i), data)
                    && t <= reach
                {
                    reach = t;
                    best = Some((ProxyId(i), data, t));
                }
                continue;
            }
            // The nearer child last, so it's opened first.
            let enter = |c: u32| self.nodes[c as usize].aabb.ray_interval(ray, reach).map_or(f32::INFINITY, |(t, _)| t);
            let (a, b) = (n.child1, n.child2);
            let (near, far) = if enter(a) <= enter(b) { (a, b) } else { (b, a) };
            stack.push((far, false));
            stack.push((near, false));
        }
        best
    }

    /// Every invariant, for tests: parents and children agree, every
    /// internal node's box is its children's union and its height theirs
    /// plus one, the leaf count and the free list add up.
    pub fn validate(&self) -> Result<(), String> {
        let mut seen = 0usize;
        let mut leaves = 0u32;
        if self.root != NULL {
            if self.nodes[self.root as usize].parent != NULL {
                return Err("the root has a parent".into());
            }
            let mut stack = vec![self.root];
            while let Some(i) = stack.pop() {
                seen += 1;
                let n = &self.nodes[i as usize];
                if n.is_free() {
                    return Err(format!("node {i} is in the tree and free"));
                }
                if n.is_leaf() {
                    leaves += 1;
                    if n.height != 0 || n.data.is_none() {
                        return Err(format!("leaf {i}: height {} or no data", n.height));
                    }
                    continue;
                }
                let (c1, c2) = (n.child1, n.child2);
                if c2 == NULL || c1 == c2 {
                    return Err(format!("node {i}: children {c1}, {c2}"));
                }
                let (a, b) = (&self.nodes[c1 as usize], &self.nodes[c2 as usize]);
                if a.parent != i || b.parent != i {
                    return Err(format!("node {i}: a child's parent isn't it"));
                }
                if n.aabb != a.aabb.union(b.aabb) {
                    return Err(format!("node {i}: its box isn't its children's union"));
                }
                if n.height != 1 + a.height.max(b.height) {
                    return Err(format!("node {i}: height {}", n.height));
                }
                stack.push(c1);
                stack.push(c2);
            }
        }
        if leaves != self.leaves {
            return Err(format!("{leaves} leaves found, {} counted", self.leaves));
        }
        if self.leaves > 0 && seen != 2 * self.leaves as usize - 1 {
            return Err(format!("{seen} nodes for {} leaves", self.leaves));
        }
        let mut free = 0usize;
        let mut i = self.free;
        while i != NULL {
            if !self.nodes[i as usize].is_free() || free > self.nodes.len() {
                return Err("the free list holds a node in use, or loops".into());
            }
            free += 1;
            i = self.nodes[i as usize].parent;
        }
        if seen + free != self.nodes.len() {
            return Err(format!("{seen} in the tree + {free} free != {} nodes", self.nodes.len()));
        }
        Ok(())
    }

    // --- The insertion and removal of leaves ------------------------------

    fn leaf(&self, id: ProxyId) -> Option<&Node<T>> {
        self.nodes.get(id.0 as usize).filter(|n| !n.is_free() && n.is_leaf())
    }

    fn margin(&self, tight: Aabb) -> Vec3 {
        (tight.size() * self.margin_fraction).max(Vec3::splat(self.margin_min))
    }

    fn enlarged(&self, tight: Aabb) -> Aabb {
        tight.expanded(self.margin(tight))
    }

    /// A node from the free list, or a new one; unlinked, height 0.
    fn allocate(&mut self) -> u32 {
        let blank = Node { aabb: Aabb::EMPTY, parent: NULL, child1: NULL, child2: NULL, height: 0, data: None };
        if self.free != NULL {
            let i = self.free;
            self.free = self.nodes[i as usize].parent;
            self.nodes[i as usize] = blank;
            i
        } else {
            self.nodes.push(blank);
            (self.nodes.len() - 1) as u32
        }
    }

    fn release(&mut self, i: u32) {
        let n = &mut self.nodes[i as usize];
        n.height = -1;
        n.data = None;
        n.child1 = NULL;
        n.child2 = NULL;
        n.parent = self.free;
        self.free = i;
    }

    /// Hang the (unlinked) leaf `leaf` in the tree [54–57].
    fn insert_leaf(&mut self, leaf: u32) {
        if self.root == NULL {
            self.root = leaf;
            self.nodes[leaf as usize].parent = NULL;
            return;
        }
        let aabb = self.nodes[leaf as usize].aabb;

        // Stage 1: the best sibling.
        let sibling = self.best_sibling(aabb);

        // Stage 2: a new parent for the sibling and the leaf, in the
        // sibling's place.
        let old_parent = self.nodes[sibling as usize].parent;
        let parent = self.allocate();
        {
            let s = &self.nodes[sibling as usize];
            let (s_aabb, s_height) = (s.aabb, s.height);
            let p = &mut self.nodes[parent as usize];
            p.aabb = aabb.union(s_aabb);
            p.parent = old_parent;
            p.child1 = sibling;
            p.child2 = leaf;
            p.height = s_height + 1;
        }
        if old_parent == NULL {
            self.root = parent;
        } else {
            self.replace_child(old_parent, sibling, parent);
        }
        self.nodes[sibling as usize].parent = parent;
        self.nodes[leaf as usize].parent = parent;

        // Stage 3: refit (and rotate) up to the root.
        self.refit_from(parent);
    }

    /// Stage 1 [77–88]: the node that, made the sibling of a new leaf of box
    /// `l`, adds the least surface area to the tree.
    ///
    /// Choosing node `n` costs its new parent's area, `SA(n ∪ L)` (the
    /// direct cost), plus how much each of its ancestors grows,
    /// `Σ SA(a ∪ L) − SA(a)` (the inherited cost). Nothing in `n`'s subtree
    /// can cost less than `SA(L)` plus the inherited cost, `n`'s own growth
    /// included, so a subtree whose bound isn't below the best so far is
    /// never looked into. Candidates are taken cheapest bound first, and
    /// the search ends when the cheapest can't win.
    fn best_sibling(&mut self, l: Aabb) -> u32 {
        let l_area = l.area();
        let root = &self.nodes[self.root as usize];
        let mut best = self.root;
        let mut best_cost = root.aabb.union(l).area();

        self.heap.clear();
        self.heap.push(Candidate { lower: l_area, node: self.root, inherited: 0.0 });
        while let Some(c) = self.heap.pop() {
            if c.lower >= best_cost {
                break; // every candidate left is at least this
            }
            let n = &self.nodes[c.node as usize];
            let union_area = n.aabb.union(l).area();
            let cost = union_area + c.inherited;
            if cost < best_cost {
                best_cost = cost;
                best = c.node;
            }
            if n.is_leaf() {
                continue;
            }
            let inherited = c.inherited + (union_area - n.aabb.area());
            let lower = l_area + inherited;
            if lower < best_cost {
                let (c1, c2) = (n.child1, n.child2);
                self.heap.push(Candidate { lower, node: c1, inherited });
                self.heap.push(Candidate { lower, node: c2, inherited });
            }
        }
        best
    }

    /// Take the leaf out of the tree (its node stays allocated): its
    /// sibling takes its parent's place, the parent is freed, the ancestors
    /// refitted and rotated.
    fn remove_leaf(&mut self, leaf: u32) {
        if leaf == self.root {
            self.root = NULL;
            return;
        }
        let parent = self.nodes[leaf as usize].parent;
        let p = &self.nodes[parent as usize];
        let grandparent = p.parent;
        let sibling = if p.child1 == leaf { p.child2 } else { p.child1 };
        if grandparent == NULL {
            self.root = sibling;
            self.nodes[sibling as usize].parent = NULL;
        } else {
            self.replace_child(grandparent, parent, sibling);
            self.nodes[sibling as usize].parent = grandparent;
        }
        self.release(parent);
        self.nodes[leaf as usize].parent = NULL;
        if grandparent != NULL {
            self.refit_from(grandparent);
        }
    }

    fn replace_child(&mut self, parent: u32, old: u32, new: u32) {
        let p = &mut self.nodes[parent as usize];
        if p.child1 == old {
            p.child1 = new;
        } else {
            debug_assert_eq!(p.child2, old);
            p.child2 = new;
        }
    }

    /// From `i` up to the root: each node's box and height from its
    /// children's, then its best rotation [127].
    fn refit_from(&mut self, mut i: u32) {
        while i != NULL {
            self.refit(i);
            if self.rotations {
                self.rotate(i);
            }
            i = self.nodes[i as usize].parent;
        }
    }

    fn refit(&mut self, i: u32) {
        let n = &self.nodes[i as usize];
        let (a, b) = (&self.nodes[n.child1 as usize], &self.nodes[n.child2 as usize]);
        let (aabb, height) = (a.aabb.union(b.aabb), 1 + a.height.max(b.height));
        let n = &mut self.nodes[i as usize];
        n.aabb = aabb;
        n.height = height;
    }

    /// The best of the four rotations at `a` [111–119], if any lowers the
    /// cost. `a`'s children are `b` and `c`; `b`'s are `d`, `e`; `c`'s `f`,
    /// `g`. Swapping `b` with `f` (or `g`) changes only `c`'s box (it then
    /// holds `b` and the other of `f`, `g`); swapping `c` with `d` (or `e`)
    /// only `b`'s. `a`'s box and everything else stays: the change is local.
    fn rotate(&mut self, a: u32) {
        let (b, c) = (self.nodes[a as usize].child1, self.nodes[a as usize].child2);
        let node = |i: u32| &self.nodes[i as usize];

        // (cost change, child of `a` swapped out, its grandchild-to-be-swapped-in, that one's parent)
        let mut best: Option<(f32, u32, u32, u32)> = None;
        let mut consider = |delta: f32, out: u32, into: u32, under: u32| {
            if delta < best.map_or(0.0, |b| b.0) {
                best = Some((delta, out, into, under));
            }
        };
        if !node(c).is_leaf() {
            let (f, g) = (node(c).child1, node(c).child2);
            let area = node(c).aabb.area();
            consider(node(b).aabb.union(node(g).aabb).area() - area, b, f, c);
            consider(node(b).aabb.union(node(f).aabb).area() - area, b, g, c);
        }
        if !node(b).is_leaf() {
            let (d, e) = (node(b).child1, node(b).child2);
            let area = node(b).aabb.area();
            consider(node(c).aabb.union(node(e).aabb).area() - area, c, d, b);
            consider(node(c).aabb.union(node(d).aabb).area() - area, c, e, b);
        }
        let Some((_, out, into, under)) = best else { return };

        // `out` (a child of `a`) and `into` (a child of `under`, `a`'s other
        // child) trade places.
        self.replace_child(a, out, into);
        self.replace_child(under, into, out);
        self.nodes[into as usize].parent = a;
        self.nodes[out as usize].parent = under;
        self.refit(under);
        self.refit(a);
    }

    // --- Queries ----------------------------------------------------------

    /// Depth first from the root: `test` says where each node's box is.
    /// Visits every leaf `test` doesn't rule out, until `hit` returns false;
    /// returns false if it stopped there.
    fn walk(
        &self,
        stack: &mut QueryStack,
        hit: &mut impl FnMut(ProxyId, T) -> bool,
        test: impl Fn(Aabb) -> Containment,
    ) -> bool {
        let stack = &mut stack.nodes;
        stack.clear();
        if self.root != NULL {
            stack.push((self.root, false));
        }
        while let Some((i, inside)) = stack.pop() {
            let n = &self.nodes[i as usize];
            let inside = inside
                || match test(n.aabb) {
                    Containment::Outside => continue,
                    Containment::Inside => true,
                    Containment::Intersects => false,
                };
            if n.is_leaf() {
                if let Some(data) = n.data
                    && !hit(ProxyId(i), data)
                {
                    stack.clear();
                    return false;
                }
            } else {
                stack.push((n.child1, inside));
                stack.push((n.child2, inside));
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::camera;
    use std::collections::{BTreeSet, HashMap};

    /// A small deterministic random source (xorshift): the tests need no
    /// dependency, and fail the same way every time.
    struct Rng(u64);

    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        /// In `lo..hi`.
        fn range(&mut self, lo: f32, hi: f32) -> f32 {
            lo + (self.next() >> 40) as f32 / (1u64 << 24) as f32 * (hi - lo)
        }

        fn vec3(&mut self, lo: f32, hi: f32) -> Vec3 {
            Vec3::new(self.range(lo, hi), self.range(lo, hi), self.range(lo, hi))
        }

        fn aabb(&mut self) -> Aabb {
            Aabb::from_center_half(self.vec3(-50.0, 50.0), self.vec3(0.1, 3.0))
        }
    }

    fn hits_aabb(tree: &DynamicTree<u32>, b: Aabb) -> BTreeSet<u32> {
        let mut out = BTreeSet::new();
        tree.query_aabb(b, &mut QueryStack::default(), |_, d| {
            assert!(out.insert(d), "{d} reported twice");
        });
        out
    }

    #[test]
    fn a_ray_finds_the_nearest_box_as_a_brute_force_search_does() {
        let mut rng = Rng(0x5eed_1234);
        let boxes: Vec<Aabb> = (0..400).map(|_| rng.aabb()).collect();
        let mut tree = DynamicTree::new();
        for (i, b) in boxes.iter().enumerate() {
            tree.insert(*b, i as u32);
        }
        let mut stack = QueryStack::default();
        for _ in 0..200 {
            let ray = crate::Ray::new(rng.vec3(-60.0, 60.0), rng.vec3(-1.0, 1.0));
            let exact = |i: u32| boxes[i as usize].ray_hit(ray, 200.0).map(|h| h.t);
            let brute = (0..boxes.len() as u32)
                .filter_map(|i| exact(i).map(|t| (i, t)))
                .min_by(|a, b| a.1.total_cmp(&b.1));
            let found = tree.query_ray(ray, 200.0, &mut stack, |_, i| exact(i)).map(|(_, i, t)| (i, t));
            assert_eq!(found.map(|f| f.1), brute.map(|b| b.1), "{ray:?}");
        }
        assert_eq!(tree.query_ray(crate::Ray::new(Vec3::splat(500.0), Vec3::X), 10.0, &mut stack, |_, _| Some(0.0)), None);
    }

    fn hits_frustum(tree: &DynamicTree<u32>, f: &Frustum) -> BTreeSet<u32> {
        let mut out = BTreeSet::new();
        tree.query_frustum(f, &mut QueryStack::default(), |_, d| {
            assert!(out.insert(d), "{d} reported twice");
        });
        out
    }

    #[test]
    fn empty_and_single() {
        let mut tree = DynamicTree::<u32>::new();
        assert!(tree.is_empty());
        assert!(hits_aabb(&tree, Aabb::new(Vec3::splat(-1e9), Vec3::splat(1e9))).is_empty());
        let id = tree.insert(Aabb::new(Vec3::ZERO, Vec3::ONE), 7);
        tree.validate().unwrap();
        assert_eq!((tree.len(), tree.height(), tree.cost()), (1, 0, 0.0));
        assert_eq!(tree.data(id), Some(7));
        assert_eq!(hits_aabb(&tree, Aabb::new(Vec3::ZERO, Vec3::ZERO)), BTreeSet::from([7]));
        assert_eq!(tree.remove(id), Some(7));
        tree.validate().unwrap();
        assert!(tree.is_empty());
        assert_eq!(tree.data(id), None);
    }

    /// Inserts, moves and removes at random; after each, the tree is sound,
    /// every fat box holds its object, and queries find exactly what a loop
    /// over every leaf finds.
    #[test]
    fn random_operations_match_brute_force() {
        let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
        let mut tree = DynamicTree::<u32>::new();
        // data → (id, tight box)
        let mut live: HashMap<u32, (ProxyId, Aabb)> = HashMap::new();
        let mut next = 0u32;
        let proj = camera::rh::proj::directx::perspective(1.0, 1.5, 0.5, 60.0);

        for step in 0..3000 {
            let roll = rng.next() % 10;
            if roll < 4 || live.is_empty() {
                let b = rng.aabb();
                live.insert(next, (tree.insert(b, next), b));
                next += 1;
            } else if roll < 8 {
                let key = *live.keys().nth((rng.next() as usize) % live.len()).unwrap();
                let (id, b) = live[&key];
                let moved = Aabb::from_center_half(b.center() + rng.vec3(-2.0, 2.0), b.half_extents());
                tree.move_proxy(id, moved);
                live.insert(key, (id, moved));
            } else {
                let key = *live.keys().nth((rng.next() as usize) % live.len()).unwrap();
                let (id, _) = live.remove(&key).unwrap();
                assert_eq!(tree.remove(id), Some(key));
            }
            if step % 50 != 0 {
                continue;
            }
            tree.validate().unwrap_or_else(|e| panic!("step {step}: {e}"));
            assert_eq!(tree.len(), live.len());
            for (key, (id, tight)) in &live {
                assert_eq!(tree.data(*id), Some(*key));
                assert!(tree.fat_aabb(*id).unwrap().contains(*tight), "step {step}: {key}'s box");
            }
            let fat = |key: &u32| tree.fat_aabb(live[key].0).unwrap();

            let q = rng.aabb().expanded(Vec3::splat(5.0));
            let brute: BTreeSet<u32> = live.keys().filter(|k| fat(k).overlaps(q)).copied().collect();
            assert_eq!(hits_aabb(&tree, q), brute, "step {step}: box query");

            let eye = rng.vec3(-60.0, 60.0);
            let f = Frustum::from_view_proj(proj * camera::rh::view::look_at_mat4(eye, rng.vec3(-10.0, 10.0), Vec3::Y));
            let brute: BTreeSet<u32> =
                live.keys().filter(|k| f.test(fat(k)) != Containment::Outside).copied().collect();
            assert_eq!(hits_frustum(&tree, &f), brute, "step {step}: frustum query");
        }
    }

    /// A move inside the enlarged box changes nothing; out of it, the leaf
    /// is inserted again; shrinking a lot does too.
    #[test]
    fn enlarged_boxes_absorb_small_moves() {
        let mut tree = DynamicTree::<u32>::new().with_margin(0.1, 0.5);
        let b = Aabb::new(Vec3::ZERO, Vec3::ONE);
        let id = tree.insert(b, 0);
        tree.insert(Aabb::new(Vec3::splat(5.0), Vec3::splat(6.0)), 1);
        assert_eq!(tree.fat_aabb(id), Some(b.expanded(Vec3::splat(0.5))));
        let nudge = Aabb::new(b.min + Vec3::splat(0.2), b.max + Vec3::splat(0.2));
        assert!(!tree.move_proxy(id, nudge));
        assert!(tree.move_proxy(id, Aabb::new(b.min + Vec3::X * 3.0, b.max + Vec3::X * 3.0)));
        // A big object shrinking to a speck: its fat box would be mostly empty.
        let big = tree.insert(Aabb::new(Vec3::ZERO, Vec3::splat(10.0)), 2);
        assert!(tree.move_proxy(big, Aabb::new(Vec3::ZERO, Vec3::splat(0.1))), "shrunk");
        assert!(tree.fat_aabb(big).unwrap().contains(Aabb::new(Vec3::ZERO, Vec3::splat(0.1))));
        assert!(tree.fat_aabb(big).unwrap().max.x < 1.0);
        tree.validate().unwrap();
    }

    /// The talk's sorted input [98–110, 120–126]: boxes in a row, inserted
    /// in order. Without rotations the tree degenerates into a chain (each
    /// new pair hung off the end); with them it stays shallow and costs far
    /// less.
    #[test]
    fn rotations_undo_sorted_input() {
        let row = |tree: &mut DynamicTree<u32>| {
            for i in 0..256 {
                let x = i as f32 * 2.0;
                tree.insert(Aabb::new(Vec3::new(x, 0.0, 0.0), Vec3::new(x + 1.0, 1.0, 1.0)), i);
            }
            tree.validate().unwrap();
        };
        let mut list = DynamicTree::new().with_margin(0.0, 0.0).without_rotations();
        row(&mut list);
        let mut rotated = DynamicTree::new().with_margin(0.0, 0.0);
        row(&mut rotated);
        assert!(list.height() >= 100, "a chain: height {}", list.height());
        assert!(rotated.height() <= 16, "height {}", rotated.height());
        assert!(rotated.cost() * 4.0 < list.cost(), "cost {} vs {}", rotated.cost(), list.cost());
    }

    /// The search is exact: it picks what trying every node would.
    #[test]
    fn branch_and_bound_finds_the_cheapest_sibling() {
        let mut rng = Rng(42);
        let mut tree = DynamicTree::<u32>::new().without_rotations();
        for i in 0..200 {
            tree.insert(rng.aabb(), i);
        }
        for _ in 0..200 {
            let l = rng.aabb();
            let cost_of = |tree: &DynamicTree<u32>, n: u32| {
                let mut cost = tree.nodes[n as usize].aabb.union(l).area();
                let mut a = tree.nodes[n as usize].parent;
                while a != NULL {
                    let aabb = tree.nodes[a as usize].aabb;
                    cost += aabb.union(l).area() - aabb.area();
                    a = tree.nodes[a as usize].parent;
                }
                cost
            };
            let brute = (0..tree.nodes.len() as u32)
                .filter(|&n| !tree.nodes[n as usize].is_free())
                .map(|n| cost_of(&tree, n))
                .fold(f32::INFINITY, f32::min);
            let found = tree.best_sibling(l);
            assert!((cost_of(&tree, found) - brute).abs() <= brute * 1e-5, "{} vs {brute}", cost_of(&tree, found));
        }
    }

    /// Bad input doesn't panic: NaN and inverted boxes are repaired,
    /// unknown proxies answer `None` / `false` (in release builds).
    #[test]
    fn bad_boxes_are_repaired() {
        let mut tree = DynamicTree::<u32>::new();
        let id = tree.insert(Aabb::new(Vec3::splat(f32::NAN), Vec3::NEG_ONE), 0);
        tree.insert(Aabb::new(Vec3::ONE, Vec3::ZERO), 1);
        tree.move_proxy(id, Aabb::new(Vec3::INFINITY, Vec3::ZERO));
        tree.validate().unwrap();
        assert!(tree.fat_aabb(id).unwrap().is_valid());
    }

    /// A query through a node wholly inside reports every leaf under it.
    #[test]
    fn inside_subtrees_are_taken_whole() {
        let mut tree = DynamicTree::<u32>::new();
        for i in 0..100 {
            let at = Vec3::new((i % 10) as f32, (i / 10) as f32, 0.0) * 3.0;
            tree.insert(Aabb::from_center_half(at, Vec3::splat(0.5)), i);
        }
        let all = hits_aabb(&tree, Aabb::new(Vec3::splat(-100.0), Vec3::splat(100.0)));
        assert_eq!(all.len(), 100);
        let corner = hits_aabb(&tree, Aabb::new(Vec3::splat(-1.0), Vec3::new(4.0, 4.0, 1.0)));
        assert_eq!(corner, BTreeSet::from([0, 1, 10, 11]));
    }
}
