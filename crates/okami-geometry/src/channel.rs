//! Channels (docs/design/data-and-brushes.md §2): named arrays of values,
//! one per item of some data (a point's normal, a face's brush number).
//! [`Channels`] holds whole arrays; a grid's are kept by chunk (okami-sim's
//! `GridChannel`), of the same [`ChannelKind`]s.

use std::{collections::BTreeMap, fmt::Debug, sync::Arc};

use glam::{Vec2, Vec3, Vec4};
use serde::{Deserialize, Serialize};

/// The channel of brush numbers (0: none): a cell's, a face's, an edge's, a point's.
pub const BRUSH: &str = "brush";

/// What a channel's values are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChannelKind {
    U32,
    I32,
    F32,
    Vec2,
    Vec3,
    Vec4,
}

impl ChannelKind {
    pub const ALL: [Self; 6] = [Self::U32, Self::I32, Self::F32, Self::Vec2, Self::Vec3, Self::Vec4];

    /// Its name in files.
    pub fn name(self) -> &'static str {
        match self {
            Self::U32 => "u32",
            Self::I32 => "i32",
            Self::F32 => "f32",
            Self::Vec2 => "vec2",
            Self::Vec3 => "vec3",
            Self::Vec4 => "vec4",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// How many 32-bit words a value is.
    pub fn words(self) -> usize {
        match self {
            Self::U32 | Self::I32 | Self::F32 => 1,
            Self::Vec2 => 2,
            Self::Vec3 => 3,
            Self::Vec4 => 4,
        }
    }
}

/// A type a channel can hold. Its default is what an item never given a
/// value has, and is all zero bits.
pub trait ChannelValue: Copy + Default + PartialEq + Debug + Send + Sync + 'static {
    const KIND: ChannelKind;
    /// Its bits, the words past [`ChannelKind::words`] 0.
    fn to_words(self) -> [u32; 4];
    fn from_words(words: [u32; 4]) -> Self;
    /// `values` as a [`Channel`].
    fn channel(values: Arc<[Self]>) -> Channel;
    /// `channel`'s values, if they're of this type.
    fn values(channel: &Channel) -> Option<&Arc<[Self]>>;
}

macro_rules! channels {
    ($($variant:ident($ty:ty): $to:expr, $from:expr;)*) => {
        /// An array of values, one per item. Shared: a clone is cheap, and an
        /// unchanged one is known by its pointer ([`same`](Self::same)).
        ///
        /// In files `{ type = "vec3", values = [[0, 1, 0]] }`.
        #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
        #[serde(tag = "type", content = "values", rename_all = "lowercase")]
        pub enum Channel {
            $($variant(Arc<[$ty]>),)*
        }

        impl Channel {
            pub fn kind(&self) -> ChannelKind {
                match self { $(Self::$variant(_) => ChannelKind::$variant,)* }
            }

            /// How many items it has a value for.
            pub fn len(&self) -> usize {
                match self { $(Self::$variant(values) => values.len(),)* }
            }

            /// A channel of this one's kind, a value per pick: that item of
            /// that channel, or the default (no such channel, another kind).
            fn gathered(&self, from: &[Option<&Self>], picks: &[(u32, u32)]) -> Self {
                match self {
                    $(Self::$variant(_) => {
                        let value = |&(which, item): &(u32, u32)| match from.get(which as usize)? {
                            Some(Self::$variant(values)) => values.get(item as usize).copied(),
                            _ => None,
                        };
                        Self::$variant(picks.iter().map(|pick| value(pick).unwrap_or_default()).collect())
                    })*
                }
            }

            /// Whether `item`'s value is `other`'s of `theirs` (past the end of both: yes).
            fn same_value(&self, item: u32, other: &Self, theirs: u32) -> bool {
                match (self, other) {
                    $((Self::$variant(a), Self::$variant(b)) => a.get(item as usize) == b.get(theirs as usize),)*
                    _ => false,
                }
            }

            /// Whether it's the very same array (then it's equal).
            pub fn same(&self, other: &Self) -> bool {
                match (self, other) {
                    $((Self::$variant(a), Self::$variant(b)) => Arc::ptr_eq(a, b),)*
                    _ => false,
                }
            }
        }

        $(impl ChannelValue for $ty {
            const KIND: ChannelKind = ChannelKind::$variant;
            fn to_words(self) -> [u32; 4] {
                let to: fn($ty) -> [u32; 4] = $to;
                to(self)
            }
            fn from_words(words: [u32; 4]) -> Self {
                let from: fn([u32; 4]) -> $ty = $from;
                from(words)
            }
            fn channel(values: Arc<[Self]>) -> Channel {
                Channel::$variant(values)
            }
            fn values(channel: &Channel) -> Option<&Arc<[Self]>> {
                match channel {
                    Channel::$variant(values) => Some(values),
                    _ => None,
                }
            }
        })*
    };
}

channels! {
    U32(u32): |v| [v, 0, 0, 0], |w| w[0];
    I32(i32): |v| [v as u32, 0, 0, 0], |w| w[0] as i32;
    F32(f32): |v| [v.to_bits(), 0, 0, 0], |w| f32::from_bits(w[0]);
    Vec2(Vec2): |v| v.extend(0.0).extend(0.0).to_array().map(f32::to_bits), |w| Vec4::from_array(w.map(f32::from_bits)).truncate().truncate();
    Vec3(Vec3): |v| v.extend(0.0).to_array().map(f32::to_bits), |w| Vec4::from_array(w.map(f32::from_bits)).truncate();
    Vec4(Vec4): |v| v.to_array().map(f32::to_bits), |w| Vec4::from_array(w.map(f32::from_bits));
}

