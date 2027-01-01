//! [`Weights`]: which layers of a terrain's material are where, and how
//! much of each (docs/design/terrain-brushes.md §5).

use std::sync::Arc;

use glam::{UVec2, Vec2};
use okami_block::Tag;

use crate::{Asset, ContentPort, LoadRequest, Loaded, Registry, Release, Resource};

/// Cells of ground a section of [`Weights`] has across and down: fewer than a
/// heightmap's, as each can have four layers only. (Smaller still, and most of its samples would
/// be on a border, where its neighbours have to have the same layers.)
pub const WEIGHTS_SECTION: u32 = 8;
/// Samples a section has across and down, its borders included: those it
/// shares with the next section are in both.
pub const WEIGHTS_SIDE: u32 = WEIGHTS_SECTION + 1;
/// All of a sample's weight.
const ALL: u32 = 255;

/// How much of each layer there is at each sample of a terrain, as painted.
///
/// A layer is a **number** (1 to 255; what it means, the terrain's list of
/// layers says; 0: none). Each section of 8 × 8 cells has four of them, and each of its
/// samples a weight for each of the four, together 255.
///
/// **No seams.** A section has its own copy of the samples on its borders, since its four may be others
/// than the next section's. They say the same: a layer with any weight on a border is in
/// the fours of all the sections that share it. Everything that changes weights here keeps that so.
///
/// Cheap to copy: sections are shared until one is changed.
#[derive(Debug, Clone)]
pub struct Weights {
    samples: UVec2,
    /// Sections across and down.
    sections: UVec2,
    tiles: Vec<Arc<WeightSection>>,
}

/// A section's four layers, and its samples' weights.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WeightSection {
    pub numbers: [u8; 4],
    /// [`WEIGHTS_SIDE`] rows of as many, each sample's sum 255.
    pub weights: Box<[[u8; 4]]>,
}

/// Where a brush touches: in samples from the first corner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tip {
    pub middle: Vec2,
    pub radius: Vec2,
    /// How much of it fades out, from its edge: 0 none, 1 all of it.
    pub softness: f32,
}

impl Tip {
    /// The samples it touches: from, up to (not with). Past the last ones too.
    pub(crate) fn reach(&self) -> [UVec2; 2] {
        let (low, high) = ((self.middle - self.radius).ceil(), (self.middle + self.radius).floor() + 1.0);
        [low.max(Vec2::ZERO).as_uvec2(), high.max(Vec2::ZERO).as_uvec2()]
    }

    /// How much of it is at `at`: 1 in the middle, 0 at the edge.
    pub(crate) fn at(&self, at: UVec2) -> f32 {
        let out = ((at.as_vec2() - self.middle) / self.radius).length();
        if out.is_nan() || out >= 1.0 {
            return 0.0;
        }
        let x = ((out - (1.0 - self.softness)) / self.softness.max(1e-4)).clamp(0.0, 1.0);
        1.0 - x * x * (3.0 - 2.0 * x)
    }
}

impl WeightSection {
    fn slot(&self, number: u8) -> Option<usize> {
        self.numbers.iter().position(|n| *n == number)
    }
}

/// A sample's layers, by number, and their weights.
type Mix = [(u8, u32); 4];

/// `mix` with weights that add up to [`ALL`], in the same proportions. `None`: it has none.
fn whole(mut mix: Mix) -> Option<Mix> {
    let sum: u32 = mix.iter().map(|(_, w)| w).sum();
    if sum == 0 {
        return None;
    }
    for (_, weight) in &mut mix {
        *weight = (*weight * ALL + sum / 2) / sum;
    }
    // What rounding left over, to the largest: it's the least seen there.
    let rounded: u32 = mix.iter().map(|(_, w)| w).sum();
    let most = mix.iter_mut().max_by_key(|(_, w)| *w)?;
    most.1 = (most.1 + ALL).saturating_sub(rounded);
    Some(mix)
}

