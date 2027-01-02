//! Animation trees: `person.animation.toml` ([`okami_animation::tree`] says
//! what's in one). Compiling checks the file and keeps it; loading loads the
//! clips it names.

use okami_animation::tree::{Tree, TreeFile};
use serde::{Deserialize, Serialize};

use super::{ContentError, Importer, LoadContext};
use crate::AnimationTree;

/// Animation trees: see the [module docs](self).
pub struct AnimationImporter;

/// Nothing to set: the file says everything.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AnimationParams {}

fn read(bytes: &[u8]) -> Result<Tree, ContentError> {
    let text = std::str::from_utf8(bytes).map_err(|err| ContentError::Invalid(format!("not UTF-8: {err}")))?;
    let file: TreeFile = toml::from_str(text).map_err(|err| ContentError::Invalid(err.to_string()))?;
    file.build().map_err(ContentError::Invalid)
}

impl Importer for AnimationImporter {
    type Params = AnimationParams;
    type Asset = AnimationTree;

    const KIND: &'static str = "animation";
    const CONFIG: &'static str = "animations.toml";
    const EXTENSIONS: &'static [&'static str] = &["animation.toml"];
    const OUTPUT: &'static str = "animation";
    const VERSION: u32 = 1;

    fn compile(source: &[u8], _params: &AnimationParams) -> Result<Vec<u8>, ContentError> {
        read(source)?;
        Ok(source.to_vec())
    }

    fn load(compiled: &[u8], cx: &LoadContext) -> Result<(AnimationTree, ()), ContentError> {
        let tree = read(compiled)?;
        let clips = tree.clips.iter().map(|used| cx.load(&used.path)).collect::<Result<_, _>>()?;
        Ok((AnimationTree { tree, clips }, ()))
    }
}
