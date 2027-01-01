//! [`Heights`]: a grid of heights kept in **sections** of [`SECTION`] ×
//! [`SECTION`], each shared (docs/design/terrain-brushes.md §2). A copy
//! costs nothing, a change copies only the sections it's in, and what
//! differs between two is found by which sections they share.

use std::{fmt, sync::Arc};

use glam::{UVec2, Vec2};

/// Samples along a section's side.
pub const SECTION: u32 = 32;

const SAMPLES: usize = (SECTION * SECTION) as usize;

/// Heights on a grid, 16 bits each. See the [module docs](self).
#[derive(Clone)]
pub struct Heights {
    columns: u32,
    rows: u32,
    /// Row after row.
    sections: Arc<[Arc<Section>]>,
}

/// Those past the grid's edge are 0, and not counted in `low`.
#[derive(Clone, PartialEq, Eq)]
struct Section {
    samples: [u16; SAMPLES],
    low: u16,
    high: u16,
}

impl Heights {
    /// `samples`: `columns × rows` of them, row after row. `None` if there
    /// aren't that many, or none.
    pub fn new(columns: u32, rows: u32, samples: &[u16]) -> Option<Self> {
        let count = (columns as usize).checked_mul(rows as usize)?;
        if count == 0 || samples.len() != count {
            return None;
        }
        let across = columns.div_ceil(SECTION);
        let sections = (0..across * rows.div_ceil(SECTION)).map(|i| {
            let from = UVec2::new(i % across, i / across) * SECTION;
            let mut section = Section { samples: [0; SAMPLES], low: 0, high: 0 };
            let size = (UVec2::new(columns, rows) - from).min(UVec2::splat(SECTION));
            for y in 0..size.y {
                let row = (from.y + y) as usize * columns as usize + from.x as usize;
                let to = (y * SECTION) as usize;
                section.samples[to..to + size.x as usize].copy_from_slice(&samples[row..row + size.x as usize]);
            }
            section.measure(size);
            Arc::new(section)
        });
        Some(Self { columns, rows, sections: sections.collect() })
    }

    /// Samples across and down.
    pub fn size(&self) -> UVec2 {
        UVec2::new(self.columns, self.rows)
    }

    /// Sections across and down.
    pub fn sections(&self) -> UVec2 {
        self.size().map(|n| n.div_ceil(SECTION))
    }

    /// The height at a sample; past the edge, the edge's.
    pub fn get(&self, x: u32, y: u32) -> u16 {
        let (x, y) = (x.min(self.columns - 1), y.min(self.rows - 1));
        let section = y / SECTION * self.columns.div_ceil(SECTION) + x / SECTION;
        self.sections[section as usize].samples[(y % SECTION * SECTION + x % SECTION) as usize]
    }

    /// The height, 0 to 1, `at` so many cells across and down (between the
    /// four samples around it; past the edge, the edge's).
    pub fn between(&self, at: Vec2) -> f32 {
        let last = self.size() - 1;
        let at = at.max(Vec2::ZERO).min(last.as_vec2());
        let cell = at.as_uvec2().min(last.saturating_sub(UVec2::ONE));
        let part = at - cell.as_vec2();
        let sample = |x: u32, y: u32| f32::from(self.get(cell.x + x, cell.y + y));
        let row = |y| sample(0, y) + (sample(1, y) - sample(0, y)) * part.x;
        (row(0) + (row(1) - row(0)) * part.y) / 65535.0
    }