impl Weights {
    /// Layer 1 everywhere. `None`: no ground (fewer than 2 samples a side), or too much of it.
    pub fn new(samples: UVec2) -> Option<Self> {
        if samples.min_element() < 2 || samples.max_element() > 1 << 15 {
            return None;
        }
        let sections = (samples - 1).map(|n| n.div_ceil(WEIGHTS_SECTION));
        let side = WEIGHTS_SIDE as usize;
        let tile = Arc::new(WeightSection { numbers: [1, 0, 0, 0], weights: vec![[255, 0, 0, 0]; side * side].into() });
        Some(Self { samples, sections, tiles: vec![tile; sections.element_product() as usize] })
    }

    /// Samples across and down: those of the heights they're for.
    pub fn samples(&self) -> UVec2 {
        self.samples
    }

    pub fn sections(&self) -> UVec2 {
        self.sections
    }

    pub fn section(&self, section: UVec2) -> &WeightSection {
        &self.tiles[(section.y * self.sections.x + section.x) as usize]
    }

    /// The sections that share sample `at`, and where it is in each.
    fn holders(&self, at: UVec2) -> impl Iterator<Item = (usize, usize)> + use<> {
        let sections = self.sections;
        let along = |at: u32, count: u32| [at / WEIGHTS_SECTION, (at / WEIGHTS_SECTION).wrapping_sub(u32::from(at.is_multiple_of(WEIGHTS_SECTION)))].map(|s| (s, s < count));
        let (xs, ys) = (along(at.x, sections.x), along(at.y, sections.y));
        let (two_x, two_y) = (xs[0].0 != xs[1].0, ys[0].0 != ys[1].0);
        (0..4usize).filter_map(move |i| {
            let ((x, in_x), (y, in_y)) = (xs[i & 1], ys[i >> 1]);
            let again = (i & 1 == 1 && !two_x) || (i >> 1 == 1 && !two_y);
            (in_x && in_y && !again).then(|| {
                let local = at - UVec2::new(x, y) * WEIGHTS_SECTION;
                ((y * sections.x + x) as usize, (local.y * WEIGHTS_SIDE + local.x) as usize)
            })
        })
    }

    /// The samples of section `tile`, each where it is in the whole.
    fn samples_of(&self, tile: usize) -> impl Iterator<Item = UVec2> + use<> {
        let from = UVec2::new(tile as u32 % self.sections.x, tile as u32 / self.sections.x) * WEIGHTS_SECTION;
        let to = (from + WEIGHTS_SIDE).min(self.samples);
        (from.y..to.y).flat_map(move |y| (from.x..to.x).map(move |x| UVec2::new(x, y)))
    }

    fn mix(&self, at: UVec2) -> Mix {
        let Some((tile, i)) = self.holders(at).next() else { return [(0, 0); 4] };
        let tile = &self.tiles[tile];
        std::array::from_fn(|slot| (tile.numbers[slot], u32::from(tile.weights[i][slot])))
    }

    /// How much of layer `number` there is at `at`, 0 to 1.
    pub fn weight(&self, at: UVec2, number: u8) -> f32 {
        if at.cmpge(self.samples).any() {
            return 0.0;
        }
        self.mix(at).iter().filter(|(n, _)| *n == number).map(|(_, w)| *w as f32).sum::<f32>() / ALL as f32
    }

    /// `mix` at `at`, in every section that has it. A layer one hasn't got
    /// is left out there (never by [`paint`](Self::paint); a file may say so).
    fn set(&mut self, at: UVec2, mix: Mix) {
        for (tile, i) in self.holders(at) {
            let here = &self.tiles[tile];
            let kept = mix.map(|(number, weight)| if here.slot(number).is_some() { (number, weight) } else { (number, 0) });
            let mut weights = [0; 4];
            match whole(kept) {
                Some(mix) => {
                    for (number, weight) in mix {
                        if let Some(slot) = here.slot(number).filter(|_| weight > 0) {
                            weights[slot] += weight as u8;
                        }
                    }
                }
                None => weights[0] = 255,
            }
            if here.weights[i] != weights {
                Arc::make_mut(&mut self.tiles[tile]).weights[i] = weights;
            }
        }
    }

