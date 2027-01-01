//! Heightmaps: a picture named `<name>.heightmap.png`, its grey the height
//! (black the lowest, white the highest), best 16 bits a pixel: 8 make
//! steps. (A picture of any other name is a texture.)
//!
//! The compiled file is the samples alone; the levels of detail are made
//! as it loads.

use serde::{Deserialize, Serialize};

use super::{ContentError, Importer, LoadContext};
use crate::{Heightmap, HeightmapData};

/// Heightmaps: see the [module docs](self).
pub struct HeightmapImporter;

/// Nothing to set: how high and wide it is, the `Terrain` says.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct HeightmapParams {}

/// What a compiled file begins with, then its width and height (`u32`) and
/// samples (`u16`), all little-endian.
const MAGIC: &[u8; 4] = b"OKHM";

impl Importer for HeightmapImporter {
    type Params = HeightmapParams;
    type Asset = Heightmap;

    const KIND: &'static str = "heightmap";
    const CONFIG: &'static str = "heightmaps.toml";
    const EXTENSIONS: &'static [&'static str] = &["heightmap.png"];
    const OUTPUT: &'static str = "heights";
    const VERSION: u32 = 1;

    fn compile(source: &[u8], _params: &HeightmapParams) -> Result<Vec<u8>, ContentError> {
        let image = image::load_from_memory(source).map_err(|err| ContentError::Invalid(err.to_string()))?.into_luma16();
        let map = Heightmap::new(image.width(), image.height(), image.into_raw()).map_err(ContentError::Invalid)?;
        let mut out = MAGIC.to_vec();
        let heights = map.heights();
        out.extend(heights.size().to_array().iter().flat_map(|n| n.to_le_bytes()));
        out.extend(heights.iter().flat_map(|h| h.to_le_bytes()));
        Ok(out)
    }

    fn load(compiled: &[u8], _cx: &LoadContext) -> Result<(Heightmap, HeightmapData), ContentError> {
        let map = read(compiled).ok_or_else(|| ContentError::Invalid("not a compiled heightmap".into()))?;
        let map = map.map_err(ContentError::Invalid)?;
        let data = map.data();
        Ok((map, data))
    }
}

fn read(compiled: &[u8]) -> Option<Result<Heightmap, String>> {
    let rest = compiled.strip_prefix(MAGIC)?;
    let (width, rest) = rest.split_first_chunk()?;
    let (height, rest) = rest.split_first_chunk()?;
    let heights = rest.as_chunks().0.iter().map(|h| u16::from_le_bytes(*h)).collect();
    Some(Heightmap::new(u32::from_le_bytes(*width), u32::from_le_bytes(*height), heights))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::import::import;

    #[test]
    fn a_grey_picture_keeps_its_16_bits() {
        let image = image::ImageBuffer::<image::Luma<u16>, _>::from_fn(5, 3, |x, y| image::Luma([(x * 1001 + y * 7) as u16]));
        let mut bytes = Vec::new();
        image.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png).unwrap();
        let (map, data) = import::<HeightmapImporter>(&bytes, &HeightmapParams::default(), &LoadContext::default()).unwrap();
        assert_eq!((map.heights().size().to_array(), map.heights().get(1, 1)), ([5, 3], 1008));
        assert_eq!(data, map.data());
        assert!(HeightmapImporter::compile(b"no picture", &HeightmapParams::default()).is_err());
        assert!(HeightmapImporter::load(b"OKHM\x02\0", &LoadContext::default()).is_err());
    }
}
