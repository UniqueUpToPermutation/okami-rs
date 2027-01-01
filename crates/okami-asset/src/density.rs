//! [`Density`]: how much of each kind of plant grows where on a terrain, as
//! painted (docs/design/terrain-brushes.md §6).

use glam::UVec2;
use okami_block::Tag;
use okami_geometry::Heights;

use crate::{Asset, ContentPort, LoadRequest, Loaded, Registry, Release, Resource, Tip};

/// As much as grows by itself: what nobody has painted.
pub const UNPAINTED: u16 = 1 << 15;

/// The most kinds of plant one has.
pub const MAX_PLANTS: usize = 32;

/// For each kind of plant, a plane: a sample for each of the terrain's
/// heights. In the middle ([`UNPAINTED`]) as much grows as does by itself,
/// over it more (65535: all there can be), under it less (0: none).
///
/// Which kind a plane is for, the terrain's list of them says. Cheap to copy and to change
/// a part of: planes are [`Heights`], kept in shared sections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Density {
    samples: UVec2,
    planes: Vec<Heights>,
}

impl Density {
    /// With no planes yet. `None`: no ground (fewer than 2 samples a side), or too much of it.
    pub fn new(samples: UVec2) -> Option<Self> {
        (samples.min_element() >= 2 && samples.max_element() <= 1 << 15).then(|| Self { samples, planes: Vec::new() })
    }

    /// Of `planes`, all of a size. `None`: they can't be one's.
    pub fn of(samples: UVec2, planes: Vec<Heights>) -> Option<Self> {
        let alike = planes.len() <= MAX_PLANTS && planes.iter().all(|plane| plane.size() == samples);
        Self::new(samples).filter(|_| alike).map(|empty| Self { planes, ..empty })
    }

    /// Samples across and down: those of the heights it's for.
    pub fn samples(&self) -> UVec2 {
        self.samples
    }

    pub fn planes(&self) -> &[Heights] {
        &self.planes
    }

    /// How much was painted of plane `plane` at a sample: 1 all there can be, 0 what grows by itself, -1 none.
    pub fn painted(&self, plane: usize, at: UVec2) -> f32 {
        let value = self.planes.get(plane).map_or(UNPAINTED, |p| p.get(at.x, at.y));
        ((f32::from(value) - f32::from(UNPAINTED)) / f32::from(i16::MAX)).clamp(-1.0, 1.0)
    }

    /// Paints plane `plane` with a brush's `tip`, `amount` in its middle
    /// (-1 to 1: less, or more). Planes up to it are made if there are none;
    /// `false`: there's no room for so many.
    pub fn paint(&mut self, plane: usize, tip: &Tip, amount: f32) -> bool {
        if plane >= MAX_PLANTS {
            return false;
        }
        while self.planes.len() <= plane {
            let blank = vec![UNPAINTED; self.samples.element_product() as usize];
            let Some(blank) = Heights::new(self.samples.x, self.samples.y, &blank) else { return false };
            self.planes.push(blank);
        }
        let [from, to] = tip.reach();
        self.planes[plane].edit(from, to, |at, was| {
            let by = tip.at(at) * amount * 65535.0;
            // (Away from nothing, so that the faintest touch counts.)
            (f32::from(was) + by.signum() * by.abs().ceil()).clamp(0.0, 65535.0) as u16
        });
        true
    }

    /// The sections of each plane that aren't `before`'s own (plane, section).
    /// `None`: of another size, or with other planes.
    pub fn changed(&self, before: &Self) -> Option<Vec<(usize, UVec2)>> {
        if self.samples != before.samples || self.planes.len() != before.planes.len() {
            return None;
        }
        let pairs = self.planes.iter().zip(&before.planes).enumerate();
        Some(pairs.flat_map(|(i, (a, b))| a.changed(b).unwrap_or_default().into_iter().map(move |s| (i, s))).collect())
    }

    /// A density made by code, named `path`.
    pub fn insert(self, registry: &Registry, port: &ContentPort<Self>, path: &str) -> Resource<Self> {
        registry.insert(port, path, self, ())
    }
}

impl Asset for Density {
    /// Nothing more: who draws it reads the asset itself.
    type Data = ();
    const KIND: &'static str = "density";
    const LOAD: Tag<LoadRequest<Self>> = Tag::named("okami_asset::density::load");
    const LOADED: Tag<Loaded<Self>> = Tag::named("okami_asset::density::loaded");
    const RELEASE: Tag<Release<Self>> = Tag::named("okami_asset::density::release");
}

#[cfg(test)]
mod tests {
    use glam::Vec2;

    use super::*;

    #[test]
    fn plants_are_painted_and_taken_away_a_section_at_a_time() {
        let mut density = Density::new(UVec2::new(129, 97)).unwrap();
        let tip = Tip { middle: Vec2::new(40.0, 40.0), radius: Vec2::splat(5.0), softness: 0.5 };
        assert!(density.paint(1, &tip, 0.5));
        assert_eq!(density.planes().len(), 2);
        let before = density.clone();
        let (middle, away) = (UVec2::splat(40), UVec2::new(40, 50));
        assert!(density.painted(1, middle) > 0.9 && density.painted(0, middle) == 0.0 && density.painted(1, away) == 0.0);
        for _ in 0..4 {
            assert!(density.paint(1, &tip, -0.5));
        }
        assert_eq!(density.painted(1, middle), -1.0);
        assert_eq!(density.changed(&before).unwrap(), [(1, UVec2::ONE)]);
        assert!(density.paint(2, &tip, 0.0) && density.changed(&before).is_none());
        assert!(!density.paint(MAX_PLANTS, &tip, 1.0));
        assert!(Density::new(UVec2::new(1, 9)).is_none() && Density::of(UVec2::splat(9), before.planes).is_none());
    }
}
