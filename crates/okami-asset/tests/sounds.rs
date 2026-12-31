//! Sound files of every kind but WAV (its tests are the importer's own):
//! `sounds/tone.*`, a quarter of a second of 441 Hz at 44100 Hz.

use okami_asset::import::sound::decode;

#[test]
fn compressed_sounds_decode_to_what_they_were() {
    let files: [(&str, &[u8]); 3] = [
        ("ogg", include_bytes!("sounds/tone.ogg")),
        ("mp3", include_bytes!("sounds/tone.mp3")),
        ("flac", include_bytes!("sounds/tone.flac")),
    ];
    for (kind, file) in files {
        let sound = decode(file).unwrap_or_else(|err| panic!("{kind}: {err}"));
        assert_eq!((sound.rate(), sound.channels().len()), (44_100, 1), "{kind}");
        // (An encoder may round to whole packets.)
        assert!((11_025..12_200).contains(&sound.frames()), "{kind}: {} frames", sound.frames());
        // It rises through 0 every 100 samples.
        let middle = &sound.channels()[0][2_000..10_000];
        let rises = middle.windows(2).filter(|w| w[0] <= 0.0 && w[1] > 0.0).count();
        assert!((79..=81).contains(&rises), "{kind}: {rises}");
        let peak = middle.iter().fold(0.0f32, |a, s| a.max(s.abs()));
        assert!((0.1..0.15).contains(&peak), "{kind}: {peak}");
    }
}
