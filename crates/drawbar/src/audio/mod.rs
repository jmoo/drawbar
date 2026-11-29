//! Playback of a WAV through the speakers, one voice at a time.
//!
//! Only the backend differs between targets: a `rodio` mixer on the desktop and Web Audio
//! buffer sources in a browser. Each opens an output and returns voices.

#[cfg(not(target_arch = "wasm32"))]
mod native;
#[cfg(not(target_arch = "wasm32"))]
use native::{Output, Voice};

#[cfg(target_arch = "wasm32")]
mod web;
#[cfg(target_arch = "wasm32")]
use web::{Output, Voice};

/// Which zone of which asset is sounding: the document's id, and the zone's index.
pub type Zone = (u64, usize);

/// A sample the player sounds: float, as a WAV of any encoding reads.
pub trait Sample: Copy {
    /// The sample in -1.0..1.0, the scale both backends mix at.
    fn level(self) -> f32;
}

impl Sample for f32 {
    fn level(self) -> f32 {
        self
    }
}

#[derive(Default)]
pub struct Player {
    output: Output,
    /// The one voice sounding, and the zone it sounds. Starting another replaces it.
    voice: Option<(Zone, Voice)>,
}

impl Player {
    /// Whether the voice is sounding `zone`.
    pub fn sounds(&self, zone: Zone) -> bool {
        self.sounding() == Some(zone)
    }

    /// The zone sounding, if any.
    pub fn sounding(&self) -> Option<Zone> {
        self.voice.as_ref().map(|(zone, _)| *zone)
    }

    /// Stop `zone` where it sounds, or start it at `rate` times the rate the backend was
    /// built for. `samples` are interleaved by channel.
    ///
    /// ⚠️ Nothing is marked as sounding until the backend accepts it: a device that
    /// refuses must not leave a Stop button over silence.
    pub fn toggle<S: Sample>(
        &mut self,
        zone: Zone,
        samples: &[S],
        channels: u16,
        rate: f32,
    ) -> Result<(), String> {
        if self.sounds(zone) {
            self.silence(zone);
            return Ok(());
        }
        self.play(zone, samples, channels, rate)
    }

    /// Sound `zone` at `rate` times its recorded pitch, replacing whatever was sounding.
    ///
    /// ⚠️ Not a toggle: it sounds even where `zone` is already playing.
    pub fn play<S: Sample>(
        &mut self,
        zone: Zone,
        samples: &[S],
        channels: u16,
        rate: f32,
    ) -> Result<(), String> {
        self.voice = None;
        let voice = self.output.play(samples, channels, rate)?;
        self.voice = Some((zone, voice));
        Ok(())
    }

    /// How far the voice on `zone` has played, in seconds of its samples at the rate they
    /// were started at, or none where it is not sounding.
    pub fn played(&self, zone: Zone) -> Option<f64> {
        self.voice
            .as_ref()
            .filter(|(held, _)| *held == zone)
            .map(|(_, voice)| voice.played())
    }

    /// Play `samples` on the voice on `zone` from `at` seconds of it on, in place of what
    /// it holds from there, at its clock and channels, without a break. False where no
    /// such voice sounds.
    pub fn splice<S: Sample>(
        &mut self,
        zone: Zone,
        at: f64,
        samples: &[S],
        channels: u16,
        rate: f32,
    ) -> Result<bool, String> {
        match self.voice.as_mut().filter(|(held, _)| *held == zone) {
            Some((_, voice)) => voice.splice(at, samples, channels, rate).map(|()| true),
            None => Ok(false),
        }
    }

    /// Stop the voice where it is sounding `zone`.
    pub fn silence(&mut self, zone: Zone) {
        if self.sounds(zone) {
            self.voice = None;
        }
    }

    pub fn stop(&mut self) {
        self.voice = None;
    }

    /// Drop the voice once it has finished, so its control reads Play again.
    ///
    /// Called once a frame while something sounds; the app also requests a repaint so
    /// the change shows without the pointer moving.
    pub fn settle(&mut self) {
        if self
            .voice
            .as_ref()
            .is_some_and(|(_, voice)| voice.finished())
        {
            self.voice = None;
        }
    }
}