    /// Makes room for layer `number` in section `tile`'s four, if it isn't
    /// one of them: in place of one that's nowhere in it, or of the one there's least of,
    /// whose weight goes to the others there. `false`: none can go
    /// without a seam to the next section.
    fn admit(&mut self, tile: usize, number: u8) -> bool {
        let here = &self.tiles[tile];
        if here.slot(number).is_some() {
            return true;
        }
        let mut totals = [0u64; 4];
        for at in self.samples_of(tile) {
            let (_, i) = self.holders(at).find(|(t, _)| *t == tile).expect("one of its own");
            for (total, weight) in totals.iter_mut().zip(here.weights[i]) {
                *total += u64::from(weight);
            }
        }
        let mut slots = [0, 1, 2, 3];
        slots.sort_by_key(|&slot| totals[slot]);
        for slot in slots {
            let Some(instead) = self.without(tile, slot, &totals) else { continue };
            for (at, mix) in instead {
                self.set(at, mix);
            }
            Arc::make_mut(&mut self.tiles[tile]).numbers[slot] = number;
            return true;
        }
        false
    }

    /// What section `tile`'s samples with any of `slot`'s layer are without it. Where it's alone,
    /// the one there's most of that every section there has. `None`: there's none such somewhere.
    fn without(&self, tile: usize, slot: usize, totals: &[u64; 4]) -> Option<Vec<(UVec2, Mix)>> {
        if totals[slot] == 0 {
            return Some(Vec::new());
        }
        let gone = self.tiles[tile].numbers[slot];
        let mut others: Vec<usize> = (0..4).filter(|&s| s != slot && self.tiles[tile].numbers[s] != 0).collect();
        others.sort_by_key(|&s| std::cmp::Reverse(totals[s]));
        let mut instead = Vec::new();
        for at in self.samples_of(tile) {
            let mut mix = self.mix(at);
            let Some(mine) = mix.iter_mut().find(|(n, w)| *n == gone && *w > 0) else { continue };
            mine.1 = 0;
            let left = whole(mix).or_else(|| {
                let number = others.iter().map(|&s| self.tiles[tile].numbers[s]).find(|&n| self.all_have(at, n))?;
                Some([(number, ALL), (0, 0), (0, 0), (0, 0)])
            })?;
            instead.push((at, left));
        }
        Some(instead)
    }

    /// Whether layer `number` is in the fours of all the sections that share `at`.
    fn all_have(&self, at: UVec2, number: u8) -> bool {
        self.holders(at).all(|(tile, _)| self.tiles[tile].slot(number).is_some())
    }

