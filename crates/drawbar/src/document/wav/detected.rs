//! Detect on a take: its loud action, the search it runs, and the question it asks
//! before it replaces a take's regions.

use super::*;

/// The take's loud action: Detect, which marks its samples in place of its regions.
pub(in crate::document) fn detect_loud(state: &State) -> crate::document::header::Loud {
    use crate::document::header::{Click, Loud, Tone};
    let ready = Loud {
        label: "Detect".to_string(),
        short: "Detect".to_string(),
        glyph: crate::icon::Glyph::Search,
        tone: Tone::Ready,
        hint: String::new(),
        click: Click::Detect,
    };
    if state.detect.running() {
        return Loud {
            label: "Detecting…".to_string(),
            short: "Detecting…".to_string(),
            tone: Tone::Idle,
            hint: String::new(),
            click: Click::Nothing,
            ..ready
        };
    }
    if state.audio().is_none() {
        return Loud {
            tone: Tone::Idle,
            hint: "The WAV could not be read".to_string(),
            click: Click::Nothing,
            ..ready
        };
    }
    ready
}

/// Detect on a take: the too-quiet limit it uses, the search running, and what the last
/// one found.
pub struct Detect {
    /// A hit standing this little over the floor is skipped, in dB.
    pub limit: f64,
    /// The search running, the [`audition::print`] of the audio it searches and the
    /// limit it was given.
    pub(super) running: Option<(crate::work::Job<crate::work::Detected>, u64, f64)>,
    /// What the last search found, with the limit it was given, or why it found nothing.
    pub found: Option<Result<(crate::work::Detected, f64), String>>,
    /// Whether Detect waits for the user to confirm it may replace the take's regions.
    pub(super) asking: bool,
    /// Whether the take is one of a session's WAVs of one note each: a hit added finds its
    /// key-up only where a damper fell.
    pub(in crate::document) one_note: bool,
}

/// Ask whether Detect may replace every region and loop `wav` marks: none yet while the
/// question waits.
pub(crate) fn ask_replace(ctx: &egui::Context, wav: &str) -> Option<bool> {
    let mut answer = None;
    egui::Modal::new(egui::Id::new("detect_confirm"))
        .frame(crate::sheet::frame(&ctx.style().visuals))
        .show(ctx, |ui| {
            ui.set_width(crate::sheet::width(ui.ctx(), 440.0));
            ui.add_space(crate::sheet::GAP * 4.0);
            crate::sheet::section(ui, |ui| {
                let said = format!("Replace all hits, regions and loops in “{wav}”?");
                ui.add(egui::Label::new(egui::RichText::new(said).strong()).wrap());
            });
            crate::sheet::foot(
                ui,
                |_| {},
                |ui| {
                    // Right to left: the replacement at the far right, Cancel at the left.
                    if crate::sheet::primary(ui, None, "Replace hits, regions and loops").clicked()
                    {
                        answer = Some(true);
                    }
                    if crate::sheet::secondary(ui, None, "Cancel").clicked() {
                        answer = Some(false);
                    }
                },
            );
            if ui.input(|input| input.key_pressed(egui::Key::Escape)) {
                answer = Some(false);
            }
        });
    answer
}

impl Default for Detect {
    fn default() -> Detect {
        Detect {
            limit: drawbar_format::take::plan::MIN_SNR_DB,
            running: None,
            found: None,
            asking: false,
            one_note: false,
        }
    }
}

impl Detect {
    /// Whether a search is running.
    pub fn running(&self) -> bool {
        self.running.is_some()
    }

    /// Start finding the samples of `audio`, unless a search is running.
    pub fn start(&mut self, ctx: &egui::Context, audio: &Audio) {
        if self.running.is_none() {
            let work = crate::work::FindHits::of(audio, self.limit);
            let job = crate::work::hand(ctx, work);
            self.running = Some((job, audition::print(audio), self.limit));
            self.found = None;
        }
    }

    /// Let go of the search running, whose answer is for bytes the take no longer holds.
    pub fn stop(&mut self) {
        self.running = None;
    }

    /// Take what the search found, once it has, as the set that marks it, where the take
    /// still holds the `audio` it searched: a result for audio since changed, as by a
    /// gain or Revert, is let go.
    pub fn follow(&mut self, sets: &mut Sets, name: &str, audio: Option<&Audio>) {
        let Some((job, searched, limit)) = &self.running else {
            return;
        };
        let (searched, limit) = (*searched, *limit);
        let found = match job.poll() {
            crate::work::Answer::Running => return,
            crate::work::Answer::Answered(found) => found,
            crate::work::Answer::Died => {
                self.found = Some(Err(job.died("Detect")));
                self.running = None;
                return;
            }
        };
        self.running = None;
        if audio.map(audition::print) != Some(searched) {
            self.found = Some(Err(format!("{name} changed. Run Detect again.")));
            return;
        }
        if found.kept > 0 {
            sets.push((DETECTED.to_string(), found.value.clone()));
        }
        self.found = Some(Ok((found, limit)));
    }

    /// What the last search found, in words; nothing while one runs, as Detect's button
    /// says so.
    pub fn said(&self) -> Option<String> {
        if self.running() {
            return None;
        }
        Some(match self.found.as_ref()? {
            Err(why) => why.clone(),
            Ok((found, limit)) => said(found, *limit),
        })
    }
}

/// What Detect found, under a too-quiet `limit`, as its line says it.
pub(crate) fn said(found: &crate::work::Detected, limit: f64) -> String {
    let skipped = |n: usize| format!("{n} skipped, {limit:.0} dB or less over noise");
    match (found.kept, found.too_quiet) {
        (0, 0) => "No hits found".to_string(),
        (0, quiet) => skipped(quiet),
        _ => format!(
            "{} of {}{}",
            crate::strings::counted(found.kept, "hit", "hits"),
            crate::strings::counted(found.notes, "note", "notes"),
            match found.too_quiet {
                0 => String::new(),
                n => format!(" · {}", skipped(n)),
            }
        ),
    }
}
