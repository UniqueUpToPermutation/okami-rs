//! Weights: a file named `<name>.weights.ktx2`, painted in the scene editor: how much
//! of each layer there is on a terrain, and which layers ([`Weights`]).
//!
//! It's an ordinary KTX2 texture, compressed: every section's samples as the GPU has them
//! ([`Weights::texels`]), a channel each of its four layers. Beside the texels, as the format's own key/value data:
//!
//! - `okami.samples`: the terrain's samples across and down (`u32`s, little-endian);
//! - `okami.numbers`: which four layers each section has (four bytes each).
//!
//! The compiled file is the file, checked.

use std::collections::BTreeMap;

use glam::UVec2;
use serde::{Deserialize, Serialize};

use super::{ContentError, Importer, LoadContext, ktx};
use crate::{WEIGHTS_SIDE, Weights};

/// Weights: see the [module docs](self).
pub struct WeightsImporter;

/// Nothing to set.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WeightsParams {}

const SAMPLES: &str = "okami.samples";
const NUMBERS: &str = "okami.numbers";

/// The file of `weights`.
pub fn write_weights(weights: &Weights) -> Result<Vec<u8>, ContentError> {
    let size = weights.sections() * WEIGHTS_SIDE;
    let texels = weights.texels(UVec2::ZERO, weights.sections());
    let image = ktx::Rgba8 { width: size.x, height: size.y, srgb: false, levels: vec![texels.into_flattened()] };
    let metadata = BTreeMap::from([
        (NUMBERS.to_owned(), weights.numbers().flatten().collect()),
        (SAMPLES.to_owned(), weights.samples().to_array().iter().flat_map(|n| n.to_le_bytes()).collect()),
    ]);
    ktx::write_compressed(&image, &metadata)
}

/// The weights a file [`write_weights`] made has.
pub fn read_weights(file: &[u8]) -> Result<Weights, ContentError> {
    let (image, metadata) = ktx::read_with(file)?;
    let weights = (|| {
        let (across, down) = metadata.get(SAMPLES)?.split_first_chunk()?;
        let samples = UVec2::new(u32::from_le_bytes(*across), u32::from_le_bytes(down.try_into().ok()?));
        let weights = Weights::from_texels(samples, image.levels.first()?.as_chunks().0, metadata.get(NUMBERS)?.as_chunks().0)?;
        (weights.sections() * WEIGHTS_SIDE == UVec2::new(image.width, image.height)).then_some(weights)
    })();
    weights.ok_or_else(|| ContentError::Invalid("not a terrain's weights (the scene editor makes them, painting)".into()))
}

impl Importer for WeightsImporter {
    type Params = WeightsParams;
    type Asset = Weights;

    const KIND: &'static str = "weights";
    const CONFIG: &'static str = "weights.toml";
    const EXTENSIONS: &'static [&'static str] = &["weights.ktx2"];
    const OUTPUT: &'static str = "weights";
    const VERSION: u32 = 2;

    fn compile(source: &[u8], _params: &WeightsParams) -> Result<Vec<u8>, ContentError> {
        read_weights(source)?;
        Ok(source.to_vec())
    }

    fn load(compiled: &[u8], _cx: &LoadContext) -> Result<(Weights, ()), ContentError> {
        Ok((read_weights(compiled)?, ()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Tip, import::import};

    #[test]
    fn a_file_keeps_what_was_painted() {
        let mut weights = Weights::new(UVec2::new(513, 400)).unwrap();
        for (number, x) in [(7, 32.0), (3, 60.0), (2, 300.0)] {
            weights.paint(&Tip { middle: glam::Vec2::new(x, 100.0), radius: glam::Vec2::splat(30.0), softness: 1.0 }, number, 0.8);
        }
        let file = write_weights(&weights).unwrap();
        assert!(file.len() < 60_000, "{} bytes", file.len());
        let (back, ()) = import::<WeightsImporter>(&file, &WeightsParams::default(), &LoadContext::default()).unwrap();
        assert!(back == weights);
        assert!(write_weights(&back).unwrap() == file);
        // Anything else: no picture, cut short, another texture, no such ground.
        assert!(read_weights(b"no picture").is_err() && read_weights(&file[..file.len() / 2]).is_err());
        let image = ktx::Rgba8 { width: 9, height: 9, srgb: false, levels: vec![vec![255; 324]] };
        assert!(read_weights(&ktx::write(&image).unwrap()).is_err());
        let of = |samples: [u8; 8]| {
            let metadata = BTreeMap::from([(NUMBERS.to_owned(), vec![1, 0, 0, 0]), (SAMPLES.to_owned(), samples.to_vec())]);
            read_weights(&ktx::write_compressed(&image, &metadata).unwrap())
        };
        assert!(of([9, 0, 0, 0, 9, 0, 0, 0]).is_ok());
        assert!(of([255; 8]).is_err() && of([0; 8]).is_err() && of([10, 0, 0, 0, 9, 0, 0, 0]).is_err());
    }
}