    /// Paints layer `number` under `tip`, `amount` of the way to all of it (under 0:
    /// away from it, to the others there). `false`: some of it couldn't be
    /// painted, those there being four already and none of them able to give way.
    pub fn paint(&mut self, tip: &Tip, number: u8, amount: f32) -> bool {
        let tip = Tip { radius: tip.radius.max(Vec2::splat(0.5)), softness: tip.softness.clamp(0.0, 1.0), ..*tip };
        let (low, high) = ((tip.middle - tip.radius).ceil(), (tip.middle + tip.radius).floor() + 1.0);
        if number == 0 || !(low.is_finite() && high.is_finite() && amount.is_finite()) || high.cmple(Vec2::ZERO).any() {
            return true;
        }
        let (from, to) = (low.max(Vec2::ZERO).as_uvec2(), high.as_uvec2().min(self.samples));
        let amount = amount.clamp(-1.0, 1.0);
        let touched: Vec<(UVec2, f32)> = (from.y..to.y)
            .flat_map(|y| (from.x..to.x).map(move |x| UVec2::new(x, y)))
            .map(|at| (at, tip.at(at) * amount))
            .filter(|(_, much)| *much != 0.0)
            .collect();
        if amount > 0.0 {
            let mut tiles: Vec<usize> = touched.iter().flat_map(|(at, _)| self.holders(*at)).map(|(tile, _)| tile).collect();
            tiles.sort_unstable();
            tiles.dedup();
            for tile in tiles {
                self.admit(tile, number);
            }
        }
        let mut all = true;
        for (at, much) in touched {
            if !self.all_have(at, number) {
                all &= much < 0.0;
                continue;
            }
            let mut mix = self.mix(at);
            let was = mix.iter().find(|(n, _)| *n == number).map_or(0, |(_, w)| *w);
            let now = if much > 0.0 { was as f32 + (ALL - was) as f32 * much } else { was as f32 * (1.0 + much) };
            let mut now = now.round().clamp(0.0, ALL as f32) as u32;
            // (Rounding never stops it short of all, or none.)
            if now == was && much.abs() > 0.02 {
                now = if much > 0.0 { (was + 1).min(ALL) } else { was.saturating_sub(1) };
            }
            if now == was || (was == ALL && much < 0.0) {
                continue; // (alone, there's nothing for it to give way to)
            }
            // The others share the rest as they did: in 255ths of 255ths, rounded once.
            for (n, weight) in &mut mix {
                *weight = if *n == number { now * (ALL - was).max(1) } else { *weight * (ALL - now) };
            }
            if let Some(mix) = whole(mix) {
                self.set(at, mix);
            }
        }
        all
    }

    /// The sections that aren't `before`'s (`None`: of another size).
    pub fn changed(&self, before: &Self) -> Option<Vec<UVec2>> {
        (self.samples == before.samples).then(|| {
            let differ = |i: &usize| !Arc::ptr_eq(&self.tiles[*i], &before.tiles[*i]);
            (0..self.tiles.len()).filter(differ).map(|i| UVec2::new(i as u32 % self.sections.x, i as u32 / self.sections.x)).collect()
        })
    }

    /// Every section's samples beside each other as in the terrain, its borders' too: `sections` of them
    /// from `from`, [`WEIGHTS_SIDE`] texels across and down each.
    pub fn texels(&self, from: UVec2, sections: UVec2) -> Vec<[u8; 4]> {
        let side = WEIGHTS_SIDE as usize;
        let mut texels = Vec::with_capacity(sections.element_product() as usize * side * side);
        for y in from.y..from.y + sections.y {
            for row in 0..side {
                for x in from.x..from.x + sections.x {
                    texels.extend(&self.section(UVec2::new(x, y)).weights[row * side..][..side]);
                }
            }
        }
        texels
    }

    /// Every section's four, in rows.
    pub fn numbers(&self) -> impl Iterator<Item = [u8; 4]> + '_ {
        self.tiles.iter().map(|tile| tile.numbers)
    }

    /// From what [`texels`](Self::texels) (of all the sections) and [`numbers`](Self::numbers) gave. What sections that share a
    /// border say differently of it (a file changed elsewhere) is made the same, if they have a layer in common. `None`:
    /// they aren't those of so many samples.
    pub fn from_texels(samples: UVec2, texels: &[[u8; 4]], numbers: &[[u8; 4]]) -> Option<Self> {
        let mut made = Self::new(samples)?;
        let side = WEIGHTS_SIDE as usize;
        let across = made.sections.x as usize;
        if numbers.len() != made.tiles.len() || texels.len() != numbers.len() * side * side {
            return None;
        }
        let blank = made.tiles[0].clone();
        for (i, tile) in made.tiles.iter_mut().enumerate() {
            let corner = (i / across * side * across + i % across) * side;
            let rows = (0..side).flat_map(|row| &texels[corner + row * side * across..][..side]);
            let here = WeightSection { numbers: numbers[i], weights: rows.copied().collect() };
            // (Most ground is one layer: one section, shared.)
            *tile = if here == *blank { blank.clone() } else { Arc::new(here) };
        }
        for at in (0..samples.y).flat_map(|y| (0..samples.x).map(move |x| UVec2::new(x, y))) {
            // What all there have; all of another they have, if they've nothing in common there.
            let mut mix = made.mix(at).map(|(number, weight)| (number, if number != 0 && made.all_have(at, number) { weight } else { 0 }));
            if mix.iter().all(|(_, weight)| *weight == 0) && let Some(shared) = mix.iter_mut().find(|(n, _)| *n != 0 && made.all_have(at, *n)) {
                shared.1 = ALL;
            }
            made.set(at, mix);
        }
        Some(made)
    }
}

