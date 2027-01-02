//! Density: a file named `<name>.density.ktx2`, painted in the scene editor: how much of each
//! kind of plant grows where on a terrain ([`Density`]).
//!
//! An ordinary KTX2 texture, compressed: the planes one under another, two side by side in a texel
//! (red and green the first's sample, high byte and low; blue and alpha the second's).
//! Beside the texels, as the format's own key/value data, `okami.plants`: how many planes (a `u32`, little-endian).
//!
//! The compiled file is the file, checked.

use std::collections::BTreeMap;

use glam::UVec2;
use okami_geometry::Heights;
use serde::{Deserialize, Serialize};

use super::{ContentError, Importer, LoadContext, ktx};
use crate::{Density, density::MAX_PLANTS};

/// Density: see the [module docs](self).
pub struct DensityImporter;

/// Nothing to set.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DensityParams {}

const PLANTS: &str = "okami.plants";

/// The file of `density`.
pub fn write_density(density: &Density) -> Result<Vec<u8>, ContentError> {
    let (size, planes) = (density.samples(), density.planes());
    // (A texture can't be empty: one without planes has a row of them, blank.)
    let mut texels = Vec::with_capacity(size.element_product() as usize * 4 * planes.len().div_ceil(2).max(1));
    for pair in 0..planes.len().div_ceil(2).max(1) {
        let of = |i: usize| planes.get(pair * 2 + i);
        for y in 0..size.y {
            for x in 0..size.x {
                texels.extend([of(0), of(1)].into_iter().flat_map(|p| p.map_or(0, |p| p.get(x, y)).to_be_bytes()));
            }
        }
    }
    let height = size.y * planes.len().div_ceil(2).max(1) as u32;
    let image = ktx::Rgba8 { width: size.x, height, srgb: false, levels: vec![texels] };
    ktx::write_compressed(&image, &BTreeMap::from([(PLANTS.to_owned(), (planes.len() as u32).to_le_bytes().to_vec())]))
}

/// The density a file [`write_density`] made has.
pub fn read_density(file: &[u8]) -> Result<Density, ContentError> {
    let (image, metadata) = ktx::read_with(file)?;
    let density = (|| {
        let count = u32::from_le_bytes(metadata.get(PLANTS)?[..].try_into().ok()?) as usize;
        let pairs = count.div_ceil(2).max(1);
        if count > MAX_PLANTS || !(image.height as usize).is_multiple_of(pairs) {
            return None;
        }
        let size = UVec2::new(image.width, image.height / pairs as u32);
        let (texels, _) = image.levels.first()?.as_chunks::<4>();
        let each = size.element_product() as usize;
        let planes = (0..count).map(|i| {
            let samples = texels.get(i / 2 * each..(i / 2 + 1) * each)?;
            let samples: Vec<u16> = samples.iter().map(|t| u16::from_be_bytes([t[i % 2 * 2], t[i % 2 * 2 + 1]])).collect();
            Heights::new(size.x, size.y, &samples)
        });
        Density::of(size, planes.collect::<Option<_>>()?)
    })();
    density.ok_or_else(|| ContentError::Invalid("not a terrain's plants (the scene editor makes them, painting)".into()))
}

impl Importer for DensityImporter {
    type Params = DensityParams;
    type Asset = Density;

    const KIND: &'static str = "density";
    const CONFIG: &'static str = "density.toml";
    const EXTENSIONS: &'static [&'static str] = &["density.ktx2"];
    const OUTPUT: &'static str = "density";
    const VERSION: u32 = 1;

    fn compile(source: &[u8], _params: &DensityParams) -> Result<Vec<u8>, ContentError> {
        read_density(source)?;
        Ok(source.to_vec())
    }

    fn load(compiled: &[u8], _cx: &LoadContext) -> Result<(Density, ()), ContentError> {
        Ok((read_density(compiled)?, ()))
    }
}

#[cfg(test)]
mod tests {
    use glam::Vec2;

    use super::*;
    use crate::Tip;

    #[test]
    fn a_file_keeps_what_was_painted() {
        let mut density = Density::new(UVec2::new(65, 40)).unwrap();
        for planes in 0..4 {
            let file = write_density(&density).unwrap();
            assert!(file.len() < 3000, "{} bytes", file.len());
            assert!(read_density(&file).unwrap() == density, "{planes}");
            assert!(read_density(&file[..file.len() / 2]).is_err());
            let tip = Tip { middle: Vec2::new(20.0 + planes as f32 * 9.0, 20.0), radius: Vec2::splat(7.0), softness: 1.0 };
            density.paint(planes, &tip, if planes == 1 { -0.3 } else { 0.4 });
        }
        // Another texture, no such number of planes.
        let image = ktx::Rgba8 { width: 9, height: 9, srgb: false, levels: vec![vec![255; 324]] };
        assert!(read_density(&ktx::write(&image).unwrap()).is_err());
        for count in [4u32, 99, u32::MAX] {
            let metadata = BTreeMap::from([(PLANTS.to_owned(), count.to_le_bytes().to_vec())]);
            assert!(read_density(&ktx::write_compressed(&image, &metadata).unwrap()).is_err(), "{count}");
        }
    }
}
