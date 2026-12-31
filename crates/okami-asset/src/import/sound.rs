//! Sounds: `wav`, `ogg` (Vorbis), `mp3` and `flac` files, decoded when
//! content is built, so a game needs no decoder. Compiled, a sound is a
//! short header, then its samples as 16-bit numbers, the channels
//! interleaved; loading it reads them all into memory.
//!
//! ```toml
//! # sounds.toml (a folder's defaults) or name.wav.toml (one file's)
//! mono = false   # mix it down to one channel: half the memory; all a listener filter hears anyway
//! ```

use std::{io::Cursor, sync::Arc};

use okami_core::SoundSamples;
use serde::{Deserialize, Serialize};
use symphonia::core::{
    audio::SampleBuffer, codecs::DecoderOptions, errors::Error, formats::FormatOptions, io::MediaSourceStream, meta::MetadataOptions,
    probe::Hint,
};

use super::{ContentError, Importer, LoadContext};
use crate::SoundClip;

/// A compiled sound's first bytes; then its rate and its channels (`u32`
/// each), then the samples (`i16`), all little-endian.
const MAGIC: &[u8; 8] = b"okamisnd";
const HEADER: usize = 16;

/// Sounds: see the [module docs](self).
pub struct SoundImporter;

/// How a sound is compiled.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SoundParams {
    /// Mix it down to one channel.
    pub mono: bool,
}

impl Importer for SoundImporter {
    type Params = SoundParams;
    type Asset = SoundClip;

    const KIND: &'static str = "sound";
    const CONFIG: &'static str = "sounds.toml";
    const EXTENSIONS: &'static [&'static str] = &["wav", "ogg", "mp3", "flac"];
    const OUTPUT: &'static str = "sound";
    const VERSION: u32 = 1;

    fn compile(source: &[u8], params: &SoundParams) -> Result<Vec<u8>, ContentError> {
        let sound = decode(source)?;
        let channels = if params.mono { 1 } else { sound.channels().len() };
        let mut out = Vec::with_capacity(HEADER + sound.frames() * channels * 2);
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&sound.rate().to_le_bytes());
        out.extend_from_slice(&(channels as u32).to_le_bytes());
        let mut write = |sample: f32| out.extend_from_slice(&((sample.clamp(-1.0, 1.0) * 32767.0).round() as i16).to_le_bytes());
        for i in 0..sound.frames() {
            let [left, right] = sound.frame(i);
            if channels == 1 {
                write((left + right) * 0.5);
            } else {
                write(left);
                write(right);
            }
        }
        Ok(out)
    }

    fn load(compiled: &[u8], _cx: &LoadContext) -> Result<(SoundClip, ()), ContentError> {
        let broken = || ContentError::Invalid("not a compiled sound".into());
        let number = |at: usize| Some(u32::from_le_bytes(compiled.get(at..at + 4)?.try_into().ok()?));
        if !compiled.starts_with(MAGIC) {
            return Err(broken());
        }
        let (rate, count) = (number(8).ok_or_else(broken)?, number(12).ok_or_else(broken)? as usize);
        let bytes = &compiled[HEADER..];
        if !(1..=2).contains(&count) || !bytes.len().is_multiple_of(2 * count) {
            return Err(broken());
        }
        let mut channels = vec![Vec::with_capacity(bytes.len() / (2 * count)); count];
        for (i, sample) in bytes.as_chunks::<2>().0.iter().enumerate() {
            channels[i % count].push(f32::from(i16::from_le_bytes(*sample)) / 32767.0);
        }
        let samples = SoundSamples::new(rate, channels).map_err(ContentError::Invalid)?;
        Ok((SoundClip { samples: Arc::new(samples) }, ()))
    }
}