impl PartialEq for Weights {
    fn eq(&self, other: &Self) -> bool {
        self.samples == other.samples && self.tiles.iter().zip(&other.tiles).all(|(a, b)| Arc::ptr_eq(a, b) || a == b)
    }
}

impl Weights {
    /// As the asset at `path`, made in code; announced through `port`. If `path` is live, that is returned.
    pub fn insert(self, registry: &Registry, port: &ContentPort<Weights>, path: &str) -> Resource<Weights> {
        registry.get(path).unwrap_or_else(|| registry.insert(port, path, self, ()))
    }
}

impl Asset for Weights {
    /// Nothing more: who draws them reads the asset itself.
    type Data = ();
    const KIND: &'static str = "weights";
    const LOAD: Tag<LoadRequest<Self>> = Tag::named("okami_asset::weights::load");
    const LOADED: Tag<Loaded<Self>> = Tag::named("okami_asset::weights::loaded");
    const RELEASE: Tag<Release<Self>> = Tag::named("okami_asset::weights::release");
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every sample whole, and the same in every section that has it.
    fn check(weights: &Weights) {
        for y in 0..weights.samples.y {
            for x in 0..weights.samples.x {
                let at = UVec2::new(x, y);
                let mixes: Vec<Vec<(u8, u8)>> = weights
                    .holders(at)
                    .map(|(tile, i)| {
                        let tile = &weights.tiles[tile];
                        assert_eq!(tile.weights[i].iter().map(|w| u32::from(*w)).sum::<u32>(), 255, "{at}");
                        let mut mix: Vec<(u8, u8)> = tile.numbers.into_iter().zip(tile.weights[i]).filter(|(_, w)| *w > 0).collect();
                        mix.sort();
                        mix
                    })
                    .collect();
                assert!(mixes.windows(2).all(|m| m[0] == m[1]), "{at}: {mixes:?}");
            }
        }
    }

    fn tip(x: f32, y: f32, radius: f32) -> Tip {
        Tip { middle: Vec2::new(x, y), radius: Vec2::splat(radius), softness: 0.5 }
    }

    #[test]
    fn a_layer_is_painted_over_what_was_there() {
        let mut weights = Weights::new(UVec2::new(65, 65)).unwrap();
        let bare = weights.clone();
        assert!(weights.paint(&tip(12.0, 12.0, 3.0), 2, 1.0));
        check(&weights);
        assert_eq!((weights.weight(UVec2::new(12, 12), 2), weights.weight(UVec2::new(16, 12), 2)), (1.0, 0.0));
        assert_eq!(weights.changed(&bare).unwrap(), [UVec2::ONE], "only its section");
        // In the middle of four sections: in all of them.
        assert!(weights.paint(&tip(32.0, 32.0, 6.0), 3, 0.5));
        check(&weights);
        assert!((weights.weight(UVec2::new(32, 32), 3) - 0.5).abs() < 0.01);
        assert_eq!(weights.changed(&bare).unwrap().len(), 5);
        // And away again: to what's beside it.
        for _ in 0..40 {
            weights.paint(&tip(32.0, 32.0, 8.0), 3, -0.5);
        }
        check(&weights);
        assert_eq!(weights.weight(UVec2::new(32, 32), 1), 1.0);
        weights.paint(&tip(50.0, 50.0, 4.0), 1, -1.0);
        assert_eq!(weights.weight(UVec2::new(50, 50), 1), 1.0, "alone, it stays");
    }

