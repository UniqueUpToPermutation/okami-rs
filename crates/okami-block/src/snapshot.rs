//! [`EngineSnapshot`]: a plain-data picture of an engine's structure, for
//! inspection tools (the VS Code extension, through `okami-vscode`).
//!
//! Taken on the control side ([`Engine::snapshot`](crate::Engine::snapshot)),
//! so it works while the workstreams step on other threads, and never
//! touches them. It describes structure only (blocks, interfaces, links,
//! execution order), not live values.
//!
//! Like a `RenderDelta`, it's plain data: IDs, strings, numbers. No handles,
//! no `Arc`s, so it can be cloned, compared, and sent anywhere.

use std::collections::HashMap;

use crate::{
    BlockId, InterfaceId, InterfaceKind, MergeMode, Phase, TagId, UnresolvedTag, WorkstreamId, graph::Layout, ids::TagRef,
    mail::AnyMailbox,
};

/// Everything in an [`Engine`](crate::Engine): its workstreams and the
/// mailbox links it made between them.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineSnapshot {
    /// [`Engine::revision`](crate::Engine::revision) when this was taken.
    pub revision: u64,
    /// In the order they were added.
    pub workstreams: Vec<WorkstreamSnapshot>,
    /// Mailbox links made by the engine (`connect_mail`, `listen`), usually
    /// across workstreams. Links a parent block made between its children
    /// are in [`WorkstreamSnapshot::mail_links`] instead.
    pub mail_links: Vec<EngineMailLink>,
    /// Tag requests nothing answers (warnings; see
    /// [`Engine::unresolved_tags`](crate::Engine::unresolved_tags)).
    pub unresolved: Vec<UnresolvedTag>,
}

/// One workstream's block tree, as last built.
#[derive(Debug, Clone, PartialEq)]
pub struct WorkstreamSnapshot {
    pub id: WorkstreamId,
    /// The label given to [`Engine::add`](crate::Engine::add); also the
    /// root block's label.
    pub label: String,
    /// A Codicon name ([`Engine::set_icon`](crate::Engine::set_icon)), if
    /// it has one.
    pub icon: Option<String>,
    pub realtime: bool,
    pub root: BlockId,
    /// Every block, root first, parents before their children (registration
    /// order).
    pub blocks: Vec<BlockSnapshot>,
    /// Port links (output → input) made by parents between their children.
    /// These order execution.
    pub links: Vec<Link>,
    /// Mailbox links (outbox → inbox) made by parents between their
    /// children. These don't order anything.
    pub mail_links: Vec<Link>,
}

/// One block of a tree.
#[derive(Debug, Clone, PartialEq)]
pub struct BlockSnapshot {
    pub id: BlockId,
    /// Display label. The root's is its workstream's label.
    pub label: String,
    /// Labels from the root, e.g. `voice/filter` (`""` for the root).
    pub path: String,
    /// The Rust type, e.g. `okami_audio::blocks::effects::Gain`.
    pub type_name: &'static str,
    /// What it does: its type's doc comment (Markdown; `""`: none). See
    /// [`Ports::doc`](crate::Ports::doc).
    pub doc: &'static str,
    pub parent: Option<BlockId>,
    pub children: Vec<BlockId>,
    /// Position in the workstream's execution order (0 runs first).
    pub order: usize,
    /// In a phased workstream (design §3a): the phase this block belongs
    /// to (`None` for the root, and without phases). The Begin, Parallel and
    /// End blocks are the root's children with a phase.
    pub phase: Option<Phase>,
    /// The interfaces this block declares itself (not its children's),
    /// in registration order.
    pub interfaces: Vec<InterfaceSnapshot>,
}

/// One interface: a port or a mailbox end.
#[derive(Debug, Clone, PartialEq)]
pub struct InterfaceSnapshot {
    pub id: InterfaceId,
    pub label: String,
    /// Labels from the root, e.g. `voice/filter/cutoff`.
    pub path: String,
    pub kind: InterfaceKind,
    pub type_name: &'static str,
    /// What the type is made of, if it implements
    /// [`Describe`](crate::Describe).
    pub schema: Option<okami_core::TypeDesc>,
    pub merge: MergeMode,
    /// Reachable from outside the workstream (in the root's dictionary).
    pub exposed: bool,
    /// An unconnected input: its value is a setting, not a signal.
    pub knob: bool,
    /// The tag it answers to, and the one it asks for (design §5a).
    pub provides: Option<TagSnapshot>,
    pub requests: Option<TagSnapshot>,
}

