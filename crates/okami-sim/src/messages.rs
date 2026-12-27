//! What a workstream's blocks tell one another within a step
//! ([`Messages`]), linked without tags ([`MessageLinks`]).

use std::{any::TypeId, marker::PhantomData, sync::Arc};

use okami_block::{
    Block, InterfaceKind, Mark, Marked, Merge, MergeMode, Phase, PortType, Ports, Registrar, Unlinked,
};

/// Messages from any number of a workstream's blocks to one of them, read
/// **in the step they're sent**: `Out<Messages<SignalMail>>`, linked to the
/// block that takes them by a late [`MessageLinks`].
///
/// Mail would come a step later, and mail on its way is in no snapshot: a
/// world gone back to ([`okami_ecs::Snapshot`]) would lose it, or hear it
/// twice. So mail is for other workstreams, this for the sim's own blocks
/// (docs/design/multiplayer.md §2). A block that sends to one it also reads
/// from, however indirectly, is a loop, refused when it's built.
#[derive(Debug, Clone)]
pub struct Messages<T>(Vec<T>);

impl<T> Default for Messages<T> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<T> Messages<T> {
    pub fn send(&mut self, message: T) {
        self.0.push(message);
    }

    /// In the order sent (blocks in the order they ran).
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.0.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Many blocks write one: drained into the reader's.
impl<T: Send + Sync + 'static> Merge for Messages<T> {
    fn supports(mode: MergeMode) -> bool {
        matches!(mode, MergeMode::Single | MergeMode::Drain)
    }
    fn clear(&mut self) {
        self.0.clear();
    }
    /// Never called: copying isn't supported (see `supports`).
    fn merge(&mut self, _other: &Self, _mode: MergeMode) {}
    fn drain(&mut self, other: &mut Self) {
        self.0.append(&mut other.0);
    }
}

/// Marked, so [`MessageLinks`] finds every block's.
impl<T: Send + Sync + 'static> Marked for Messages<T> {
    fn mark() -> Mark {
        Mark { kind: TypeId::of::<Self>(), info: Arc::new(PortType::merging::<Self>()) }
    }
}

/// Links every block's unlinked `Out<Messages<T>>` in a workstream's
/// Parallel phase to its unlinked `In<Messages<T>>`. A late block; it does
/// nothing when it runs.
pub struct MessageLinks<T>(PhantomData<fn() -> T>);

impl<T> Default for MessageLinks<T> {
    fn default() -> Self {
        Self(PhantomData)
    }
}

impl<T: Send + Sync + 'static> Ports for MessageLinks<T> {
    fn register_ports(&mut self, _r: &mut Registrar<'_>) {}

    fn doc(&self) -> &'static str {
        "Links every block's messages of one type to the block that takes them, in the step they're sent."
    }
}

#[okami_block::block]
impl<T: Send + Sync + 'static> Block for MessageLinks<T> {
    fn register_late(&mut self, r: &mut Registrar<'_>, unlinked: &[Unlinked]) {
        let of = |kind: InterfaceKind| {
            unlinked
                .iter()
                .filter(move |u| u.kind == kind && u.phase == Some(Phase::Parallel))
                .filter(|u| u.type_id == TypeId::of::<Messages<T>>())
        };
        for to in of(InterfaceKind::In) {
            for from in of(InterfaceKind::Out) {
                // Same type, so this can't fail but for a bug: never panic in a build.
                let _ = r.connect_late(from.port, to.port);
            }
        }
    }
}