    #[test]
    fn a_fifth_layer_takes_the_place_of_the_least() {
        let mut weights = Weights::new(UVec2::new(25, 9)).unwrap();
        // (Two, on the border to the first section; the least of them.)
        for (number, x, y, radius) in [(2, 8.0, 4.0, 1.2), (3, 12.0, 2.0, 2.0), (4, 12.0, 6.0, 2.0)] {
            assert!(weights.paint(&tip(x, y, radius), number, 1.0));
        }
        check(&weights);
        assert_eq!((weights.weight(UVec2::new(8, 4), 2), weights.weight(UVec2::new(7, 4), 2) > 0.0), (1.0, true));
        assert!(weights.paint(&tip(14.0, 4.0, 1.2), 5, 1.0));
        check(&weights);
        assert_eq!(weights.section(UVec2::new(1, 0)).numbers, [1, 5, 3, 4]);
        assert_eq!(weights.weight(UVec2::new(8, 4), 2), 0.0);
        assert!(weights.weight(UVec2::new(7, 4), 2) > 0.0, "next door it stays, but on the border");
    }

    /// Any painting at all keeps every sample whole and every border the same.
    #[test]
    fn whatever_is_painted_there_are_no_seams() {
        let mut state = 7u32;
        let mut random = |n: u32| {
            state = state.wrapping_mul(1664525).wrapping_add(1013904223);
            (state >> 8) % n
        };
        // (Not whole sections, and a single column of them.)
        for samples in [UVec2::new(97, 80), UVec2::new(20, 70)] {
            let mut weights = Weights::new(samples).unwrap();
            let mut refused = 0;
            for _ in 0..400 {
                let at = tip(random(samples.x) as f32, random(samples.y) as f32, 1.0 + random(20) as f32);
                refused += u32::from(!weights.paint(&at, 1 + random(9) as u8, random(5) as f32 * 0.5 - 1.0));
            }
            check(&weights);
            assert!(refused < 100, "{refused} of 400 refused");
            let (texels, numbers) = (weights.texels(UVec2::ZERO, weights.sections()), weights.numbers().collect::<Vec<_>>());
            assert!(Weights::from_texels(samples, &texels, &numbers).unwrap() == weights);
            // Spoilt: whole again, and without seams, all sections having layer 1.
            let spoilt: Vec<[u8; 4]> = texels.iter().enumerate().map(|(i, t)| if i % 5 == 0 { [9, t[0], 0, 255] } else { *t }).collect();
            let numbers: Vec<[u8; 4]> = numbers.iter().enumerate().map(|(i, n)| if n.contains(&1) { *n } else { [1, i as u8, 0, 7] }).collect();
            check(&Weights::from_texels(samples, &spoilt, &numbers).unwrap());
        }
    }

    #[test]
    fn what_isnt_a_terrains_is_refused() {
        let weights = Weights::new(UVec2::new(40, 20)).unwrap();
        assert_eq!(weights.sections(), UVec2::new(5, 3));
        let (texels, numbers) = (weights.texels(UVec2::ZERO, weights.sections()), weights.numbers().collect::<Vec<_>>());
        assert!(Weights::from_texels(UVec2::new(40, 20), &texels, &numbers).is_some());
        assert!(Weights::from_texels(UVec2::new(42, 20), &texels, &numbers).is_none());
        assert!(Weights::from_texels(UVec2::new(40, 20), &texels[1..], &numbers).is_none());
        assert!(Weights::from_texels(UVec2::new(40, 20), &texels, &numbers[1..]).is_none());
        assert!(Weights::new(UVec2::new(1, 9)).is_none());
    }
}
