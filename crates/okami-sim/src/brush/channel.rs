//! A grid's channels (docs/design/data-and-brushes.md §2): values beside its
//! brush numbers, by cell.

use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};

use glam::{IVec3, UVec3};
use okami_geometry::{ChannelKind, ChannelValue};
use serde::{Deserialize, Serialize};

use super::VoxelCells;

/// A grid's brush numbers, as a channel: its `cells`.
pub const BRUSH: &str = "brush";

/// A grid's channels, by name (all but [`BRUSH`]).
pub type GridChannels = BTreeMap<Arc<str>, GridChannel>;

/// A value per cell, of one kind; 0 where none was given. A value is its
/// cell's, not its brush's: painting or erasing the cell leaves it.
///
/// Each word of the values is kept as a grid's cells are ([`VoxelCells`], of
/// the value's bits): by chunk, no chunk where all is 0, and chunks shared
/// between clones.
#[derive(Debug, Clone, PartialEq)]
pub struct GridChannel {
    kind: ChannelKind,
    words: Vec<VoxelCells>,
}

impl GridChannel {
    /// Of `kind`, 0 everywhere, its chunks `chunk` cells.
    pub fn new(kind: ChannelKind, chunk: UVec3) -> Self {
        Self { kind, words: vec![VoxelCells::new(chunk); kind.words()] }
    }

    pub fn kind(&self) -> ChannelKind {
        self.kind
    }

    /// `cell`'s value (none: the channel is of another type).
    pub fn get<T: ChannelValue>(&self, cell: IVec3) -> Option<T> {
        let mut words = [0; 4];
        for (to, cells) in words.iter_mut().zip(&self.words) {
            *to = cells.get(cell);
        }
        (self.kind == T::KIND).then(|| T::from_words(words))
    }

    /// Give `cell` a value. Refused (`false`) if the channel is of another type.
    pub fn set<T: ChannelValue>(&mut self, cell: IVec3, value: T) -> bool {
        if self.kind != T::KIND {
            return false;
        }
        for (cells, word) in self.words.iter_mut().zip(value.to_words()) {
            cells.set(cell, word);
        }
        true
    }

    /// The chunks with a value that isn't 0.
    pub fn chunks(&self) -> impl Iterator<Item = IVec3> + '_ {
        self.words.iter().flat_map(VoxelCells::chunks)
    }

    /// The cells with a value that isn't 0 (one with several words: maybe more than once).
    pub(super) fn cells(&self) -> impl Iterator<Item = IVec3> + '_ {
        self.words.iter().flat_map(|cells| cells.painted().map(|(cell, _)| cell))
    }

    /// The cells whose value was another in `before`.
    fn changes_from(&self, before: &Self, out: &mut BTreeSet<[i32; 3]>) {
        if self.kind == before.kind {
            for (now, was) in self.words.iter().zip(&before.words) {
                out.extend(now.changes_from(was).into_iter().map(|(cell, ..)| cell.to_array()));
            }
        } else {
            out.extend(self.cells().chain(before.cells()).map(|cell| cell.to_array()));
        }
    }
}

/// The cells with another value in any channel, in order.
pub(super) fn changed_cells(before: &Arc<GridChannels>, now: &Arc<GridChannels>) -> BTreeSet<[i32; 3]> {
    let mut out = BTreeSet::new();
    if Arc::ptr_eq(before, now) {
        return out;
    }
    for (name, channel) in now.iter() {
        match before.get(name) {
            Some(was) => channel.changes_from(was, &mut out),
            None => out.extend(channel.cells().map(|cell| cell.to_array())),
        }
    }
    for (_, gone) in before.iter().filter(|(name, _)| !now.contains_key(*name)) {
        out.extend(gone.cells().map(|cell| cell.to_array()));
    }
    out
}

/// A [`GridChannel`] as a file writes it: its type, and a text per word of
/// its values (a vec3's: three), each as a grid's `cells` ([`VoxelCells::encode`]).
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ChannelFile {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    values: Vec<String>,
}

impl ChannelFile {
    pub fn of(channel: &GridChannel) -> Self {
        Self { kind: channel.kind.name().to_owned(), values: channel.words.iter().map(VoxelCells::encode).collect() }
    }

    /// The channel, its chunks of `chunk`; an error if it isn't one, never a panic.
    pub fn read(&self, name: &str, chunk: UVec3) -> Result<GridChannel, String> {
        if name == BRUSH {
            return Err(format!("channels: `{BRUSH}` is the grid's `cells`"));
        }
        let error = |why: String| format!("channels: `{name}`: {why}");
        let kind = ChannelKind::from_name(&self.kind).ok_or_else(|| {
            let kinds: Vec<&str> = ChannelKind::ALL.iter().map(|kind| kind.name()).collect();
            error(format!("no type `{}` ({})", self.kind, kinds.join(", ")))
        })?;
        if self.values.is_empty() {
            return Ok(GridChannel::new(kind, chunk));
        }
        if self.values.len() != kind.words() {
            return Err(error(format!("{} values (a {} has {})", self.values.len(), self.kind, kind.words())));
        }
        let words = self.values.iter().map(|text| VoxelCells::decode(text, chunk)).collect::<Result<_, _>>().map_err(error)?;
        Ok(GridChannel { kind, words })
    }
}
