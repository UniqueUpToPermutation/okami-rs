//! The inspector's **live preview**: one output of a generator file, drawn
//! by the project's helper (the scene editor's: one process a project) on a
//! stand-in scene. Its commands come wrapped in a scene command naming the
//! preview's tab ([`SceneCommand::Preview`](crate::scene::SceneCommand::Preview)):
//!
//! ```json
//! {"type":"preview","tab":"t3","command":{"type":"open","path":"scenes/main.scene.toml#rock.normal"}}
//! ```
//!
//! What it says (`loaded`, `frame`, `working`, `done`, `error`) names the
//! tab the same way.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The inspector → its preview.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum PreviewCommand {
    /// Preview the generator file at `path` in the content folder
    /// (`#<generator>.<output>` after it: that output first, else its
    /// first).
    Open { path: String },
    /// The inspector closed: the preview ends.
    Close,
    /// The last frame was shown: send the next.
    Frame,
    /// Preview parameter `name` with `value` (1 to 4 numbers).
    Set { name: String, value: Vec<f32> },
    /// Back to the file's value: parameter `name`, or every one.
    Reset {
        #[serde(default)]
        name: Option<String>,
    },
    /// Turn the camera (radians: around the vertical, up).
    Orbit { yaw: f32, pitch: f32 },
    /// The camera back where it started.
    Home,
    /// Draw frames of `side` × `side` pixels from the next on: what the
    /// inspector shows them at.
    Size { side: u32 },
    /// Pose the character of the animation tree previewed (`open` of a
    /// `.animation.toml`): where it is in it. The editor moves it on.
    Pose { state: okami_animation::tree::TreeState },
    /// What to show: output `output` (`rock.albedo`; none: as before),
    /// and in it node `node`'s value (a material drawn with it as its
    /// colour; a texture's node's textures, a card each); no node: the
    /// output.
    Show {
        #[serde(default)]
        output: Option<String>,
        #[serde(default)]
        node: Option<String>,
    },
    /// Every generator and function file of the content folder with changes
    /// not saved yet, as its editor has it, by path: shown now. One left
    /// out is as it's saved.
    Unsaved {
        #[serde(default)]
        files: BTreeMap<String, String>,
    },
    /// Anything this version doesn't know (ignored).
    #[serde(other)]
    Unknown,
}

/// A command and the preview it's for, by its tab.
#[derive(Debug, Clone, PartialEq)]
pub struct TabPreview {
    pub tab: String,
    pub command: PreviewCommand,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::{SceneCommand, TabCommand};

    #[test]
    fn a_previews_command_comes_in_its_tabs() {
        let line = r##"{"type":"preview","tab":"t3","command":{"type":"open","path":"a.gen.toml#rock.normal"}}"##;
        let command: TabCommand = serde_json::from_str(line).unwrap();
        let open = PreviewCommand::Open { path: "a.gen.toml#rock.normal".into() };
        assert_eq!(command, TabCommand { tab: "t3".into(), command: SceneCommand::Preview { command: open } });
        let newer = r#"{"type":"preview","tab":"t3","command":{"type":"dance"}}"#;
        let command: TabCommand = serde_json::from_str(newer).unwrap();
        assert_eq!(command.command, SceneCommand::Preview { command: PreviewCommand::Unknown });
    }
}
