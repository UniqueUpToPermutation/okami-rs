//! Weights: a picture named `<name>.weights.png`, painted in the scene editor: how much
//! of each layer there is on a terrain, and which layers ([`Weights::to_picture`]).
//!
//! The compiled file is the picture, its size before it.

use glam::UVec2;
use serde::{Deserialize, Serialize};

use super::{ContentError, Importer, LoadContext};
use crate::Weights;

/// Weights: see the [module docs](self).
pub struct WeightsImporter;

/// Nothing to set.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WeightsParams {}

/// What a compiled file begins with, then its width and height (`u32`,
/// little-endian) and pixels (RGB).
const MAGIC: &[u8; 4] = b"OKWT";

impl Importer for WeightsImporter {
    type Params = WeightsParams;
    type Asset = Weights;

    const KIND: &'static str = "weights";
    const CONFIG: &'static str = "weights.toml";
    const EXTENSIONS: &'static [&'static str] = &["weights.png"];
    const OUTPUT: &'static str = "weights";
    const VERSION: u32 = 1;

    fn compile(source: &[u8], _params: &WeightsParams) -> Result<Vec<u8>, ContentError> {
        let image = image::load_from_memory(source).map_err(|err| ContentError::Invalid(err.to_string()))?.into_rgb8();
        let size = UVec2::new(image.width(), image.height());
        Weights::from_picture(size, image.as_raw()).map_err(ContentError::Invalid)?;
        let mut out = MAGIC.to_vec();
        out.extend(size.to_array().iter().flat_map(|n| n.to_le_bytes()));
        out.extend(image.into_raw());
        Ok(out)
    }

    fn load(compiled: &[u8], _cx: &LoadContext) -> Result<(Weights, ()), ContentError> {
        let parts = compiled.strip_prefix(MAGIC).and_then(|rest| {
            let (width, rest) = rest.split_first_chunk()?;
            let (height, pixels) = rest.split_first_chunk()?;
            Some((UVec2::new(u32::from_le_bytes(*width), u32::from_le_bytes(*height)), pixels))
        });
        let (size, pixels) = parts.ok_or_else(|| ContentError::Invalid("not compiled weights".into()))?;
        // (A file cut short may say any size.)
        if u128::from(size.x) * u128::from(size.y) * 3 != pixels.len() as u128 {
            return Err(ContentError::Invalid("compiled weights cut short".into()));
        }
        Ok((Weights::from_picture(size, pixels).map_err(ContentError::Invalid)?, ()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Tip, import::import};

    #[test]
    fn a_picture_keeps_what_was_painted() {
        let mut weights = Weights::new(UVec2::new(50, 40)).unwrap();
        weights.paint(&Tip { middle: glam::Vec2::new(32.0, 20.0), radius: glam::Vec2::splat(9.0), softness: 1.0 }, 7, 0.8);
        let (size, pixels) = weights.to_picture();
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_raw(size.x, size.y, pixels).unwrap().write_to(&mut png, image::ImageFormat::Png).unwrap();
        let (back, ()) = import::<WeightsImporter>(png.get_ref(), &WeightsParams::default(), &LoadContext::default()).unwrap();
        assert_eq!(back, weights);
        assert!(WeightsImporter::compile(b"no picture", &WeightsParams::default()).is_err());
        assert!(WeightsImporter::load(b"OKWT\xff\xff\xff\xff\xff\xff\xff\xff", &LoadContext::default()).is_err());
    }
}