    /// Every sample, row after row.
    pub fn iter(&self) -> impl Iterator<Item = u16> + '_ {
        (0..self.rows).flat_map(move |y| (0..self.columns).map(move |x| self.get(x, y)))
    }

    /// The lowest and highest.
    pub fn range(&self) -> [u16; 2] {
        self.sections.iter().fold([u16::MAX, 0], |[low, high], s| [low.min(s.low), high.max(s.high)])
    }

    /// Changes the samples from `from` up to, not with, `to` (what's past the
    /// edge is left out): `f` is given where each is and its height, and
    /// answers the new one. Only sections where one differs are copied.
    pub fn edit(&mut self, from: UVec2, to: UVec2, mut f: impl FnMut(UVec2, u16) -> u16) {
        let (size, to) = (self.size(), to.min(self.size()));
        if !from.cmplt(to).all() {
            return;
        }
        let across = self.sections().x;
        let mut changed: Vec<(usize, Section)> = Vec::new();
        for row in from.y / SECTION..=(to.y - 1) / SECTION {
            for column in from.x / SECTION..=(to.x - 1) / SECTION {
                let (i, corner) = ((row * across + column) as usize, UVec2::new(column, row) * SECTION);
                let mut new: Option<Section> = None;
                let (first, last) = (from.max(corner), to.min(corner + SECTION));
                for y in first.y..last.y {
                    for x in first.x..last.x {
                        let at = ((y - corner.y) * SECTION + x - corner.x) as usize;
                        let was = self.sections[i].samples[at];
                        let now = f(UVec2::new(x, y), was);
                        if now != was {
                            new.get_or_insert_with(|| (*self.sections[i]).clone()).samples[at] = now;
                        }
                    }
                }
                if let Some(mut section) = new {
                    section.measure((size - corner).min(UVec2::splat(SECTION)));
                    changed.push((i, section));
                }
            }
        }
        if changed.is_empty() {
            return;
        }
        let mut sections = self.sections.to_vec();
        for (i, section) in changed {
            sections[i] = Arc::new(section);
        }
        self.sections = sections.into();
    }

    /// The sections (column, row) that aren't `before`'s own. `None`: of
    /// another size, so all of it.
    pub fn changed(&self, before: &Self) -> Option<Vec<UVec2>> {
        if self.size() != before.size() {
            return None;
        }
        if Arc::ptr_eq(&self.sections, &before.sections) {
            return Some(Vec::new());
        }
        let across = self.sections().x;
        let differ = self.sections.iter().zip(before.sections.iter()).enumerate().filter(|(_, (a, b))| !Arc::ptr_eq(a, b));
        Some(differ.map(|(i, _)| UVec2::new(i as u32 % across, i as u32 / across)).collect())
    }
}

impl Section {
    /// Sets `low` and `high`, `size` of it being in the grid.
    fn measure(&mut self, size: UVec2) {
        let rows = self.samples.chunks(SECTION as usize).take(size.y as usize);
        let within = rows.flat_map(|row| &row[..size.x as usize]);
        [self.low, self.high] = within.fold([u16::MAX, 0], |[low, high], &h| [low.min(h), high.max(h)]);
    }
}

/// By value, but quick about what's shared.
impl PartialEq for Heights {
    fn eq(&self, other: &Self) -> bool {
        self.size() == other.size()
            && (Arc::ptr_eq(&self.sections, &other.sections)
                || self.sections.iter().zip(other.sections.iter()).all(|(a, b)| Arc::ptr_eq(a, b) || a == b))
    }
}

impl Eq for Heights {}

impl fmt::Debug for Heights {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Heights({} × {}, {:?})", self.columns, self.rows, self.range())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some() -> (Vec<u16>, Heights) {
        let samples: Vec<u16> = (0..70 * 45).map(|i| (i * 7919 % 60_000 + 100) as u16).collect();
        let heights = Heights::new(70, 45, &samples).unwrap();
        (samples, heights)
    }

    #[test]
    fn it_has_what_it_was_given() {
        let (samples, heights) = some();
        assert_eq!(heights.sections(), UVec2::new(3, 2));
        assert!(heights.iter().eq(samples.iter().copied()));
        assert_eq!(heights.range(), [*samples.iter().min().unwrap(), *samples.iter().max().unwrap()]);
        assert_eq!(heights.get(900, 900), samples[70 * 45 - 1], "past the edge, the edge's");
        assert!(Heights::new(3, 3, &[0; 8]).is_none() && Heights::new(0, 3, &[]).is_none());
    }

    #[test]
    fn a_change_copies_only_its_sections() {
        let (mut samples, before) = some();
        let mut now = before.clone();
        assert_eq!(now.changed(&before), Some(vec![]));
        now.edit(UVec2::ZERO, UVec2::splat(500), |_, h| h);
        assert_eq!(now.changed(&before), Some(vec![]), "the same heights: nothing changed");
        now.edit(UVec2::new(30, 40), UVec2::new(34, 99), |at, h| if at.y == 44 { 65_000 } else { h });
        assert_eq!(now.changed(&before), Some(vec![UVec2::new(0, 1), UVec2::new(1, 1)]));
        (30..34).for_each(|x| samples[44 * 70 + x] = 65_000);
        assert!(now.iter().eq(samples.iter().copied()));
        assert_eq!(now.range()[1], 65_000);
        assert!(now != before);
        // Back: equal again, though nothing of those two is shared.
        let was = before.clone();
        now.edit(UVec2::ZERO, UVec2::splat(99), |at, _| was.get(at.x, at.y));
        assert_eq!(now, before);
        assert_eq!(now.changed(&Heights::new(1, 1, &[0]).unwrap()), None);
    }
}