impl Channel {
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Some items' channels, by name: each with a value for every item.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Channels {
    items: usize,
    by_name: BTreeMap<Arc<str>, Channel>,
}

impl Channels {
    /// None yet, of `items` items.
    pub fn new(items: usize) -> Self {
        Self { items, by_name: BTreeMap::new() }
    }

    /// How many items they're of.
    pub fn items(&self) -> usize {
        self.items
    }

    /// Channels of new items, each taken from an item of one of `from`
    /// (which, and its number there): every channel any of them has, the
    /// default where an item's has none. One name of two kinds is the first's.
    pub fn gathered(from: &[&Self], picks: &[(u32, u32)]) -> Self {
        let mut out = Self::new(picks.len());
        for (name, first) in from.iter().flat_map(|channels| channels.iter()) {
            if !out.by_name.contains_key(name) {
                let each: Vec<Option<&Channel>> = from.iter().map(|channels| channels.channel(name)).collect();
                out.by_name.insert(name.clone(), first.gathered(&each, picks));
            }
        }
        out
    }

    /// The values of `name` (none: no such channel, or of another type).
    pub fn get<T: ChannelValue>(&self, name: &str) -> Option<&[T]> {
        T::values(self.by_name.get(name)?).map(|values| &values[..])
    }

    pub fn channel(&self, name: &str) -> Option<&Channel> {
        self.by_name.get(name)
    }

    /// `name`'s values, in place of any it had. Refused (`false`) unless
    /// there's one for each item.
    pub fn set<T: ChannelValue>(&mut self, name: &str, values: impl Into<Arc<[T]>>) -> bool {
        self.set_channel(name, T::channel(values.into()))
    }

    /// `channel` as `name`, likewise.
    pub fn set_channel(&mut self, name: &str, channel: Channel) -> bool {
        let fits = channel.len() == self.items;
        if fits {
            self.by_name.insert(name.into(), channel);
        }
        fits
    }

    /// Whether there was one.
    pub fn remove(&mut self, name: &str) -> bool {
        self.by_name.remove(name).is_some()
    }

    /// Whether `item` has the values `theirs` has in `other`, and no other
    /// channels, `but` not looked at.
    pub fn same_values(&self, item: u32, other: &Self, theirs: u32, but: &str) -> bool {
        let of = |channels: &Self| channels.by_name.len() - usize::from(channels.by_name.contains_key(but));
        let mut ours = self.by_name.iter().filter(|(name, _)| &***name != but);
        of(self) == of(other) && ours.all(|(name, channel)| other.by_name.get(name).is_some_and(|o| channel.same_value(item, o, theirs)))
    }

    /// Each, by name, in order.
    pub fn iter(&self) -> impl Iterator<Item = (&Arc<str>, &Channel)> {
        self.by_name.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channels_hold_a_value_per_item_of_one_type() {
        let mut channels = Channels::new(2);
        assert!(channels.set("normal", vec![Vec3::X, Vec3::Y]));
        assert!(channels.set("brush", vec![1u32, 0]));
        assert!(!channels.set("short", vec![1.0f32]), "one per item");
        assert_eq!(channels.get::<Vec3>("normal"), Some(&[Vec3::X, Vec3::Y][..]));
        assert_eq!(channels.get::<f32>("normal"), None, "another type");
        assert_eq!(channels.iter().map(|(name, c)| (&**name, c.kind())).collect::<Vec<_>>(), [("brush", ChannelKind::U32), ("normal", ChannelKind::Vec3)]);
        assert!(!channels.same_values(0, &channels, 1, "brush") && channels.same_values(0, &channels, 0, ""));
        let mut normals = Channels::new(1);
        normals.set("normal", vec![Vec3::Y]);
        assert!(normals.same_values(0, &channels, 1, "brush") && !normals.same_values(0, &channels, 1, ""), "one more channel");
        // A clone shares its arrays; one set again doesn't.
        let mut other = channels.clone();
        assert!(other.channel("brush").unwrap().same(channels.channel("brush").unwrap()));
        other.set("brush", vec![1u32, 0]);
        assert!(!other.channel("brush").unwrap().same(channels.channel("brush").unwrap()));
        assert_eq!(other, channels, "but it's equal");
    }

    #[test]
    fn gathered_channels_take_each_items_values() {
        let (mut a, mut b) = (Channels::new(2), Channels::new(1));
        a.set("brush", vec![1u32, 2]);
        a.set("heat", vec![0.5f32, 1.5]);
        b.set("brush", vec![7u32]);
        b.set("heat", vec![3u32]);
        let out = Channels::gathered(&[&a, &b], &[(1, 0), (0, 1), (0, 1), (5, 0)]);
        assert_eq!(out.get::<u32>("brush"), Some(&[7, 2, 2, 0][..]));
        assert_eq!(out.get::<f32>("heat"), Some(&[0.0, 1.5, 1.5, 0.0][..]), "another kind: the default");
    }

    #[test]
    fn values_are_their_words_and_zero_is_the_default() {
        fn check<T: ChannelValue>(value: T) {
            assert_eq!(T::from_words(value.to_words()), value);
            assert_eq!(T::default().to_words(), [0; 4]);
            assert!(value.to_words()[T::KIND.words()..].iter().all(|w| *w == 0));
            assert_eq!(ChannelKind::from_name(T::KIND.name()), Some(T::KIND));
        }
        check(7u32);
        check(-7i32);
        check(-0.5f32);
        check(Vec2::new(1.0, -2.0));
        check(Vec3::new(1.0, -2.0, 3.0));
        check(Vec4::new(1.0, -2.0, 3.0, 4.0));
        assert_eq!(ChannelKind::from_name("mat4"), None);
    }
}