/// A tag: its identity and, for display, its name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TagSnapshot {
    pub id: TagId,
    pub name: &'static str,
}

impl From<TagRef> for TagSnapshot {
    fn from(tag: TagRef) -> Self {
        Self { id: tag.id, name: tag.name }
    }
}

/// A link between two interfaces of one tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Link {
    pub from: InterfaceId,
    pub to: InterfaceId,
    /// Made by a tag (design §5a), not by a parent's `link`.
    pub by_tag: bool,
}

/// A mailbox link the engine made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct EngineMailLink {
    pub from: InterfaceId,
    /// The inbox, or `None` for a listener outside any block
    /// ([`Engine::listen`](crate::Engine::listen)).
    pub to: Option<InterfaceId>,
    /// Made by a tag (design §5a), not by `connect_mail`.
    pub by_tag: bool,
}

/// One workstream's snapshot, from its layout.
pub(crate) fn workstream(id: WorkstreamId, label: &str, layout: &Layout) -> WorkstreamSnapshot {
    let mut interfaces: HashMap<u32, Vec<InterfaceSnapshot>> = HashMap::new();
    for (i, port) in layout.ports.iter().enumerate() {
        let Some(port) = port else { continue };
        interfaces.entry(port.owner).or_default().push(InterfaceSnapshot {
            id: port.id,
            label: port.label.clone(),
            path: port.path.clone(),
            kind: port.kind,
            type_name: port.type_name,
            schema: port.schema.clone(),
            merge: port.merge,
            exposed: layout.exposed[i],
            knob: port.knob,
            provides: port.provides.map(Into::into),
            requests: port.requests.map(Into::into),
        });
    }
    let order: HashMap<u32, usize> = layout.execution.iter().enumerate().map(|(i, &b)| (b, i)).collect();
    let block_id = |index: u32| layout.blocks[index as usize].as_ref().expect("live block").id;
    let blocks = layout
        .registration
        .iter()
        .map(|&index| {
            let info = layout.blocks[index as usize].as_ref().expect("live block");
            BlockSnapshot {
                id: info.id,
                // The root is named after its workstream: one name for both.
                label: if info.parent.is_none() { label.to_owned() } else { info.label.clone() },
                path: info.path.clone(),
                type_name: info.type_name,
                doc: info.doc,
                parent: info.parent.map(block_id),
                children: info.children.iter().map(|&c| block_id(c)).collect(),
                order: order[&index],
                phase: info.phase,
                interfaces: interfaces.remove(&index).unwrap_or_default(),
            }
        })
        .collect();
    let link = |&(from, to): &(u32, u32)| Link {
        from: layout.port(from as usize).id,
        to: layout.port(to as usize).id,
        by_tag: layout.tag_links.contains(&(from, to)),
    };
    WorkstreamSnapshot {
        id,
        label: label.to_owned(),
        icon: None,
        realtime: layout.realtime,
        root: layout.root_id,
        blocks,
        links: layout.links.iter().map(link).collect(),
        mail_links: layout.mail_links.iter().map(link).collect(),
    }
}

/// The engine's own mailbox links: each target mailbox is matched to the
/// inbox that owns it, in any workstream (by pointer: inboxes keep their
/// mailbox for life).
pub(crate) fn engine_mail_links<'a>(
    layouts: impl Iterator<Item = &'a Layout> + Clone,
    external: impl Iterator<Item = &'a HashMap<InterfaceId, Vec<AnyMailbox>>>,
    tag_links: &[(InterfaceId, InterfaceId)],
) -> Vec<EngineMailLink> {
    let address = |m: &AnyMailbox| std::sync::Arc::as_ptr(m) as *const () as usize;
    let inboxes: HashMap<usize, InterfaceId> = layouts
        .flat_map(|layout| layout.ports.iter().flatten())
        .filter(|p| p.kind == InterfaceKind::Inbox)
        .filter_map(|p| Some((address(p.mailbox.as_ref()?), p.id)))
        .collect();
    let mut links: Vec<EngineMailLink> = external
        .flat_map(|map| map.iter())
        .flat_map(|(&from, targets)| targets.iter().map(move |m| (from, m)))
        .map(|(from, m)| {
            let to = inboxes.get(&address(m)).copied();
            let by_tag = to.is_some_and(|to| tag_links.contains(&(from, to)));
            EngineMailLink { from, to, by_tag }
        })
        .collect();
    // The map's order is random; keep snapshots comparable.
    links.sort();
    links
}
