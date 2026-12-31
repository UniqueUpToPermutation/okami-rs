//! Decoded sound.

/// A whole sound, decoded: every sample of it in memory, ready to play.
#[derive(Clone, PartialEq, Default)]
pub struct SoundSamples {
    rate: u32,
    channels: Vec<Vec<f32>>,
}

impl SoundSamples {
    /// `channels`: one list of samples (-1 to 1) each, equally long: one
    /// (mono) or two (left, right). `rate`: how many a second.
    pub fn new(rate: u32, channels: Vec<Vec<f32>>) -> Result<Self, String> {
        if rate == 0 {
            return Err("a sound's sample rate can't be 0".into());
        }
        if !(1..=2).contains(&channels.len()) {
            return Err(format!("a sound has one channel or two, not {}", channels.len()));
        }
        if channels.iter().any(|c| c.len() != channels[0].len()) {
            return Err("a sound's channels must be equally long".into());
        }
        Ok(Self { rate, channels })
    }

    /// Frames (samples per channel) a second.
    pub fn rate(&self) -> u32 {
        self.rate
    }

    /// One channel's samples each; one or two.
    pub fn channels(&self) -> &[Vec<f32>] {
        &self.channels
    }

    /// How many samples each channel has.
    pub fn frames(&self) -> usize {
        self.channels.first().map_or(0, Vec::len)
    }

    /// How long it lasts.
    pub fn seconds(&self) -> f64 {
        self.frames() as f64 / f64::from(self.rate.max(1))
    }

    /// Left and right at frame `i` (the same for a mono sound); silence past its end.
    pub fn frame(&self, i: usize) -> [f32; 2] {
        let at = |c: &Vec<f32>| c.get(i).copied().unwrap_or(0.0);
        match self.channels.as_slice() {
            [mono] => [at(mono); 2],
            [left, right, ..] => [at(left), at(right)],
            [] => [0.0; 2],
        }
    }
}

/// Its size, not its samples.
impl std::fmt::Debug for SoundSamples {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SoundSamples({} Hz, {} channels, {:.2} s)", self.rate, self.channels.len(), self.seconds())
    }
}