/// A sound file's samples. What it is, is told by its bytes, not its name.
pub fn decode(source: &[u8]) -> Result<SoundSamples, ContentError> {
    let invalid = |err: Error| ContentError::Invalid(format!("not a sound that can be read: {err}"));
    let stream = MediaSourceStream::new(Box::new(Cursor::new(source.to_vec())), Default::default());
    // Gapless: without the silence an encoder put around it, which a loop would stumble over.
    let options = FormatOptions { enable_gapless: true, ..Default::default() };
    let probed = symphonia::default::get_probe().format(&Hint::new(), stream, &options, &MetadataOptions::default()).map_err(invalid)?;
    let mut format = probed.format;
    let track = format.default_track().ok_or_else(|| ContentError::Invalid("a file with no sound in it".into()))?;
    let id = track.id;
    let mut decoder = symphonia::default::get_codecs().make(&track.codec_params, &DecoderOptions::default()).map_err(invalid)?;

    let mut rate = 0;
    let mut channels: Vec<Vec<f32>> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            // How the end of a file is told.
            Err(Error::IoError(err)) if err.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(err) => return Err(invalid(err)),
        };
        if packet.track_id() != id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            // A damaged piece: the rest still plays.
            Err(Error::DecodeError(_)) => continue,
            Err(err) => return Err(invalid(err)),
        };
        let spec = *decoded.spec();
        let count = spec.channels.count();
        if channels.is_empty() {
            if !(1..=2).contains(&count) {
                return Err(ContentError::Invalid(format!("a sound has one channel or two, not {count}")));
            }
            rate = spec.rate;
            channels = vec![Vec::new(); count];
        } else if count != channels.len() || spec.rate != rate {
            return Err(ContentError::Invalid("its channels or sample rate change on the way".into()));
        }
        let mut samples = SampleBuffer::<f32>::new(decoded.capacity() as u64, spec);
        samples.copy_interleaved_ref(decoded);
        for frame in samples.samples().chunks_exact(count) {
            channels.iter_mut().zip(frame).for_each(|(channel, sample)| channel.push(*sample));
        }
    }
    if channels.first().is_none_or(Vec::is_empty) {
        return Err(ContentError::Invalid("a sound with nothing in it".into()));
    }
    SoundSamples::new(rate, channels).map_err(ContentError::Invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 16-bit WAV file.
    fn wav(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
        let bytes: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut out = b"RIFF".to_vec();
        out.extend((36 + bytes.len() as u32).to_le_bytes());
        out.extend(b"WAVEfmt ");
        out.extend(16u32.to_le_bytes());
        out.extend(1u16.to_le_bytes());
        out.extend(channels.to_le_bytes());
        out.extend(rate.to_le_bytes());
        out.extend((rate * u32::from(channels) * 2).to_le_bytes());
        out.extend((channels * 2).to_le_bytes());
        out.extend(16u16.to_le_bytes());
        out.extend(b"data");
        out.extend((bytes.len() as u32).to_le_bytes());
        out.extend(bytes);
        out
    }

    fn through(source: &[u8], params: &SoundParams) -> Arc<SoundSamples> {
        let compiled = SoundImporter::compile(source, params).unwrap();
        SoundImporter::load(&compiled, &LoadContext::new(crate::Registry::new())).unwrap().0.samples
    }

    #[test]
    fn a_wav_file_comes_through() {
        let source = wav(22_050, 2, &[0, 16384, -16384, 32767, 8192, 0]);
        let sound = through(&source, &SoundParams::default());
        assert_eq!((sound.rate(), sound.channels().len(), sound.frames()), (22_050, 2, 3));
        let near = |a: f32, b: f32| (a - b).abs() < 1e-3;
        assert!(near(sound.frame(0)[1], 0.5) && near(sound.frame(1)[0], -0.5) && near(sound.frame(1)[1], 1.0), "{:?}", sound.channels());
        let mono = through(&source, &SoundParams { mono: true });
        assert_eq!(mono.channels().len(), 1);
        assert!(near(mono.frame(0)[0], 0.25) && near(mono.frame(1)[0], 0.25));
    }

    #[test]
    fn what_isnt_a_sound_is_an_error() {
        assert!(SoundImporter::compile(b"hello", &SoundParams::default()).is_err());
        assert!(SoundImporter::compile(&wav(48_000, 1, &[]), &SoundParams::default()).is_err());
        let cx = LoadContext::new(crate::Registry::new());
        for bytes in [&b"okamisnd"[..], b"okamisnd\x01\0\0\0\x02\0\0\0\0\0", b"nothing"] {
            assert!(SoundImporter::load(bytes, &cx).is_err());
        }
    }
}
