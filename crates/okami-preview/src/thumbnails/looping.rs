//! **Thumbnails that move**: what changes by itself (an effect, a material
//! reading the time) is kept as a short loop, an animated PNG: one file
//! like the others', which whoever can't play it shows the first frame of.

use image::{RgbaImage, imageops::FilterType};

use super::SIZE;
use crate::Image;

/// Frames a second of a loop.
pub const RATE: u16 = 12;
/// Frames of a loop: two seconds.
pub const FRAMES: usize = 24;
/// Frames recorded past a loop's end, blended into its beginning, so it
/// comes round without a jump.
pub const FADE: usize = 6;

/// A frame of one: a small picture.
pub type Frame = RgbaImage;

/// `image` made [`SIZE`] on its longer side.
pub fn small(image: &Image) -> Result<RgbaImage, String> {
    let rgba = RgbaImage::from_raw(image.width, image.height, image.pixels.clone())
        .ok_or("the image's size and its pixels don't agree")?;
    Ok(image::DynamicImage::ImageRgba8(rgba).resize(SIZE, SIZE, FilterType::Triangle).to_rgba8())
}

/// What's drawn before black (`dark`) and before white (`light`) cut out: the more of the background
/// shows through somewhere, the more the two differ there. (Worked out in light, as it was drawn.)
pub fn cut_out(dark: &Image, light: &Image) -> Image {
    let linear = |c: u8| {
        let c = f32::from(c) / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let screen = |c: f32| {
        let c = c.clamp(0.0, 1.0);
        ((if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 }) * 255.0).round() as u8
    };
    let mut pixels = dark.pixels.clone();
    for (out, light) in pixels.as_chunks_mut::<4>().0.iter_mut().zip(light.pixels.as_chunks::<4>().0) {
        let through = (0..3).map(|i| linear(light[i]) - linear(out[i])).sum::<f32>() / 3.0;
        let there = (1.0 - through).clamp(0.0, 1.0);
        *out = if there < 1.0 / 255.0 {
            [0; 4]
        } else {
            let color = [0, 1, 2].map(|i| screen(linear(out[i]) / there));
            [color[0], color[1], color[2], (there * 255.0).round() as u8]
        };
    }
    Image { pixels, ..dark.clone() }
}

/// A picture cut out ([`cut_out`]), made [`SIZE`]: what there is of it fills it.
pub fn small_cut(image: &Image) -> Result<RgbaImage, String> {
    let (width, height) = (image.width, image.height);
    let mut rgba = RgbaImage::from_raw(width, height, image.pixels.clone()).ok_or("the image's size and its pixels don't agree")?;
    // What there is: from its first column and row to past its last.
    let there = |p: &image::Rgba<u8>| p[3] > 8;
    let (mut from, mut to) = ((width, height), (0, 0));
    for (x, y, _) in rgba.enumerate_pixels().filter(|(.., p)| there(p)) {
        from = (from.0.min(x), from.1.min(y));
        to = (to.0.max(x + 1), to.1.max(y + 1));
    }
    if from.0 >= to.0 {
        return small(image);
    }
    // Colours weighed by how much there is, or nothing's black would darken the edges.
    for p in rgba.pixels_mut() {
        let a = u16::from(p[3]);
        (0..3).for_each(|i| p[i] = (u16::from(p[i]) * a / 255) as u8);
    }
    // A square round it, and a little air.
    let side = ((to.0 - from.0).max(to.1 - from.1) as f32 * 1.06).ceil() as u32;
    let mut square = RgbaImage::new(side, side);
    let (left, top) = ((side - (to.0 - from.0)) / 2, (side - (to.1 - from.1)) / 2);
    let piece = image::imageops::crop_imm(&rgba, from.0, from.1, to.0 - from.0, to.1 - from.1).to_image();
    image::imageops::replace(&mut square, &piece, i64::from(left), i64::from(top));
    let mut out = image::imageops::resize(&square, SIZE, SIZE, FilterType::Triangle);
    for p in out.pixels_mut() {
        let a = u16::from(p[3]).max(1);
        (0..3).for_each(|i| p[i] = (u16::from(p[i]) * 255 / a).min(255) as u8);
    }
    Ok(out)
}

/// Whether `frames` aren't all the same picture.
pub fn moves(frames: &[RgbaImage]) -> bool {
    frames.windows(2).any(|pair| pair[0] != pair[1])
}

/// `frames` (recorded at [`RATE`]) as one that comes round: the last `fade`
/// go into the first, which come after them.
pub fn come_round(mut frames: Vec<RgbaImage>, fade: usize) -> Vec<RgbaImage> {
    let fade = fade.min(frames.len() / 2);
    let after = frames.split_off(frames.len() - fade);
    for (k, (frame, past)) in frames.iter_mut().zip(&after).enumerate() {
        let new = (k + 1) as f32 / (fade + 1) as f32;
        for (to, from) in frame.iter_mut().zip(past.iter()) {
            *to = (f32::from(*from) + (f32::from(*to) - f32::from(*from)) * new).round() as u8;
        }
    }
    frames
}

/// `frames` as a PNG, animated (over and over) if there are several.
pub fn png(frames: &[RgbaImage]) -> Result<Vec<u8>, String> {
    let first = frames.first().ok_or("no frames")?;
    let error = |err: png::EncodingError| err.to_string();
    let mut bytes = Vec::new();
    let mut encoder = png::Encoder::new(&mut bytes, first.width(), first.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    if frames.len() > 1 {
        encoder.set_animated(frames.len() as u32, 0).map_err(error)?;
        encoder.set_frame_delay(1, RATE).map_err(error)?;
    }
    let mut writer = encoder.write_header().map_err(error)?;
    for frame in frames {
        writer.write_image_data(frame.as_raw()).map_err(error)?;
    }
    writer.finish().map_err(error)?;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grey(value: u8) -> RgbaImage {
        RgbaImage::from_pixel(4, 2, image::Rgba([value, value, value, 255]))
    }

    #[test]
    fn a_loop_comes_round_without_a_jump() {
        // Ever brighter: cut off, it would jump by 90.
        let frames: Vec<_> = (0..12).map(|k| grey(k * 10)).collect();
        assert!(moves(&frames) && !moves(&[grey(3), grey(3)]));
        let looped = come_round(frames, 4);
        let values: Vec<i32> = looped.iter().map(|f| i32::from(f.as_raw()[0])).collect();
        assert_eq!(values.len(), 8);
        let steps = values.iter().zip(values.iter().cycle().skip(1)).map(|(a, b)| (a - b).abs());
        assert!(steps.max().unwrap() <= 25, "{values:?}");
        assert!(come_round(vec![grey(1)], 4).len() == 1 && come_round(Vec::new(), 4).is_empty());
    }

    #[test]
    fn a_loop_is_a_png_anyone_reads() {
        use image::{AnimationDecoder as _, codecs::png::PngDecoder};
        let bytes = png(&[grey(10), grey(20), grey(30)]).unwrap();
        assert_eq!(image::load_from_memory(&bytes).unwrap().to_rgba8(), grey(10), "its first frame");
        let decoder = PngDecoder::new(std::io::Cursor::new(&bytes)).unwrap();
        assert!(decoder.is_apng().unwrap());
        assert_eq!(decoder.apng().unwrap().into_frames().count(), 3);
        let still = png(&[grey(10)]).unwrap();
        assert!(!PngDecoder::new(std::io::Cursor::new(&still)).unwrap().is_apng().unwrap());
        assert!(png(&[]).is_err());
    }
}
