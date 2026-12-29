//! [`EditorIcon`]: an icon drawn where an entity is, in the scene editor
//! only: for what draws nothing of its own (a controller, a spawner, a
//! sound), so it can be seen, clicked and moved.
//!
//! The component is only data: the game loads it and draws nothing. The
//! editor (and a scene's thumbnail) gives the entity a camera-facing
//! [`SpriteDraw`](crate::sprite::SpriteDraw) instead, so the sprite renderer
//! draws it (okami-preview's `icons`).

use glam::Vec4;

/// Shown at the entity's place in the scene editor, over everything; never
/// in the game, nor while the scene plays. An entity with a `SpriteDraw` of
/// its own shows that instead.
///
/// ```toml
/// [entity.EditorIcon]
/// icon = "game"              # one of VS Code's icons (`Icon`)
/// color = [1, 1, 1, 1]
/// size = 0.6                 # how wide, in world units
/// ```
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EditorIcon {
    pub icon: Icon,
    /// Linear RGB and opacity.
    pub color: Vec4,
    /// How wide and high, in world units (before the transform's scale).
    pub size: f32,
}

impl Default for EditorIcon {
    fn default() -> Self {
        Self { icon: Icon::default(), color: Vec4::ONE, size: 0.6 }
    }
}

impl okami_ecs::Component for EditorIcon {}

/// The icons' enum: each one's name in files (VS Code's name for it) and
/// its character in the Codicons font (`third_party/codicons`).
macro_rules! icons {
    ($first:ident $first_name:literal $first_glyph:literal, $($icon:ident $name:literal $glyph:literal,)*) => {
        /// An icon: one of VS Code's (Codicons), by its name there.
        #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
        pub enum Icon {
            #[default]
            #[serde(rename = $first_name)]
            $first,
            $(#[serde(rename = $name)] $icon,)*
        }

        impl Icon {
            pub const ALL: &[Icon] = &[Icon::$first, $(Icon::$icon,)*];

            /// As files write it.
            pub fn name(self) -> &'static str {
                match self {
                    Icon::$first => $first_name,
                    $(Icon::$icon => $name,)*
                }
            }

            /// Its character in the Codicons font.
            pub fn glyph(self) -> char {
                match self {
                    Icon::$first => $first_glyph,
                    $(Icon::$icon => $glyph,)*
                }
            }
        }
    };
}

icons! {
    CircleFilled "circle-filled" '\u{EA71}',
    Game "game" '\u{EC17}',
    Person "person" '\u{EA67}',
    Organization "organization" '\u{EA7E}',
    Robot "robot" '\u{EC20}',
    Squirrel "squirrel" '\u{EB58}',
    DeviceCamera "device-camera" '\u{EADA}',
    DeviceCameraVideo "device-camera-video" '\u{EAD9}',
    Lightbulb "lightbulb" '\u{EA61}',
    Flame "flame" '\u{EAF2}',
    SparkleFilled "sparkle-filled" '\u{EC21}',
    Music "music" '\u{EC1B}',
    Mic "mic" '\u{EC12}',
    Unmute "unmute" '\u{EB75}',
    Broadcast "broadcast" '\u{EAAD}',
    Eye "eye" '\u{EA70}',
    Target "target" '\u{EBF8}',
    Location "location" '\u{EB1A}',
    Map "map" '\u{EC05}',
    Compass "compass" '\u{EBD5}',
    Globe "globe" '\u{EB01}',
    Home "home" '\u{EB06}',
    Flag "flag" '\u{EC3F}',
    StarFull "star-full" '\u{EB59}',
    HeartFilled "heart-filled" '\u{EC04}',
    Key "key" '\u{EB11}',
    Lock "lock" '\u{EA75}',
    Unlock "unlock" '\u{EB74}',
    Shield "shield" '\u{EB53}',
    Rocket "rocket" '\u{EB44}',
    Gift "gift" '\u{EAF9}',
    Package "package" '\u{EB29}',
    Layers "layers" '\u{EBD2}',
    Table "table" '\u{EBB7}',
    Paintcan "paintcan" '\u{EB2A}',
    Wand "wand" '\u{EBCF}',
    Tools "tools" '\u{EB6D}',
    SettingsGear "settings-gear" '\u{EB51}',
    Beaker "beaker" '\u{EA79}',
    Bug "bug" '\u{EAAF}',
    Database "database" '\u{EACE}',
    Cloud "cloud" '\u{EBAA}',
    SymbolEvent "symbol-event" '\u{EA86}',
    History "history" '\u{EA82}',
    Clockface "clockface" '\u{EC75}',
    Play "play" '\u{EB2C}',
    Book "book" '\u{EAA4}',
    Comment "comment" '\u{EA6B}',
    Info "info" '\u{EA74}',
    Warning "warning" '\u{EA6C}',
    Question "question" '\u{EB32}',
    Pin "pin" '\u{EB2B}',
    Link "link" '\u{EB15}',
    Code "code" '\u{EAC4}',
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_is_the_fonts() {
        let table = include_str!("../../../third_party/codicons/codicon.csv");
        for icon in Icon::ALL {
            let line = table.lines().find(|l| l.split(',').next() == Some(icon.name())).unwrap_or_else(|| panic!("{icon:?}"));
            let code = u32::from_str_radix(line.rsplit(',').next().unwrap().trim(), 16).unwrap();
            assert_eq!(code, icon.glyph() as u32, "{icon:?}");
        }
    }

    #[test]
    fn a_file_may_leave_anything_out() {
        assert_eq!(toml::from_str::<EditorIcon>("").unwrap(), EditorIcon::default());
        let game: EditorIcon = toml::from_str("icon = \"game\"").unwrap();
        assert_eq!((game.icon, game.size), (Icon::Game, 0.6));
        assert_eq!(okami_ecs::field_choices::<EditorIcon>()["icon"].len(), Icon::ALL.len());
    }
}
