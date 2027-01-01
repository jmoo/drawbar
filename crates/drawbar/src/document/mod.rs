//! The document: one view of one asset.
//!
//! An edit lands on the tab's working copy as soon as it is made: the field is set, the
//! body re-encoded and the bytes re-checked, and the asset shows as unsaved. Nothing on
//! the instrument changes until the header's Send. Revert restores the bytes the asset was
//! last saved as; there is no other undo.

use drawbar_format::fields::Field;
use drawbar_format::formats::nsmp::codec;
use drawbar_usb::{Location, ObjectClass};
use eframe::egui;

use crate::device::Device;
use crate::fields;
use crate::log::Log;
use crate::queue::Queue;
use crate::rewrite::Edit;
use crate::strings;
use crate::workspace::{Cause, LocalEntity, VerifyState, Working, Workspace};

mod adding;
mod advanced;
pub(crate) mod audition;
pub mod capability;
pub mod controls;
mod field;
mod header;
pub(crate) use header::skip_hits;
pub(crate) use header::PASSES;
mod hit;
pub mod keys;
pub(crate) mod overview;
pub(crate) mod panel;
pub(crate) mod piano;
mod project;
pub(crate) mod sample;
pub(crate) mod setlist;
mod table;
mod take;
pub(crate) mod text;
mod verbatim;
pub(crate) mod wav;

use advanced::Advanced;
use controls::{Ctx, Sets};

pub(crate) use header::action;
pub use header::{Cell, Click, Extras, Face, Ink, Loud, SizeLine, Stage, StateLine, Tone};
pub use sample::{note_field, note_picker};

/// The body's scroll id. See [`crate::tabs::SCROLL`].
pub const SCROLL: &str = "document_body";

/// The id the body's `Ui` is salted with, so the scroll region inside it keeps an id that
/// does not depend on how many widgets were drawn before it.
pub const PAGE: &str = "document_page";

/// The body's margin inside the central panel. The header is full bleed and has none.
const BODY_MARGIN: f32 = 8.0;

/// The kind of document, which decides its body, the faces it offers, its header, and
/// what an edit to it produces.
///
/// ⚠️ Decided once per frame by an exhaustive match on [`drawbar_format::Entity`], so a
/// family the library adds fails to compile here until it is given a shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Shape {
    /// A body whose fields the generated registry declares.
    Fields,
    /// An Electro 5 set list, which holds only references to four programs.
    SetList,
    Sample,
    Project,
    /// An `npno` piano library. Edits are kept as a plan so the library's bytes are not
    /// copied for each edit.
    Piano,
    /// Undecoded bytes that are text, edited as text.
    Text,
    /// A body no registry describes, kept byte for byte.
    Verbatim,
    /// A WAV: its waveform, audition, and gain.
    Wav,
    /// Bytes that did not decode.
    Undecoded,
}

/// One asset and its shape, kept together so that no frame draws one asset's body with
/// another's shape.
#[derive(Clone, Copy)]
struct Asset<'a> {
    entity: &'a LocalEntity,
    shape: Shape,
}

impl<'a> Asset<'a> {
    fn of(entity: &'a LocalEntity) -> Asset<'a> {
        Asset {
            entity,
            shape: shape(entity),
        }
    }

    fn decoded(&self) -> Option<&'a drawbar_format::Entity> {
        self.entity.entity.as_deref()
    }
}

fn shape(entity: &LocalEntity) -> Shape {
    use drawbar_format::Entity as E;

    match entity.indexed() {
        Some(crate::ondisk::Index::Piano(_)) => return Shape::Piano,
        Some(crate::ondisk::Index::Sample(_)) => return Shape::Sample,
        None => {}
    }
    let Some(decoded) = entity.entity.as_deref() else {
        return match crate::browser::Kind::of(entity) {
            crate::browser::Kind::Wav => Shape::Wav,
            crate::browser::Kind::Text => Shape::Text,
            _ => Shape::Undecoded,
        };
    };
    match decoded {
        E::Sample(_) => Shape::Sample,
        E::SampleProject(_) => Shape::Project,
        E::Piano(_) => Shape::Piano,
        E::Song(_) => match fields::is_set_list(decoded) {
            true => Shape::SetList,
            false => Shape::Verbatim,
        },
        // ⚠️ A Stage Classic piano library is not a `Shape::Piano`. Only `npno` decodes
        // into strokes; the others are containers over a body this app keeps unchanged.
        E::Bundle(_)
        | E::Cne3(_)
        | E::Live(_)
        | E::Midi(_)
        | E::OrganPreset(_)
        | E::Performance(_)
        | E::PianoLibrary(_)
        | E::PianoPreset(_)
        | E::PipeLibrary(_)
        | E::Program(_)
        | E::Settings(_)
        | E::Synth(_)
        | E::Sysex(_) => match fields::has_registry(decoded) {
            true => Shape::Fields,
            false => Shape::Verbatim,
        },
    }
}

/// The window state a document reads.
pub struct Around<'a> {
    pub queue: &'a Queue,
    pub sync: &'a crate::bring::Rows,
    pub builds: &'a crate::builds::Builds,
    pub folders: &'a crate::folders::Folders,
}

/// What a document's frame asked the app for.
#[derive(Default)]
pub struct Wants {
    /// Whether the header asked to send the document to a slot the user picks.
    pub pick: bool,
    /// Whether the header asked to save the document.
    pub save: bool,
    /// The slot the header asked the panel to play.
    pub load: Option<(ObjectClass, Location)>,
    /// The banner's offer to put a view of a slot on this computer.
    pub keep: bool,
    /// The header's build of this project.
    pub build: bool,
    /// The header's Sync of this document.
    pub sync: bool,
    /// An item a body asked to open, such as the program a set list entry points at.
    /// The browser opens it.
    pub open: Option<crate::browser::Item>,
    /// The name the asset's name box settled on. The browser renames the asset.
    ///
    /// ⚠️ Never by reopening the document, which would discard everything else it keeps.
    pub rename: Option<String>,
}

/// Requests from the Basic face that cannot run while the asset is borrowed for drawing:
/// audio, or a new asset made from this one.
#[derive(Clone, Copy)]
enum Asked {
    /// Play the open WAV, or stop it.
    Audition,
    /// Play the open take's picked sample as the instrument will, as its controls ask.
    Hear(audition::Ask),
    /// The header's Export, offered by a body with nothing to edit.
    Export,
    Open(crate::browser::Item),
}

/// The state one open document keeps between frames.
///
/// ⚠️ Switching to another asset replaces all of it, so no half-typed value follows the
/// user into the next tab.
struct Opened {
    /// The asset this is open on.
    id: u64,
    /// Per-field legal values and controls, cached as they are drawn. See [`Ctx`].
    ctx: Ctx,
    /// The header's name box, so a half-typed name survives a frame, and the piano's
    /// variant box beside it.
    name: String,
    variant: String,
    /// The path boxes for a project's audio files, by file id, kept for the same reason.
    paths: std::collections::HashMap<u32, String>,
    /// The stamp and the names a save writes that the boxes were filled from.
    filled: (u64, (Option<String>, Option<String>)),
    /// The last refusal message.
    error: Option<String>,
    /// A WAV's read and gain.
    wav: Option<wav::State>,
    /// What the instrument editor keeps between frames: the open zone and the folded key
    /// table. Never an edit: edits go to the working copy immediately.
    sample: sample::State,
    /// What the field document keeps between frames: the morph lens, where the reader
    /// is, and the two decodes a pending count is measured across. Never an edit.
    fields: field::State,
    /// What the set list editor keeps: the half-typed address boxes and whether a
    /// reorder has been made.
    list: setlist::State,
    /// What the note editor keeps between frames: the words in its box.
    text: text::State,
    /// Where a project's WAVs are in the library.
    wavs: project::Located,
}

impl Opened {
    /// Open a document on `asset`.
    ///
    /// ⚠️ Reading a WAV copies every sample, so it happens once here and never per
    /// frame.
    ///
    /// A WAV left for another tab comes back as `parked`, with its view, its pick and
    /// the noise found for it.
    fn new(
        asset: Asset<'_>,
        view: bool,
        renaming: (Option<String>, Option<String>),
        parked: Option<wav::State>,
    ) -> Opened {
        let entity = asset.entity;
        let filled = (entity.stamp, renaming.clone());
        let (name, variant) = header::boxes(entity, asset.shape, view, renaming);
        Opened {
            id: entity.id,
            ctx: Ctx::default(),
            name,
            variant,
            paths: std::collections::HashMap::new(),
            filled,
            error: None,
            wav: match asset.shape {
                Shape::Wav => Some(parked.unwrap_or_else(|| wav::State::new(entity, None))),
                Shape::Fields
                | Shape::SetList
                | Shape::Sample
                | Shape::Project
                | Shape::Piano
                | Shape::Text
                | Shape::Verbatim
                | Shape::Undecoded => None,
            },
            sample: sample::State::default(),
            fields: field::State::default(),
            list: setlist::State::default(),
            text: text::State::default(),
            wavs: project::Located::default(),
        }
    }

    /// Fill the boxes again, and let go of the last refusal, where the content they were
    /// filled from has moved.
    fn fill(&mut self, asset: Asset<'_>, view: bool, renaming: &(Option<String>, Option<String>)) {
        if self.filled.0 == asset.entity.stamp && self.filled.1 == *renaming {
            return;
        }
        self.filled = (asset.entity.stamp, renaming.clone());
        (self.name, self.variant) =
            header::boxes(asset.entity, asset.shape, view, renaming.clone());
        self.paths.clear();
        self.error = None;
    }
}

#[derive(Default)]
pub struct Document {
    /// The open document's state, including which asset it is on.
    open: Option<Opened>,
    /// Which face each document was left on.
    views: std::collections::HashMap<u64, Face>,
    /// The WAV documents left for another tab, so their view, their pick and the noise
    /// found for them outlive the switch. Only those still in a tab are kept; see
    /// [`Document::keep_wavs`].
    parked: std::collections::HashMap<u64, wav::State>,
    /// The Advanced table's filter and selected cell. One table serves every tab; see
    /// [`Advanced::leave`].
    advanced: Advanced,
    /// The sounding WAV, and the audio backend that plays it.
    player: crate::audio::Player,
    /// Edits the open document's cards in the dock asked for, applied with its own.
    pub(crate) docked: Sets,
    /// The piano library's plan, and the facts it is based on.
    ///
    /// ⚠️ Not tied to one document. An apply runs on its own thread, and the acts it
    /// holds may come back after the tab that started it has closed. See
    /// [`Document::settle`].
    piano: piano::State,
    /// The edits of sample instruments resting in their files.
    samples: sample::Edits,
    /// Acts waiting for the edits of assets resting in their files to be saved into
    /// those files.
    saving: Vec<Saving>,
    /// Whether the document is a WAV shown under its session's overview: the session's own
    /// row then holds Detect and Build, and the WAV shows its picked hit's editor alone.
    pub(crate) in_session: bool,
    /// In a session, the hits its other WAVs mark, each with the file name of the WAV that
    /// marks it, so a hit is not named as one of them.
    pub(crate) taken: Vec<(overview::Hit, String)>,
    /// In a session, whether its held notes decay, as its row says.
    pub(crate) decays: Option<bool>,
    /// In a session, the releases its other WAVs mark, each with the WAV marking it, by id.
    pub(crate) releases: Vec<(overview::Hit, u64)>,
    /// In a session, how far under its root's loudest attack the build plays each release
    /// of it in a WAV that does not mark its attack, by hit and WAV id.
    pub(crate) release_unders: Vec<((overview::Hit, u64), f64)>,
    /// A pick the overview asked of a WAV, applied once that WAV is open.
    picking: Option<(u64, overview::Pick)>,
}

/// An act waiting for edits to be saved: each asset it carries that held one, with the
/// [`crate::ondisk::OnDisk::serial`] of the file it rested in as the act began.
struct Saving {
    files: Vec<(u64, u64)>,
    /// Every asset the act carries.
    carried: Vec<u64>,
    act: crate::browser::Act,
}

impl Document {
    /// Which way the open WAV of a session stepped past its first or last hit, once.
    pub fn take_step(&mut self) -> Option<bool> {
        self.open.as_mut()?.wav.as_mut()?.stepped.take()
    }

    /// The hit the WAV `id` has picked, where it is the document open.
    pub fn hit_of(&self, id: u64) -> Option<overview::Hit> {
        let open = self.open.as_ref().filter(|open| open.id == id)?;
        open.wav.as_ref()?.view.picked
    }

    /// Whether the picked hit's note or layer box holds a name being typed, or one left
    /// refused, in the WAV `id` where it is the document open: Escape cancels it.
    pub fn names_hit(&self, id: u64) -> bool {
        (self.open.as_ref().filter(|open| open.id == id))
            .and_then(|open| open.wav.as_ref())
            .is_some_and(|wav| wav.close.naming())
    }

    /// Pick `pick` in the WAV `id` once it is open, as a click in its session's overview
    /// asks.
    pub fn pick(&mut self, id: u64, pick: overview::Pick) {
        self.picking = Some((id, pick));
    }

    /// Draw the open tab's document: the header full bleed, and the body under it.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        id: u64,
        workspace: &mut Workspace,
        device: &mut Device,
        log: &mut Log,
        around: &Around<'_>,
    ) -> Wants {
        // A file not read yet is asked for, and the tab says so until it comes; one read
        // and not yet decoded is decoded here.
        if let Some(entity) = workspace.get(id).filter(|entity| entity.unread()) {
            let said = match &entity.verify() {
                VerifyState::NotRead(why) => format!("“{}” could not be read: {why}", entity.name),
                _ => "Reading…".to_string(),
            };
            workspace.hurry(id);
            ui.label(egui::RichText::new(said).weak());
            return Wants::default();
        }
        workspace.read_now([id], log);
        self.follow_sample(id, workspace);
        let Some(entity) = workspace.get(id) else {
            return Wants::default();
        };
        let stamp = entity.stamp;
        let decoded = entity.entity.as_deref();
        let registry = decoded.map(fields::fields_of).unwrap_or_default();
        let viewing = workspace.is_view(id);
        let asset = Asset::of(entity);
        let shape = asset.shape;

        if self.opened() != Some(id) {
            // In a session the hit view keeps its zoom from one WAV to the next, as it
            // does from one hit to the next in one WAV.
            let zoom = (self.open.as_ref())
                .and_then(|open| open.wav.as_ref())
                .and_then(wav::State::zoom)
                .filter(|_| self.in_session);
            self.park();
            let parked = self.parked.remove(&id);
            self.open = Some(Opened::new(
                asset,
                viewing,
                self.renaming(asset.entity),
                parked,
            ));
            let opened = self.open.as_mut().and_then(|open| open.wav.as_mut());
            if let (Some(zoom), Some(state)) = (zoom, opened) {
                state.zoom_to(zoom);
            }
            self.advanced.leave();
            // ⚠️ Leaving the tab stops playback: a WAV still playing over another
            // document has no control on screen to stop it.
            self.player.stop();
            self.piano.leave();
        }
        // Paint marks are measured against the bytes the asset was last saved as.
        if let Some(open) = &mut self.open {
            sample::follow(&mut open.sample, id, &entity.saved);
        }
        self.player.settle();
        if self.player.sounding().is_some() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
        // An apply reports progress from another thread. Without repaints the header
        // freezes on `applying…` and the window looks hung.
        if self.piano.applying() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
        }

        let faces = faces(shape);
        let face = showing(faces, self.views.get(&id).copied().unwrap_or_default());

        // ⚠️ Only a registry body. Reading the saved bytes means decoding them, and a
        // piano library is hundreds of megabytes with no fields.
        if let (Shape::Fields, Some(open)) = (shape, self.open.as_mut()) {
            open.fields.follow(entity);
        }
        if let Some(held) = self.open.as_mut().and_then(|open| open.wav.as_mut()) {
            held.follow(entity, workspace.take(id));
        }
        let doc = match (decoded, registry.as_deref()) {
            (Some(decoded), Some(fields)) => Some(field::of(decoded, fields)),
            _ => None,
        };
        if let Some(open) = self.open.as_mut() {
            let basic = shape == Shape::Fields && face == Face::Basic;
            // ⚠️ The document's cards are drawn before the document, so they show a change
            // only in a frame of its own.
            if open.fields.publish(doc.as_ref().filter(|_| basic)) {
                ui.ctx().request_repaint();
            }
        }
        let pending = match (doc.is_some(), self.open.as_ref()) {
            (true, Some(open)) => open.fields.pending().len(),
            _ => 0,
        };
        let extras = match shape {
            Shape::Piano => self
                .piano
                .begin(id, entity, &device.state, held_plan(workspace, id)),
            Shape::Project => match self.open.as_mut() {
                Some(open) => header::Extras {
                    loud: Some(project::loud(
                        open.wavs.of(entity, workspace, around.folders),
                        around.builds.running(id),
                    )),
                    ..header::Extras::default()
                },
                None => header::Extras::default(),
            },
            Shape::Wav if self.in_session => header::Extras::default(),
            Shape::Wav => match self.open.as_ref().and_then(|open| open.wav.as_ref()) {
                Some(held) if !viewing => header::Extras {
                    loud: Some(wav::detect_loud(held)),
                    limit: Some(held.detect.limit),
                    ..header::Extras::default()
                },
                _ => extras(asset, device, workspace, pending),
            },
            Shape::Fields
            | Shape::SetList
            | Shape::Sample
            | Shape::Text
            | Shape::Verbatim
            | Shape::Undecoded => extras(asset, device, workspace, pending),
        };

        if let Some(held) = (self.open.as_mut())
            .filter(|open| self.picking.is_some_and(|(at, _)| at == open.id))
            .and_then(|open| open.wav.as_mut())
        {
            if let Some((_, pick)) = self.picking.take() {
                held.pick(pick);
            }
        }
        if let Some(held) = self.open.as_mut().and_then(|open| open.wav.as_mut()) {
            held.in_session = self.in_session;
            held.taken = match self.in_session {
                true => self.taken.clone(),
                false => Vec::new(),
            };
            held.session_decays = self.decays.filter(|_| self.in_session);
            // A hit whose take marks it no release plays with the key-off the build pairs
            // with it, in this WAV or another: the key-off is read again only where it
            // changed.
            let taken: Vec<_> = self.taken.iter().map(|(hit, _)| *hit).collect();
            let lender = (self.in_session)
                .then(|| held.lender(id, &taken, &self.releases))
                .flatten()
                .and_then(|(hit, id)| Some((workspace.get(id)?, hit)));
            match lender {
                Some((entity, hit)) => {
                    let from = (workspace.kept_stamp(entity.id)).map(|at| (entity.id, at, hit));
                    if held.borrowed.as_ref().map(|borrowed| borrowed.from) != from {
                        held.borrowed = wav::borrow(workspace, entity.id, hit);
                    }
                    let under = (self.release_unders.iter())
                        .find(|(at, _)| *at == (hit, entity.id))
                        .map(|(_, under)| *under);
                    if let (Some(borrowed), Some(under)) = (held.borrowed.as_mut(), under) {
                        borrowed.under = under;
                    }
                }
                None => held.borrowed = None,
            }
            // A session of one note per WAV finds an added hit's key-up only where a damper
            // fell, as its own shape line says.
            let per_note = held.shape() == Some(drawbar_format::take::folder::SetShape::PerNote);
            held.detect.one_note = self.in_session && per_note;
            // A WAV picked in a session shows its first hit, as the overview stands in for
            // the lane it would be picked from.
            if self.in_session {
                held.pick_first();
            }
        }
        let renaming = self.renaming(entity);
        let Some(open) = self.open.as_mut() else {
            return Wants::default();
        };
        open.fill(asset, viewing, &renaming);
        let mut sets: Sets = Vec::new();
        let act = header::ui(
            ui,
            entity,
            &header::Facts {
                faces,
                showing: face,
                device: &device.state,
                queue: around.queue,
                sync: around.sync,
                view: viewing,
                renaming,
                shape,
                take: workspace.take(id).map(|(take, _)| take),
                extras,
            },
            (&mut open.name, &mut open.variant),
            &mut sets,
        );
        if act.cancelled {
            open.error = None;
        }
        self.views.insert(id, act.face.unwrap_or(face));
        if let Some(held) = open.wav.as_mut() {
            if let Some(limit) = act.limit {
                held.detect.limit = limit;
            }
            if act.detect {
                held.start_detect(ui.ctx());
            }
            held.confirm_detect(ui.ctx());
        }

        let mut wants = Wants {
            pick: act.pick,
            save: act.save,
            load: act.load,
            build: act.build,
            sync: act.sync,
            rename: act.rename,
            ..Wants::default()
        };
        let mut details = None;
        let mut typed = false;
        let mut asked = Vec::new();
        let mut lookup = piano_lookup(registry.as_deref(), workspace, device);
        // A child `Ui` with a salted id keeps the body's scroll state under one id,
        // whatever the header drew above it. See [`PAGE`].
        let mut page = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(PAGE)
                .max_rect(ui.available_rect_before_wrap().shrink(BODY_MARGIN)),
        );
        if saving(workspace, entity) {
            page.disable();
        }
        {
            let ui = &mut page;
            // ⚠️ A view's tab looks like a local document; the banner is the only
            // visible sign that its bytes still belong to the instrument.
            if viewing {
                wants.keep = viewing_banner(ui, asset.entity, self.edits(asset));
            }
            if let Some(why) = self.open.as_ref().and_then(|open| open.error.as_ref()) {
                ui.label(egui::RichText::new(why).color(crate::app::bad(ui.visuals())));
            }
            if face == Face::Basic {
                self.pinned(ui, asset, doc.as_ref(), &mut sets);
            }
            egui::ScrollArea::vertical()
                .id_salt(SCROLL)
                .auto_shrink([false; 2])
                .show(ui, |ui| {
                    // ⚠️ Widget state keyed only by field path leaks between tabs of
                    // the same format, so every control also answers to the document id.
                    ui.push_id(id, |ui| match face {
                        Face::Basic => {
                            let from_body = self.body(
                                ui,
                                asset,
                                doc.as_ref(),
                                &mut lookup,
                                &setlist::Catalog {
                                    device: &device.state,
                                    workspace,
                                },
                                &mut sets,
                            );
                            asked.extend(from_body);
                        }
                        // What the file states about itself, the record of its bytes,
                        // then the body, which is the longest and so goes last.
                        Face::Advanced => {
                            self.states(ui, asset, doc.as_ref());
                            details = Advanced::meta(ui, entity, device);
                            typed = self.deep(
                                ui,
                                asset,
                                doc.as_ref(),
                                registry.as_deref().unwrap_or_default(),
                                &mut sets,
                            );
                        }
                    });
                });
        }
        let drawn = page.min_rect();
        ui.advance_cursor_after_rect(drawn.expand(BODY_MARGIN));

        if let Some(details) = details {
            for cmd in advanced::commands(details) {
                device.send(cmd, log);
            }
        }
        for asked in asked {
            match asked {
                Asked::Open(item) => wants.open = Some(item),
                Asked::Export => self.export(ui.ctx(), id, workspace, log),
                Asked::Audition => self.audition(id, log),
                Asked::Hear(ask) => {
                    let player = &mut self.player;
                    if let Some(held) = self.open.as_mut().and_then(|open| open.wav.as_mut()) {
                        refused(audition::hear(ask, held, player, id), log, "sample");
                    }
                }
            }
        }
        if act.export {
            self.export(ui.ctx(), id, workspace, log);
        }
        // The take's cards in the dock ran earlier this frame.
        sets.append(&mut self.docked);
        if !sets.is_empty() {
            // The table writes exactly the cell typed; the panel picks a piano.
            if face == Face::Basic {
                let fields = registry.as_deref().unwrap_or_default();
                sets.extend(piano_follows(&sets, fields, device));
            }
            let outcome = self.apply(id, sets, workspace, log);
            if typed {
                // The table keeps a refused cell open with what was typed in it.
                self.advanced.settled(outcome);
            }
        }
        self.replan(id, workspace, log);
        // The strip was drawn before this frame's edit reached the document; one more
        // frame shows the result of the edit or of the plan it left.
        let edited = self.note_pending(id, workspace)
            || workspace.get(id).is_some_and(|held| held.stamp != stamp);
        if edited {
            ui.ctx().request_repaint();
        }
        wants
    }

    /// Commit the plan a piano library's frame drafted, if the library accepts it.
    ///
    /// ⚠️ Nothing is rebuilt here. The plan is only checked against the bytes it edits, so a
    /// name the format refuses, or a switch that would leave no strokes, is refused now
    /// and cannot block every later edit. The bytes are laid out only when something
    /// needs them; see [`piano::State::start`].
    fn replan(&mut self, id: u64, workspace: &mut Workspace, log: &mut Log) {
        let Some(plan) = self.piano.drafted() else {
            return;
        };
        let checked = match workspace.get(id) {
            Some(entity) if saving(workspace, entity) => {
                Err(format!("“{}” is still saving.", entity.name))
            }
            Some(entity) => self
                .piano
                .check(entity, &plan)
                .map(|()| entity.rests().is_some()),
            None => return,
        };
        match checked {
            Ok(resting) => {
                if let Some(before) = self.working(workspace, id).filter(|_| !resting) {
                    workspace.note(id, before, false);
                }
                let body = workspace
                    .get(id)
                    .and_then(|entity| self.piano.commit(entity, plan.clone()));
                if let Some((body, over)) = body {
                    workspace.put_back(id, body, over);
                }
                self.refused(None);
                // A library resting in its file is saved by writing the plan through it.
                if resting {
                    let edit = (!plan.is_empty()).then(|| Edit::Piano(plan.unmarked()));
                    workspace.hold_edit(id, edit, Cause::User);
                }
            }
            Err(why) => {
                self.piano.discard();
                log.error(why.clone());
                self.refused(Some(why));
            }
        }
    }

    /// Whether this document holds an edit its bytes do not.
    fn pends(&self, id: u64, workspace: &Workspace) -> bool {
        workspace
            .get(id)
            .is_some_and(|entity| self.piano.pending(entity))
            || self.samples.pending(id)
    }

    /// The names a save writes, where the document's edit renames the file's.
    fn renaming(&self, entity: &LocalEntity) -> (Option<String>, Option<String>) {
        match self.samples.name(entity.id) {
            Some(name) => (Some(name), None),
            None => self.piano.renaming(entity),
        }
    }

    /// Keep the edit of a sample instrument resting in its file level with the
    /// workspace's: this document's edit is handed to the workspace once made, and where
    /// the instrument rests in another file than this document's edit is over, it takes
    /// up what the workspace made of the edit there.
    fn follow_sample(&mut self, id: u64, workspace: &mut Workspace) {
        let Some((file, index)) = workspace.get(id).and_then(sample::resting) else {
            self.samples.forget(id);
            return;
        };
        if !self.samples.over(id, file) {
            match workspace.edit(id) {
                Some(Edit::Sample(sets)) => self.samples.adopt(id, file, index, sets),
                _ => self.samples.forget(id),
            }
            return;
        }
        if let Some(sets) = self.samples.unheld(id) {
            workspace.hold_edit(id, Some(Edit::Sample(sets)), Cause::User);
        }
    }

    /// Tell the workspace whether this document holds a pending plan, and which plan of a
    /// library held whole, and return whether the first changed.
    ///
    /// The plan lives here, but the unsaved state is read from the asset, and its draft is
    /// kept from the workspace; see [`LocalEntity::is_unsaved`]. Call this wherever a plan
    /// is committed or laid out.
    fn note_pending(&self, id: u64, workspace: &mut Workspace) -> bool {
        let unlaid = workspace
            .get(id)
            .and_then(|entity| self.piano.unlaid(entity));
        workspace.hold_plan(id, unlaid.map(|(plan, over)| (plan.unmarked(), over)));
        workspace.mark_pending(id, self.pends(id, workspace))
    }

    /// What the editor holds of the document `id`: all of its content, so two documents
    /// holding equal working copies show and save the same thing. `None` while unread.
    ///
    /// A piano library held whole holds its plan over the body the plan edits, whether or
    /// not that plan has been laid out.
    pub fn working(&self, workspace: &Workspace, id: u64) -> Option<Working> {
        let entity = workspace.get(id).filter(|entity| !entity.unread())?;
        match piano::held_whole(entity) {
            true => self.piano.working(entity, workspace.saves_asked(id)),
            false => workspace.working(id),
        }
    }

    /// Whether the document `id` holds exactly `working`, which takes the document's body
    /// where it holds an equal one in another allocation.
    pub fn holds(&self, workspace: &Workspace, id: u64, working: &mut Working) -> bool {
        let Some(entity) = workspace.get(id).filter(|entity| !entity.unread()) else {
            return false;
        };
        if piano::held_whole(entity) {
            return self.working(workspace, id).as_ref() == Some(&*working);
        }
        match (entity.rests(), &mut *working) {
            (None, Working::Body(held)) => {
                workspace.take(id).is_none() && shares(held, &entity.bytes)
            }
            (Some(_), Working::Edit { over, edit }) => {
                *over == entity.saved.stamp() && edit.as_ref() == workspace.edit(id)
            }
            (None, Working::Edit { .. }) => workspace.working(id).as_ref() == Some(&*working),
            (Some(_), Working::Body(_)) => false,
        }
    }

    /// Whether an act waits for the plan of document `id` to be laid out.
    #[cfg(test)]
    pub fn waits_for_lay_out(&self, id: u64) -> bool {
        self.piano.holds_for(id)
    }

    /// Whether something waits on what the document `id` holds: a save of the edit held
    /// over its file, not yet sent, or an act that carries it and waits for a save.
    pub fn awaits_save(&self, id: u64, workspace: &Workspace) -> bool {
        workspace.saving_edit(id) || (self.saving.iter()).any(|held| held.carried.contains(&id))
    }

    /// Put back a working copy the document held, with no step, and return whether it
    /// holds it now. Every editor takes it up, and keeps where the user is looking.
    /// All or nothing: one it cannot hold exactly changes nothing.
    ///
    /// ⚠️ A save asked of the document and not yet sent saves what it holds after this,
    /// and the acts waiting on that save carry it. Undo waits while one is asked; see
    /// [`Document::awaits_save`].
    pub fn hold(
        &mut self,
        id: u64,
        working: &Working,
        workspace: &mut Workspace,
        log: &mut Log,
    ) -> bool {
        if self.holds(workspace, id, &mut working.clone()) {
            return true;
        }
        if holdable(workspace, id, working) {
            if !workspace.hold(id, working, log) {
                return false;
            }
            self.take_up(id, workspace);
        } else if !matches!(working, Working::Edit { over, edit: Some(Edit::Piano(plan)) }
            if self.piano.restore(id, *over, plan, workspace))
        {
            return false;
        }
        self.replaced(id);
        self.note_pending(id, workspace);
        self.holds(workspace, id, &mut working.clone())
    }

    /// Drop every edit of `id`, in its editors and its bytes, as the user's revert, noted
    /// as the document held it.
    fn revert(&mut self, id: u64, workspace: &mut Workspace, log: &mut Log) {
        let before = match workspace.get(id).filter(|held| piano::held_whole(held)) {
            Some(entity) => self.piano.reverting(entity),
            None => self.working(workspace, id),
        };
        if let Some(before) = before {
            workspace.note(id, before, true);
        }
        self.let_go(id, workspace);
        workspace.revert(id, log);
        self.note_pending(id, workspace);
    }

    /// Let go of every edit of `id` its editors hold, which the workspace drops too.
    pub fn let_go(&mut self, id: u64, workspace: &Workspace) {
        self.samples.forget(id);
        if let Some(entity) = workspace.get(id) {
            self.piano.adopt(entity, None);
        }
        self.replaced(id);
    }

    /// Make the editors that mirror an edit the workspace holds take up the one it holds
    /// of `id` now, or none.
    fn take_up(&mut self, id: u64, workspace: &mut Workspace) {
        self.samples.forget(id);
        self.follow_sample(id, workspace);
        let Some(entity) = workspace.get(id).filter(|entity| piano::is_piano(entity)) else {
            return;
        };
        let plan = match workspace.edit(id) {
            Some(Edit::Piano(plan)) => Some(plan),
            Some(Edit::Sample(_) | Edit::Wav(_)) | None => None,
        };
        self.piano.adopt(entity, plan);
    }

    /// Nothing goes on playing or searching what `id` held before its content was put
    /// back from elsewhere.
    fn replaced(&mut self, id: u64) {
        let open = self.open.as_mut().filter(|open| open.id == id);
        let parked = self.parked.get_mut(&id);
        for wav in open
            .and_then(|open| open.wav.as_mut())
            .into_iter()
            .chain(parked)
        {
            wav.detect.stop();
        }
        if self.opened() == Some(id) {
            self.player.stop();
        }
    }

    /// Let go of what is kept about an asset that has left the workspace.
    pub fn forget(&mut self, id: u64) {
        self.views.remove(&id);
        self.parked.remove(&id);
        self.piano.forget(id);
        self.samples.forget(id);
    }

    /// Hold back acts that would carry an asset's bytes while an edit of it has not
    /// reached them, and start what they wait for: the save of an edit held over the file
    /// the asset rests in, or the apply of a piano library's plan.
    ///
    /// ⚠️ Call after the frame's acts are collected and before any of them run. An act
    /// let through here writes the bytes as they stand, which for a pending plan is the
    /// library before the trim.
    ///
    /// It polls before returning, because on a single-threaded target the apply runs
    /// where it starts, and the acts it held come back with this frame's acts.
    pub fn settle(
        &mut self,
        ctx: &egui::Context,
        acts: Vec<crate::browser::Act>,
        workspace: &mut Workspace,
        sync: &[u64],
        log: &mut Log,
    ) -> Vec<crate::browser::Act> {
        let mut ids = self.samples.ids();
        ids.extend(workspace.edited());
        ids.sort_unstable();
        ids.dedup();
        for id in ids {
            self.follow_sample(id, workspace);
        }
        for id in self.piano.moved(workspace) {
            match workspace.get(id) {
                Some(entity) => self.piano.follow(entity, held_plan(workspace, id)),
                None => self.piano.unplan(id),
            }
        }
        let mut out = Vec::new();
        for act in acts {
            if let crate::browser::Act::Revert(id) = act {
                self.revert(id, workspace, log);
                continue;
            }
            let carried = act.carries(sync);
            let held = self
                .save_first(act, &carried, workspace, log)
                .and_then(|act| self.piano.hold(ctx, act, workspace));
            out.extend(held.inspect(|act| self.let_go_of(act)));
        }
        out.extend(self.saved(workspace, log));
        for act in self.released(ctx, workspace, log) {
            self.let_go_of(&act);
            out.push(act);
        }
        out
    }

    /// Drop the edits an act about to run lets go of: whatever the gesture's source, the
    /// bytes they edit are about to be replaced or removed.
    fn let_go_of(&mut self, act: &crate::browser::Act) {
        use crate::browser::Act;
        let (Act::Remove(id) | Act::KeepBoth(id) | Act::Restore { id, .. }) = act else {
            return;
        };
        self.piano.forget(*id);
        self.parked.remove(id);
        self.samples.forget(*id);
        // Reopened on the next frame, because every box holds an edit let go.
        if self.open.as_ref().is_some_and(|open| open.id == *id) {
            self.open = None;
        }
    }

    /// Hold an act that carries assets out of the app while any of them holds an edit
    /// over the file it rests in, and ask for each such edit to be saved into its file
    /// first. Returns the act where it is free to run now, and drops it, saying why,
    /// where an edit does not apply to the file it would be saved into.
    fn save_first(
        &mut self,
        act: crate::browser::Act,
        carried: &[u64],
        workspace: &mut Workspace,
        log: &mut Log,
    ) -> Option<crate::browser::Act> {
        let unapplied = carried.iter().find_map(|id| {
            let why = workspace.unapplied(*id)?;
            Some((&workspace.get(*id)?.name, why))
        });
        if let Some((name, why)) = unapplied {
            log.error(format!("{name}: {why}"));
            log.trouble(format!(
                "“{name}” holds an edit that does not apply to its file as it is now, so \
                 it was not saved. Revert it, or edit it again."
            ));
            return None;
        }
        let files: Vec<(u64, u64)> = carried
            .iter()
            .filter(|id| workspace.edit(**id).is_some())
            .filter_map(|id| Some((*id, workspace.get(*id)?.rests()?.serial)))
            .collect();
        if files.is_empty() {
            return Some(act);
        }
        for (id, _) in &files {
            workspace.save_edit(*id);
        }
        let carried = carried.to_vec();
        self.saving.push(Saving {
            files,
            carried,
            act,
        });
        None
    }

    /// Whether a Sync waits here for a save.
    pub fn holds_sync(&self) -> bool {
        let syncs = |held: &Saving| matches!(held.act, crate::browser::Act::SyncAll);
        self.saving.iter().any(syncs)
    }

    /// The acts whose saves have all answered: each runs where every save landed, and
    /// is dropped, with a word, where one did not.
    fn saved(&mut self, workspace: &Workspace, log: &mut Log) -> Vec<crate::browser::Act> {
        let (answered, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.saving)
            .into_iter()
            .partition(|held| held.files.iter().all(|(id, _)| !workspace.saving_edit(*id)));
        self.saving = waiting;
        let mut out = Vec::new();
        for Saving { files, act, .. } in answered {
            let unsaved = files.iter().find_map(|(id, serial)| {
                let entity = workspace.get(*id)?;
                let moved = entity.rests().is_some_and(|file| file.serial != *serial);
                (!moved || entity.is_unsaved()).then_some(entity)
            });
            match (unsaved, &act) {
                (None, _) => out.push(act),
                (Some(_), crate::browser::Act::SaveDoc(_)) => {}
                (Some(entity), _) => log.say(format!(
                    "“{}” was not saved, so what waited on its save did not run.",
                    entity.name
                )),
            }
        }
        out
    }

    /// Release the acts a finished apply was holding, once the bytes it made are in the
    /// document.
    pub fn released(
        &mut self,
        ctx: &egui::Context,
        workspace: &mut Workspace,
        log: &mut Log,
    ) -> Vec<crate::browser::Act> {
        self.piano.let_go(workspace);
        match self.piano.answered(ctx, workspace, log) {
            Some(applied) => self.put_back(applied, workspace, log),
            None => Vec::new(),
        }
    }

    fn put_back(
        &mut self,
        applied: piano::Applied,
        workspace: &mut Workspace,
        log: &mut Log,
    ) -> Vec<crate::browser::Act> {
        match applied.made {
            Some(Ok(())) => {
                self.refused(None);
                self.note_pending(applied.id, workspace);
            }
            Some(Err(why)) => {
                log.error(why.clone());
                log.trouble("That library could not be laid out, so nothing was written.");
                self.refused(Some(why));
            }
            None => {}
        }
        applied.acts
    }

    /// Export the document's bytes once any pending edit has reached them.
    fn export(&mut self, ctx: &egui::Context, id: u64, workspace: &mut Workspace, log: &mut Log) {
        let held = self
            .save_first(crate::browser::Act::Export(id), &[id], workspace, log)
            .and_then(|act| self.piano.hold(ctx, act, workspace));
        if held.is_some() {
            workspace.export(id, log);
        }
    }

    /// The asset the open document shows.
    fn opened(&self) -> Option<u64> {
        self.open.as_ref().map(|open| open.id)
    }

    /// The refusal the open document is showing.
    #[cfg(test)]
    fn refusal(&self) -> Option<&str> {
        self.open.as_ref()?.error.as_deref()
    }

    /// Set or clear the refusal shown on the open document.
    ///
    /// The message belongs to the open document and closes with it. With nothing open,
    /// it is only in the log.
    fn refused(&mut self, why: Option<String>) {
        if let Some(open) = &mut self.open {
            open.error = why;
        }
    }

    /// Draw the inspector cards of document `id`, from what it last drew, and say whether
    /// there were any: a program's Morph card while its Basic face has morph slots.
    pub fn cards(&mut self, ui: &mut egui::Ui, id: u64) -> bool {
        let Some(open) = self.open.as_mut().filter(|open| open.id == id) else {
            return false;
        };
        if !open.fields.morphed() {
            return false;
        }
        let head = crate::inspector::Head::fixed(crate::icon::Glyph::Waves, "Morph");
        crate::inspector::card(ui, head, |ui| field::lens(ui, &mut open.fields));
        true
    }

    /// Close the document.
    ///
    /// ⚠️ A WAV keeps sounding until something stops it, and the stop control is on the
    /// document. With no document there is nothing to click.
    pub fn leave(&mut self) {
        self.park();
        self.player.stop();
    }

    /// Close the open document, keeping a WAV's state for when its tab is shown again.
    fn park(&mut self) {
        if let Some(Opened {
            id,
            wav: Some(held),
            ..
        }) = self.open.take()
        {
            self.parked.insert(id, held);
        }
    }

    /// Let go of the WAV documents whose tabs are closed: each holds its whole take.
    pub fn keep_wavs(&mut self, open: impl IntoIterator<Item = u64>) {
        let open: std::collections::HashSet<u64> = open.into_iter().collect();
        self.parked.retain(|id, _| open.contains(id));
    }

    /// The body this shape draws.
    fn body(
        &mut self,
        ui: &mut egui::Ui,
        asset: Asset<'_>,
        doc: Option<&field::Doc<'_>>,
        piano: &mut panel::PianoLookup,
        seen: &setlist::Catalog<'_>,
        sets: &mut Sets,
    ) -> Option<Asked> {
        match asset.shape {
            Shape::Wav => self.wav_body(ui, asset.entity.id, sets),
            Shape::Undecoded => {
                ui.label(
                    egui::RichText::new(
                        "This file did not decode, so there is nothing to show but its bytes.",
                    )
                    .weak(),
                );
                None
            }
            Shape::Sample => {
                self.sample_body(ui, asset.entity, sets);
                None
            }
            Shape::Project => {
                self.project_body(ui, asset.decoded()?, sets);
                None
            }
            Shape::SetList => {
                let open = self.open.as_mut()?;
                setlist::ui(ui, &mut open.list, asset.entity, seen, sets).map(Asked::Open)
            }
            Shape::Piano => {
                self.piano.ui(ui);
                None
            }
            Shape::Fields => {
                let open = self.open.as_mut()?;
                field::body(ui, &open.ctx, &mut open.fields, doc?, piano, sets);
                None
            }
            Shape::Text => {
                let open = self.open.as_mut()?;
                open.text.ui(ui, asset.entity, sets);
                None
            }
            Shape::Verbatim => verbatim::ui(ui, asset.entity).then_some(Asked::Export),
        }
    }

    fn wav_body(&mut self, ui: &mut egui::Ui, id: u64, sets: &mut Sets) -> Option<Asked> {
        let player = &self.player;
        let playing = player.sounds((id, 0));
        let held = self.open.as_mut()?.wav.as_mut()?;
        match wav::ui(ui, held, playing, |zone| player.played((id, zone)), sets) {
            (true, _) => Some(Asked::Audition),
            (false, Some(ask)) => Some(Asked::Hear(ask)),
            (false, None) => None,
        }
    }

    /// Play the open WAV through the app's player, or the hit picked in it, or stop it
    /// where it is playing.
    ///
    /// Played as float, whatever the file stores: a 24-bit take is heard at its own
    /// depth, not rounded to the 16 bits a library holds.
    fn audition(&mut self, id: u64, log: &mut Log) {
        let Some(held) = self.open.as_ref().and_then(|open| open.wav.as_ref()) else {
            return;
        };
        let (Some(audio), Some(heard)) = (held.audio(), held.heard()) else {
            return;
        };
        let clock = audio.rate as f32 / codec::FIELD_RATE as f32;
        let played = self.player.toggle((id, 0), heard, audio.channels, clock);
        refused(played, log, "WAV");
    }

    fn sample_body(&mut self, ui: &mut egui::Ui, entity: &LocalEntity, sets: &mut Sets) {
        let snapshot = match self.sample_snapshot(entity) {
            Some(Ok(snapshot)) => snapshot,
            Some(Err(why)) => {
                ui.label(egui::RichText::new(why).color(crate::app::bad(ui.visuals())));
                return;
            }
            None => return,
        };
        if let Some(open) = self.open.as_mut() {
            sample::ui(ui, &mut open.sample, &snapshot, sets);
        }
    }

    /// What the file states about itself, shown at the top of the Advanced face.
    fn states(&mut self, ui: &mut egui::Ui, asset: Asset<'_>, doc: Option<&field::Doc<'_>>) {
        match asset.shape {
            Shape::Fields => {
                if let Some(doc) = doc {
                    Advanced::about(ui, &field::about(doc, asset.entity));
                }
            }
            Shape::Piano => self.piano.meta(ui),
            Shape::Sample => {
                if let Some(Ok(snapshot)) = self.sample_snapshot(asset.entity) {
                    sample::metadata(ui, &snapshot);
                }
            }
            Shape::Project => {
                if let Some(Ok(snapshot)) = asset.decoded().and_then(project::snapshot) {
                    project::metadata(ui, &snapshot);
                }
            }
            Shape::SetList | Shape::Verbatim | Shape::Text | Shape::Wav | Shape::Undecoded => {}
        }
    }

    /// The body, under the record: the field table where a registry describes the bytes,
    /// and the format's capabilities where none does. Returns whether the table made an
    /// edit this frame.
    fn deep(
        &mut self,
        ui: &mut egui::Ui,
        asset: Asset<'_>,
        doc: Option<&field::Doc<'_>>,
        registry: &[Field],
        sets: &mut Sets,
    ) -> bool {
        match asset.shape {
            Shape::Fields => {
                let (Some(doc), Some(open)) = (doc, self.open.as_ref()) else {
                    return false;
                };
                let table = advanced::Table {
                    fields: registry,
                    saved: open.fields.settled(),
                    changed: open.fields.pending(),
                    doc: Some(doc),
                };
                self.advanced.table(ui, &table, sets);
                !sets.is_empty()
            }
            Shape::Piano => {
                self.piano.advanced(ui);
                false
            }
            Shape::Sample => {
                if let Some(Ok(snapshot)) = self.sample_snapshot(asset.entity) {
                    capability::table(ui, &sample::capabilities(snapshot.generation));
                    capability::offsets(ui, &sample::offsets(&snapshot));
                }
                false
            }
            Shape::Project => {
                if let Some(Ok(snapshot)) = asset.decoded().and_then(project::snapshot) {
                    capability::table(ui, &project::CAPABILITIES);
                    capability::offsets(ui, &project::offsets(&snapshot));
                }
                false
            }
            Shape::SetList => {
                if let Some(decoded) = asset.decoded() {
                    setlist::stored(ui, decoded);
                }
                false
            }
            Shape::Verbatim => {
                verbatim::bytes(ui, asset.entity);
                false
            }
            Shape::Text | Shape::Wav | Shape::Undecoded => false,
        }
    }

    /// What an editor pins above the scroll region, on the panel fill, so it stays put
    /// while the rows under it scroll.
    ///
    /// It holds the instrument key map, or a field document's navigation. A shape with
    /// nothing to pin takes no room.
    fn pinned(
        &mut self,
        ui: &mut egui::Ui,
        asset: Asset<'_>,
        doc: Option<&field::Doc<'_>>,
        sets: &mut Sets,
    ) {
        if asset.shape == Shape::Piano {
            self.piano.map(ui);
            return;
        }
        if asset.shape == Shape::Sample {
            let Some(Ok(snapshot)) = self.sample_snapshot(asset.entity) else {
                return;
            };
            if let Some(open) = self.open.as_mut() {
                sample::map(ui, &mut open.sample, &snapshot, sets);
            }
            return;
        }
        let (Some(open), Some(decoded)) = (self.open.as_mut(), asset.decoded()) else {
            return;
        };
        match asset.shape {
            Shape::Fields => {
                if let Some(doc) = doc {
                    field::nav(ui, &mut open.fields, doc);
                }
            }
            Shape::Project => {
                if let Some(Ok(snapshot)) = project::snapshot(decoded) {
                    project::map(ui, &mut open.sample, &snapshot, sets);
                }
            }
            Shape::Piano
            | Shape::Sample
            | Shape::SetList
            | Shape::Text
            | Shape::Verbatim
            | Shape::Wav
            | Shape::Undecoded => {}
        }
    }

    /// The name the instrument goes by: its own, or the asset's name when it has none.
    #[cfg(test)]
    fn instrument_name(&self, id: u64, workspace: &Workspace) -> String {
        let entity = workspace.get(id);
        entity
            .and_then(|e| self.sample_snapshot(e))
            .and_then(Result::ok)
            .filter(|snapshot| snapshot.max_name_len.is_some())
            .map(|snapshot| snapshot.name)
            .filter(|name| !name.trim().is_empty())
            .or_else(|| entity.map(|e| e.name.clone()))
            .unwrap_or_default()
    }

    /// Whether anything on this document's pages changes its bytes. A sample or a piano
    /// library can decode and still hold a body its editor cannot read.
    fn edits(&self, asset: Asset<'_>) -> bool {
        match asset.shape {
            Shape::Sample => matches!(
                self.sample_snapshot(asset.entity),
                Some(Ok(held)) if held.max_name_len.is_some() || held.zones_editable
            ),
            Shape::Piano => self.piano.reads(),
            Shape::Fields | Shape::SetList | Shape::Project | Shape::Text | Shape::Wav => true,
            Shape::Verbatim | Shape::Undecoded => false,
        }
    }

    /// What a sample instrument's document shows: its decode, or the index of the file
    /// it rests in.
    fn sample_snapshot(&self, entity: &LocalEntity) -> Option<Result<sample::Snapshot, String>> {
        if let Some((file, index)) = sample::resting(entity) {
            if let Some(edited) = self.samples.outlined(entity.id, file) {
                return Some(edited.snapshot(index));
            }
        }
        sample::named(entity)
    }

    fn project_body(
        &mut self,
        ui: &mut egui::Ui,
        decoded: &drawbar_format::Entity,
        sets: &mut Sets,
    ) {
        let Some(open) = self.open.as_mut() else {
            return;
        };
        match project::snapshot(decoded) {
            Some(Ok(snapshot)) => {
                project::ui(ui, &mut open.sample, &snapshot, &mut open.paths, sets)
            }
            Some(Err(why)) => {
                ui.label(egui::RichText::new(why).color(crate::app::bad(ui.visuals())));
            }
            None => {}
        }
    }

    /// Apply this frame's changes to the working copy.
    ///
    /// All of them or none: a control that owns two fields must not leave one half
    /// written when the library refuses the other.
    fn apply(
        &mut self,
        id: u64,
        sets: Sets,
        workspace: &mut Workspace,
        log: &mut Log,
    ) -> Result<(), String> {
        let Some(entity) = workspace.get(id) else {
            return Ok(());
        };
        let edited = shape(entity);
        let (mut gained, mut retaken) = (None, None);
        if let (Shape::Sample, Some((file, index))) = (edited, sample::resting(entity)) {
            let kept = match workspace.edit(id) {
                Some(Edit::Sample(kept)) => kept.as_slice(),
                _ => &[],
            };
            let all = match self.samples.take(id, file, index, kept, &sets) {
                Ok(all) => all,
                Err(why) => {
                    log.error(why.clone());
                    self.refused(Some(why.clone()));
                    return Err(why);
                }
            };
            self.refused(None);
            if !self.samples.pending(id) {
                workspace.hold_edit(id, Some(Edit::Sample(all)), Cause::User);
            }
            self.follow_sample(id, workspace);
            return Ok(());
        }
        // ⚠️ Works on the asset's own bytes, never a copy: every set of every frame comes
        // through here.
        let made = match edited {
            Shape::Sample => sample::apply(&entity.bytes, &sets).map(Some),
            Shape::Project => project::apply(&entity.bytes, &sets).map(Some),
            // The plan makes a piano's bytes; see [`Document::replan`].
            Shape::Piano => self.piano.take(&sets).map(|()| None),
            Shape::SetList => setlist::apply(&entity.bytes, &sets).map(Some),
            Shape::Text => text::apply(&entity.bytes, &sets).map(Some),
            Shape::Wav => {
                let held = (self.open.as_ref())
                    .filter(|open| open.id == id)
                    .and_then(|open| open.wav.as_ref());
                let take = workspace.take(id).map(|(take, _)| take);
                wav::edited(held, entity, take, &sets, log).map(|edited| match edited {
                    wav::Edited::Take(take) => {
                        retaken = Some(take);
                        None
                    }
                    wav::Edited::Bytes(out, db) => {
                        gained = Some(db);
                        Some(out)
                    }
                })
            }
            Shape::Fields | Shape::Verbatim | Shape::Undecoded => {
                fields::apply(&entity.bytes, &sets).map(|(_, out)| Some(out))
            }
        };
        let made = match made {
            Ok(made) => made,
            Err(why) => {
                log.error(why.clone());
                self.refused(Some(why.clone()));
                let open = self.open.as_mut().filter(|open| open.id == id);
                if let Some(state) = open.and_then(|open| open.wav.as_mut()) {
                    state.refused();
                }
                return Err(why);
            }
        };
        self.refused(None);
        let open = self.open.as_mut().filter(|open| open.id == id);
        if let Some(state) = open.and_then(|open| open.wav.as_mut()) {
            state.taken();
        }
        // `replace_bytes` decides whether the bytes changed; it is the only place two
        // bodies are compared.
        if let Some(out) = made {
            workspace.replace_bytes(id, out, Cause::User, log);
        }
        if let Some(take) = retaken {
            workspace.hold_take(id, take, Cause::User);
        }
        if let (Some(db), Some(held)) = (gained, workspace.get(id)) {
            let stamp = held.stamp;
            let open = self.open.as_mut().filter(|open| open.id == id);
            if let Some(state) = open.and_then(|open| open.wav.as_mut()) {
                state.made(stamp, db);
            }
        }
        Ok(())
    }
}

/// The documents of a window and the workspace they edit, as the timeline puts their
/// working copies back.
pub struct Editors<'a> {
    pub document: &'a mut Document,
    pub workspace: &'a mut Workspace,
    pub log: &'a mut Log,
}

impl crate::timeline::Documents for Editors<'_> {
    fn holds(&self, id: u64, working: &mut Working) -> bool {
        self.document.holds(self.workspace, id, working)
    }

    fn hold(&mut self, id: u64, working: &Working) -> bool {
        self.document.hold(id, working, self.workspace, self.log)
    }
}

/// Whether `entity` is a piano library held whole whose save is unanswered. That save
/// folds the plan into the baseline, and a refused one gives the plan back, so the plan is
/// not edited until the save is answered.
fn saving(workspace: &Workspace, entity: &LocalEntity) -> bool {
    piano::held_whole(entity) && workspace.saves_asked(entity.id)
}

/// Whether the document `id` can be made to hold exactly `working`, decided before
/// anything changes. A piano library takes no body back: its body would hold no plan. An
/// edit is held over the file of the baseline it names, where it changes that file, and a
/// body where the file the document rests in does not hold it already. A plan over a body
/// held whole is for [`piano::State::restore`] to decide.
fn holdable(workspace: &Workspace, id: u64, working: &Working) -> bool {
    let Some(entity) = workspace.get(id).filter(|entity| !entity.unread()) else {
        return false;
    };
    match working {
        Working::Body(bytes) => {
            !piano::is_piano(entity) && entity.rests().is_none_or(|file| !file.holds(bytes))
        }
        Working::Edit {
            over,
            edit: Some(Edit::Wav(take)),
        } => workspace.holds_ground(id, *over, take),
        Working::Edit { over, edit } => {
            let file = (entity.saved.file()).filter(|_| *over == entity.saved.stamp());
            let changes = |file: &crate::ondisk::OnDisk| {
                edit.as_ref()
                    .is_none_or(|edit| !matches!(edit.over(file), Ok(None)))
            };
            file.is_some_and(|file| changes(file))
        }
    }
}

/// The plan the workspace holds of a piano library resting in its file, where it applies
/// to that file.
fn held_plan(workspace: &Workspace, id: u64) -> Option<&piano::Plan> {
    match workspace
        .edit(id)
        .filter(|_| workspace.edit_of(id).is_some())
    {
        Some(Edit::Piano(plan)) => Some(plan),
        Some(Edit::Sample(_) | Edit::Wav(_)) | None => None,
    }
}

/// Whether `held` is the body `body` is, which it takes where it is an equal body in
/// another allocation.
fn shares(held: &mut crate::workspace::Bytes, body: &crate::workspace::Bytes) -> bool {
    if held.shares(body) {
        return true;
    }
    if **held != **body {
        return false;
    }
    *held = body.clone();
    true
}

/// The faces this document offers, in the order the control shows them.
fn faces(shape: Shape) -> &'static [Face] {
    match shape {
        Shape::Fields
        | Shape::SetList
        | Shape::Sample
        | Shape::Project
        | Shape::Piano
        | Shape::Text
        | Shape::Verbatim => &[Face::Basic, Face::Advanced],
        Shape::Wav => &[Face::Basic],
        Shape::Undecoded => &[Face::Advanced],
    }
}

/// What the header strip shows in place of its own defaults.
fn extras(
    asset: Asset<'_>,
    device: &Device,
    workspace: &Workspace,
    pending: usize,
) -> header::Extras {
    let entity = asset.entity;
    match asset.shape {
        Shape::Fields => header::Extras {
            edited: (pending > 0).then(|| StateLine {
                words: format!("{pending} pending"),
                ink: Ink::Warn,
                hint: format!("raw ≠ bits on {pending} fields"),
            }),
            ..header::Extras::default()
        },
        Shape::SetList => header::Extras {
            state: asset.decoded().and_then(|decoded| {
                setlist::claim(
                    decoded,
                    &setlist::Catalog {
                        device: &device.state,
                        workspace,
                    },
                )
            }),
            ..header::Extras::default()
        },
        Shape::Verbatim => {
            // The strip's own write, relabeled for a body that cannot be edited.
            let loud = header::action(entity, &device.state).map(|loud| match loud.click {
                header::Click::Load(..) => loud,
                _ => Loud {
                    label: "Send as-is".to_string(),
                    short: "Send".to_string(),
                    ..loud
                },
            });
            header::Extras {
                loud,
                ..header::Extras::default()
            }
        }
        Shape::Sample
        | Shape::Project
        | Shape::Piano
        | Shape::Text
        | Shape::Wav
        | Shape::Undecoded => header::Extras::default(),
    }
}

/// The face to show: the one this document was last left on if it is still offered,
/// otherwise the first face offered.
fn showing(faces: &[Face], remembered: Face) -> Face {
    match faces.contains(&remembered) {
        true => remembered,
        false => faces.first().copied().unwrap_or(Face::Advanced),
    }
}

/// Say so where the player refused to sound `what`.
fn refused(played: Result<(), String>, log: &mut Log, what: &str) {
    if let Err(why) = played {
        crate::telemetry::fault("audio", "refused");
        log.error(why);
        log.trouble(format!("This computer would not play that {what}."));
    }
}

/// The banner over a view of an instrument slot, which is not stored on this computer.
/// `edits` is whether its pages can change it. Returns whether the user chose to keep it.
fn viewing_banner(ui: &mut egui::Ui, entity: &LocalEntity, edits: bool) -> bool {
    let Some(where_) = entity
        .origin
        .slot()
        .map(|(class, at)| strings::place(class, at))
    else {
        return false;
    };
    let mut keep = false;
    crate::panel::group_frame(ui.visuals()).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(format!("Viewing {where_} on the instrument."))
                    .strong()
                    .small(),
            );
            let said = match edits {
                true => "Edits and Send back work from here; it is not on this computer.",
                false => "drawbar cannot edit it, and it is not on this computer.",
            };
            ui.label(egui::RichText::new(said).small().weak());
            keep = ui
                .small_button("Keep on this computer")
                .on_hover_text("put it in the list, where it stays after this tab closes")
                .clicked();
        });
    });
    keep
}

/// What is known about the piano a program plays.
///
/// A `.ne5p` stores the piano's id and no name. The piano is the one here or on the
/// attached instrument whose name hashes to the id. The category and model beside it are
/// the panel's dial positions, which name a piano only on the attached instrument.
fn piano_lookup(
    registry: Option<&[Field]>,
    workspace: &Workspace,
    device: &Device,
) -> panel::PianoLookup {
    let stored = registry
        .and_then(|fields| fields.iter().find(|field| field.path == panel::PIANO_ID))
        .and_then(|field| library_id(&field.value));
    let id = stored.filter(|id| *id != 0);
    let name =
        id.and_then(|id| crate::plays::name_of((ObjectClass::Piano, id), workspace, &device.state));
    let models = registry
        .map(|fields| piano_models(fields, device))
        .unwrap_or_default();
    let dialed = registry
        .filter(|_| stored == Some(0))
        .and_then(current_model)
        .and_then(|n| models.iter().find(|(i, _)| *i == n))
        .map(|(_, piano)| piano.trim().to_string());
    let scan_disagrees = match (&name, registry) {
        (Some(named), Some(fields)) => current_model(fields)
            .and_then(|n| models.iter().find(|(i, _)| *i == n))
            .map(|(_, scanned)| scanned)
            .filter(|scanned| scanned.trim() != named.trim())
            .cloned(),
        _ => None,
    };
    let sample = registry
        .and_then(|fields| fields.iter().find(|field| field.path == panel::SAMPLE_ID))
        .and_then(|field| library_id(&field.value))
        .filter(|id| *id != 0)
        .and_then(|id| {
            let name = crate::plays::name_of((ObjectClass::Sample, id), workspace, &device.state);
            Some((id, name?))
        });
    panel::PianoLookup {
        id,
        name,
        dialed,
        models,
        scan_disagrees,
        sample,
    }
}

/// The Pianos folder's names for the document's current category, by Model dial
/// position, which turns the Model dial into a list of pianos.
///
/// The instrument's bank list names the piano banks after the panel's categories, in
/// panel order, and a program's stored category and model match the bank and slot the
/// instrument reports for the piano it depends on. Where the id names another piano, the
/// id wins; see `scan_disagrees` in [`piano_lookup`].
fn piano_models(fields: &[Field], device: &Device) -> Vec<(u32, String)> {
    let Some(category) = fields
        .iter()
        .find(|field| field.path == panel::PIANO_CATEGORY)
        .and_then(|category| stored_category(category, &category.value))
    else {
        return Vec::new();
    };
    let Some(slots) = device.state.pianos_of(category) else {
        return Vec::new();
    };
    slots
        .iter()
        .enumerate()
        .filter_map(|(position, info)| {
            info.as_ref()
                .map(|piano| (position as u32, piano.name.trim().to_string()))
        })
        .collect()
}

/// The value the category field stores when it holds `value`.
fn stored_category(category: &Field, value: &str) -> Option<u8> {
    // The category's stored bits are its position in the legal list, because
    // `legal_values` walks the bit patterns in stored order.
    let raw = (category.spec.legal)()
        .iter()
        .position(|legal| legal == value)?;
    u8::try_from(raw).ok()
}

/// The id an edit that moves the Type or Model dial also writes, unless it sets the id
/// itself: the id of the piano the attached instrument holds at that position, or 0
/// where no walk has read one there.
///
/// ⚠️ The Electro 5 plays the piano the id names, whatever the dials say, and plays the
/// piano at the dials' position only where the id is 0. Confirmed on hardware.
pub(crate) fn piano_follows(
    sets: &Sets,
    fields: &[Field],
    device: &Device,
) -> Option<(String, String)> {
    let set = |path: &str| {
        sets.iter()
            .rev()
            .find(|(at, _)| at == path)
            .map(|(_, value)| value.as_str())
    };
    let field = |path: &str| fields.iter().find(|field| field.path == path);
    let moved = set(panel::PIANO_CATEGORY).is_some() || set(panel::PIANO_MODEL).is_some();
    if !moved || set(panel::PIANO_ID).is_some() {
        return None;
    }
    field(panel::PIANO_ID)?;
    let category = field(panel::PIANO_CATEGORY)?;
    let model = set(panel::PIANO_MODEL).or_else(|| Some(&field(panel::PIANO_MODEL)?.value))?;
    let at = stored_category(
        category,
        set(panel::PIANO_CATEGORY).unwrap_or(&category.value),
    )
    .zip(model.trim().parse::<usize>().ok());
    let id = at
        .and_then(|(category, model)| device.state.piano_at(category, model))
        .map_or(0, |name| crate::plays::slot_key(ObjectClass::Piano, name).1);
    Some((panel::PIANO_ID.to_string(), id.to_string()))
}

/// The Model dial's current position, as the registry spells it.
fn current_model(fields: &[Field]) -> Option<u32> {
    fields
        .iter()
        .find(|field| field.path == panel::PIANO_MODEL)
        .and_then(|field| field.value.trim().parse().ok())
}

/// Parse a library id: decimal as the field list spells it, or hex as a person may type
/// it.
pub(crate) fn library_id(value: &str) -> Option<u32> {
    fields::number(value).and_then(|number| u32::try_from(number).ok())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bring::Rows;
    use crate::testing::{self, nameless_sample_bytes, sample_bytes, wav_bytes, Bench, Word};
    use crate::workspace::{Fresh, Origin};

    /// One document open in a headless window, with everything a frame of it needs.
    ///
    /// Nothing checks pixels. A paint pass catches the failures a document can have: a
    /// section that indexes past its fields, or a control given a value the field
    /// cannot hold.
    struct Open {
        ctx: egui::Context,
        workspace: Workspace,
        device: Device,
        log: Log,
        queue: Queue,
        builds: crate::builds::Builds,
        document: Document,
        id: u64,
        /// The window width, which decides how far the header collapses.
        width: f32,
        /// Whether the window has the keyboard, as it does not while another application
        /// is in front.
        focused: bool,
        /// What the last frame painted.
        said: Vec<Word>,
    }

    /// The window a document is painted into, wide enough for [`Stage::Full`].
    const SCREEN: egui::Vec2 = egui::vec2(1280.0, 720.0);

    impl Open {
        fn fresh(kind: Fresh) -> Open {
            let mut open = Open::empty();
            open.id = open
                .workspace
                .create(kind, &mut open.log)
                .expect("a fresh default");
            open
        }

        fn file(name: &str, bytes: Vec<u8>) -> Open {
            let mut open = Open::empty();
            open.id =
                open.workspace
                    .ingest(name.into(), Origin::File(name.into()), bytes, &mut open.log);
            open
        }

        fn empty() -> Open {
            let ctx = testing::context();
            Open {
                workspace: Workspace::new(ctx.clone()),
                device: Device::new(ctx.clone()),
                ctx,
                log: Log::default(),
                queue: Queue::default(),
                builds: crate::builds::Builds::default(),
                document: Document::default(),
                id: 0,
                width: SCREEN.x,
                focused: true,
                said: Vec::new(),
            }
        }

        fn entity(&self) -> &LocalEntity {
            self.workspace.get(self.id).expect("it is still open")
        }

        /// The bytes the working copy makes, a take held over them laid in.
        fn body(&self) -> Vec<u8> {
            let body = self.workspace.whole(self.id);
            body.expect("it is read").into_owned()
        }

        /// Run `acts` as the app runs a frame's acts: held here first where they wait on
        /// the document, then applied.
        #[cfg(not(target_arch = "wasm32"))]
        fn act(&mut self, acts: Vec<crate::browser::Act>) {
            let ctx = self.ctx.clone();
            let sync = crate::bring::writes(&self.device);
            let acts = self
                .document
                .settle(&ctx, acts, &mut self.workspace, &sync, &mut self.log);
            crate::browser::apply(
                &mut crate::browser::Browser::default(),
                &mut crate::shell::Shell::default(),
                acts,
                &mut self.workspace,
                &mut self.device,
                &mut crate::tabs::Tabs::default(),
                &mut self.queue,
                &mut self.builds,
                &mut self.log,
            );
        }

        /// The copy Keep both made of the asset is written, as the store and the app take it
        /// in.
        fn copy_lands(&mut self) {
            let copy = self.workspace.listed().map(|entity| entity.id).max();
            let copy = copy.filter(|copy| *copy != self.id).expect("a copy");
            let made = self.workspace.get(copy).unwrap().saved.stamp();
            assert_eq!(self.workspace.keep_landed(copy, made), Some(self.id));
            self.document.let_go(self.id, &self.workspace);
        }

        /// Whether the document holds an edit its bytes do not.
        fn pends(&self) -> bool {
            self.document.pends(self.id, &self.workspace)
        }

        /// The open document's state.
        fn state(&mut self) -> &mut Opened {
            self.document.open.as_mut().expect("a document is open")
        }

        fn set(&mut self, sets: &[(&str, &str)]) {
            let bytes = self.entity().bytes.to_vec();
            let sets: Vec<(String, String)> = sets
                .iter()
                .map(|(path, value)| ((*path).to_string(), (*value).to_string()))
                .collect();
            let (_, edited) = fields::apply(&bytes, &sets).expect("the sets are legal");
            self.workspace
                .replace_bytes(self.id, edited, Cause::User, &mut self.log);
        }

        /// One frame, and every word it put on screen.
        fn frame(&mut self, events: Vec<egui::Event>) -> Vec<String> {
            self.painted(events)
                .into_iter()
                .map(|word| word.text)
                .collect()
        }

        /// One frame, and every word it put on screen and where, for tests that check
        /// where a word lands.
        fn painted(&mut self, events: Vec<egui::Event>) -> Vec<Word> {
            self.said = testing::painted(&self.output(events));
            self.said.clone()
        }

        /// A press at the start of the name box the last frame painted over `shown`.
        fn on_name_box(&self, shown: &str) -> egui::Event {
            let rect = testing::where_(&self.said, shown);
            testing::button(egui::pos2(rect.left() + 1.0, rect.center().y), true)
        }

        /// Click the start of the name box showing `shown`, type `typed` there, and settle
        /// the box, returning the rename the last frame asked for.
        #[cfg(not(target_arch = "wasm32"))]
        fn type_in_name_box(&mut self, shown: &str, typed: &str) -> Option<String> {
            self.frame(Vec::new());
            self.frame(vec![self.on_name_box(shown)]);
            self.frame(vec![egui::Event::Text(typed.to_string())]);
            self.wants(vec![testing::key(egui::Key::Enter)]).rename
        }

        /// Run the rename the name box asked for, as the app runs it.
        #[cfg(not(target_arch = "wasm32"))]
        fn rename(&mut self, name: String) {
            let id = self.id;
            self.act(vec![crate::browser::Act::RenameLocal { id, name }]);
        }

        /// Give the asset a file in the library folder, as a kept asset has.
        #[cfg(not(target_arch = "wasm32"))]
        fn place(&mut self) {
            crate::folders::place_new(&mut self.workspace, &crate::folders::Folders::default());
        }

        /// One frame, and every shape it painted.
        fn output(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
            self.run(events).0
        }

        /// One frame, and what the document asked the app for.
        fn wants(&mut self, events: Vec<egui::Event>) -> Wants {
            self.run(events).1
        }

        fn run(&mut self, events: Vec<egui::Event>) -> (egui::FullOutput, Wants) {
            let mut input = testing::screen(egui::vec2(self.width, SCREEN.y), events);
            input.focused = self.focused;
            let ctx = self.ctx.clone();
            let mut wants = Wants::default();
            let output = testing::run(&ctx, input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    wants = self.document.ui(
                        ui,
                        self.id,
                        &mut self.workspace,
                        &mut self.device,
                        &mut self.log,
                        &Around {
                            sync: &Rows::default(),
                            queue: &self.queue,
                            builds: &self.builds,
                            folders: &crate::folders::Folders::default(),
                        },
                    );
                });
            });
            (output, wants)
        }

        /// Two frames. The second runs with the caches and widget state the first left
        /// behind, which is where a stale index shows up.
        fn twice(&mut self) -> Vec<String> {
            self.frame(Vec::new());
            self.frame(Vec::new())
        }

        /// Rename the open sample instrument as its name box does, and draw it twice.
        #[cfg(not(target_arch = "wasm32"))]
        fn rename_sample(&mut self, name: &str) {
            let sets = vec![("name".to_string(), name.to_string())];
            let (document, workspace) = (&mut self.document, &mut self.workspace);
            document
                .apply(self.id, sets, workspace, &mut self.log)
                .unwrap();
            self.twice();
        }

        /// Every word one frame of the document puts on screen.
        fn words(&mut self) -> Vec<String> {
            self.painted(Vec::new())
                .into_iter()
                .map(|word| word.text)
                .collect()
        }
    }

    fn render(sets: &[(&str, &str)], kind: Fresh) {
        render_view(sets, kind, Face::Basic);
    }

    /// A sample instrument resting in its file opens from its index: the document draws
    /// with no stroke read, and an open row reads none either.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_resting_sample_opens_from_its_index_and_reads_no_stroke() {
        let bytes = sample_bytes();
        let dir = testing::Temp::new();
        let file = testing::on_disk(&dir, "Marimba.nsmp", &bytes);
        let mut open = Open::empty();
        open.id = testing::rest(&mut open.workspace, "Marimba.nsmp", file.clone());

        let words = open.twice();
        assert!(words.iter().any(|word| word == "Marimba"), "{words:?}");
        assert!(words.iter().any(|word| word == "Zone 1"), "{words:?}");
        assert!(open.entity().rests().is_some() && open.entity().held_whole() == 0);
        assert_eq!(file.take_reads(), [], "the frames read no stroke");

        sample::pick_row(&mut open.state().sample, 0);
        let words = open.twice();
        assert!(words.iter().any(|word| word == "ROOT KEY"), "{words:?}");
        assert_eq!(file.take_reads(), [], "the open row read no stroke");
    }

    /// An edit of a sample resting in its file is held over the file, which nothing reads
    /// whole: the document shows it and counts it unsaved. A save waits until the store
    /// has written the file through with the edit, and then runs.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_resting_samples_edit_is_held_over_its_file_and_saved_through_it() {
        use crate::browser::Act;

        let bytes = sample_bytes();
        let dir = testing::Temp::new();
        let file = testing::on_disk(&dir, "Marimba.nsmp", &bytes);
        let mut open = Open::empty();
        let id = testing::rest(&mut open.workspace, "Marimba.nsmp", file.clone());
        open.id = id;
        open.twice();

        let sets = vec![("name".to_string(), "Vibes".to_string())];
        let Open {
            document,
            workspace,
            log,
            ..
        } = &mut open;
        document.apply(id, sets.clone(), workspace, log).unwrap();
        let words = open.twice();
        assert!(words.iter().any(|word| word == "edited"), "{words:?}");
        let named = open.document.instrument_name(id, &open.workspace);
        assert_eq!(named, "Vibes");
        let entity = open.entity();
        assert!(entity.is_unsaved() && entity.rests().is_some());
        assert_eq!(entity.held_whole(), 0);
        assert_eq!(file.take_reads(), [], "nothing was read to edit it");

        let ctx = open.ctx.clone();
        let Open {
            document,
            workspace,
            log,
            ..
        } = &mut open;
        let ran = document.settle(&ctx, vec![Act::SaveDoc(id)], workspace, &[], log);
        assert_eq!(ran, [], "the save waits for the file");
        assert!(workspace.saving_edit(id));

        let (from, edit) = workspace.send_edit(id).expect("the store takes it");
        let (out, _) = testing::streamed(&edit.pieces(&from).unwrap(), &bytes);
        std::fs::write(dir.at("Saved.nsmp"), out.unwrap()).unwrap();
        let saved = crate::ondisk::OnDisk::open(dir.at("Saved.nsmp"), None)
            .unwrap()
            .unwrap();
        workspace.edit_saved(id, std::sync::Arc::new(saved));
        let ran = document.settle(&ctx, Vec::new(), workspace, &[], log);
        assert_eq!(ran, [Act::SaveDoc(id)]);

        let whole = sample::apply(&bytes, &sets).unwrap();
        assert!(dir.read("Saved.nsmp") == whole);
        let words = open.twice();
        assert!(!words.iter().any(|word| word == "edited"), "{words:?}");
        assert!(!open.entity().is_unsaved());
        let named = open.document.instrument_name(id, &open.workspace);
        assert_eq!(named, "Vibes", "read from the file the save wrote");
    }

    /// A queued send of a sample resting in its file under an edit waits for the edit to
    /// be saved into the file, and then sends the file the save wrote, unread.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_send_of_a_resting_sample_saves_its_edit_and_sends_the_file_saved() {
        use crate::browser::Act;
        use crate::device::{DeviceCmd, Payload};

        let bytes = sample_bytes();
        let dir = testing::Temp::new();
        let file = testing::on_disk(&dir, "Marimba.nsmp", &bytes);
        let mut open = Open::empty();
        let id = testing::rest(&mut open.workspace, "Marimba.nsmp", file.clone());
        open.id = id;
        open.workspace.settle_files(&mut open.log);
        open.twice();
        let (class, at) = (ObjectClass::Sample, Location::from_user(1, 1));
        open.device.pretend_scanned(class, 1, &[""]);
        open.act(vec![Act::Send { id, class, at }]);
        assert!(open.queue.entry(id).is_some(), "it waits to be sent");

        let sets = vec![("name".to_string(), "Vibes".to_string())];
        let Open {
            document,
            workspace,
            log,
            ..
        } = &mut open;
        document.apply(id, sets.clone(), workspace, log).unwrap();
        open.twice();
        open.act(vec![Act::Sync(None)]);
        while let Some(class) = open.device.state.scan.take() {
            open.device.state.scan.finished(class);
        }
        let sync = Rows::of(&open.device.state, &open.workspace, &open.queue);
        crate::bring::accept(&mut open.device, &sync, &open.workspace);
        open.act(vec![Act::SyncAll]);
        let sent = |open: &Open| {
            let batch = open.device.queued().into_iter().find_map(|cmd| match cmd {
                DeviceCmd::SendAll { items, .. } => Some(items),
                _ => None,
            });
            batch.map(|items| items[0].payload.clone())
        };
        assert!(sent(&open).is_none(), "nothing is sent before the save");
        assert!(open.workspace.saving_edit(id));
        assert!(open.document.holds_sync(), "the Sync waits for it");

        let (from, edit) = open.workspace.send_edit(id).expect("the store takes it");
        let (out, _) = testing::streamed(&edit.pieces(&from).unwrap(), &bytes);
        std::fs::write(dir.at("Saved.nsmp"), out.unwrap()).unwrap();
        let saved = testing::on_disk(&dir, "Saved.nsmp", &dir.read("Saved.nsmp"));
        open.workspace.edit_saved(id, saved.clone());
        open.workspace.settle_files(&mut open.log);
        saved.take_reads();
        open.act(Vec::new());

        let Some(Payload::File { file: sent, .. }) = sent(&open) else {
            panic!("the file the save wrote is sent: {:?}", open.log.status())
        };
        assert!(!open.document.holds_sync());
        assert!(std::sync::Arc::ptr_eq(&sent, &saved));
        assert!(dir.read("Saved.nsmp") == sample::apply(&bytes, &sets).unwrap());
        assert_eq!(saved.take_reads(), [], "nothing read it to send it");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn sync_saves_no_edit_of_a_sample_left_out_of_it() {
        use crate::browser::Act;

        let dir = testing::Temp::new();
        let file = testing::on_disk(&dir, "Marimba.nsmp", &sample_bytes());
        let mut open = Open::empty();
        let id = testing::rest(&mut open.workspace, "Marimba.nsmp", file);
        open.id = id;
        open.workspace.settle_files(&mut open.log);
        open.twice();
        let (class, at) = (ObjectClass::Sample, Location::from_user(1, 1));
        open.device.pretend_scanned(class, 1, &[""]);
        open.act(vec![Act::Send { id, class, at }]);
        let sets = vec![("name".to_string(), "Vibes".to_string())];
        let Open {
            document,
            workspace,
            log,
            ..
        } = &mut open;
        document.apply(id, sets, workspace, log).unwrap();
        open.twice();
        open.act(vec![Act::Sync(None)]);
        while let Some(class) = open.device.state.scan.take() {
            open.device.state.scan.finished(class);
        }

        let sync = Rows::of(&open.device.state, &open.workspace, &open.queue);
        let row = sync.list.iter().find(|row| row.id == id).expect("a row");
        let sheet = open.device.asks.sheet.as_mut().expect("open");
        sheet.turn(row, crate::bring::Way::Up, &sync.list, &open.workspace);
        crate::bring::accept(&mut open.device, &sync, &open.workspace);
        open.act(vec![Act::SyncAll]);
        assert!(!open.workspace.saving_edit(id), "no save was asked for");
        assert!(open.entity().is_unsaved(), "the edit is still only here");
    }

    /// An edit of a sample resting in its file is not sent as the file without it.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_resting_sample_holding_an_unsaved_edit_is_not_sendable_as_its_file() {
        let dir = testing::Temp::new();
        let file = testing::on_disk(&dir, "Marimba.nsmp", &sample_bytes());
        let mut open = Open::empty();
        let id = testing::rest(&mut open.workspace, "Marimba.nsmp", file);
        open.id = id;
        open.workspace.settle_files(&mut open.log);
        open.twice();
        assert!(crate::device::Payload::of(open.entity()).is_ok());

        let sets = vec![("name".to_string(), "Vibes".to_string())];
        let Open {
            document,
            workspace,
            log,
            ..
        } = &mut open;
        document.apply(id, sets, workspace, log).unwrap();
        assert!(crate::device::Payload::of(open.entity()).is_err());
    }

    /// Every kind, in both the dark and the light theme.
    #[test]
    fn every_kind_shows_the_header_and_names_its_faces() {
        let every = Fresh::FAMILIES.iter().flat_map(|family| family.kinds);
        for kind in every.copied() {
            for dark in [true, false] {
                let mut open = Open::fresh(kind);
                open.ctx.set_theme(match dark {
                    true => egui::ThemePreference::Dark,
                    false => egui::ThemePreference::Light,
                });
                let said = open.twice();
                let has = |word: &str| said.iter().any(|held| held == word);
                assert!(has("Basic"), "{kind:?} in {dark}: {said:?}");
                assert!(has("Advanced"), "{kind:?} in {dark}: {said:?}");
                assert!(has("Send to…"), "the loud action: {said:?}");
                assert!(has("Export…"), "the quiet one: {said:?}");
            }
        }
    }

    #[test]
    fn an_unsaved_documents_header_leaves_revert_to_the_file_menu() {
        let mut open = Open::fresh(Fresh::Program);
        open.set(&[("center_panel.organ_type", "Vox")]);
        assert!(open.entity().is_unsaved());
        let said = open.twice();
        assert!(said.iter().any(|word| word == "Export…"), "{said:?}");
        assert!(!said.iter().any(|word| word == "Revert"), "{said:?}");
    }

    /// The controls hold the right edge, and the words on the left wrap to a row below
    /// the controls instead of running under them.
    #[test]
    fn the_headers_words_never_run_under_its_controls() {
        let mut open = Open::fresh(Fresh::Program);
        let bytes = open.entity().bytes.to_vec();
        open.id = open.workspace.ingest(
            "Africa Split.ne5p".into(),
            Origin::Device {
                class: ObjectClass::Program,
                at: Location { bank: 6, slot: 3 },
            },
            bytes,
            &mut open.log,
        );
        open.set(&[("center_panel.organ_type", "Vox")]);
        open.width = 720.0;
        open.frame(Vec::new());
        let words: Vec<(String, egui::Rect)> = open
            .painted(Vec::new())
            .into_iter()
            .map(|word| {
                let text = match word.galley.rows.len() {
                    1 => word.text,
                    rows => format!("{} (in {rows} rows)", word.text),
                };
                (text, word.rect)
            })
            .collect();
        let header: Vec<&(String, egui::Rect)> =
            words.iter().filter(|(_, rect)| rect.top() < 70.0).collect();
        for (word, _) in &header {
            assert!(
                !word.ends_with(" rows)"),
                "{word} was broken across rows instead of wrapping whole"
            );
        }
        // The controls, and the glyphs painted where their icons would load. The kind
        // glyph at the far left is the only glyph that is not a control.
        const CONTROLS: [&str; 6] = ["Send", "Send to…", "Save", "Basic", "Advanced", "Export…"];
        type Placed<'a> = Vec<&'a (String, egui::Rect)>;
        let (right, left): (Placed, Placed) = header.iter().partition(|(word, rect)| {
            CONTROLS.contains(&word.as_str()) || (word == "⚠" && rect.left() > 300.0)
        });
        let edge = right
            .iter()
            .map(|(_, rect)| rect.left())
            .fold(f32::MAX, f32::min);
        let row_bottom = right
            .iter()
            .map(|(_, rect)| rect.bottom())
            .fold(f32::MIN, f32::max);
        assert!(
            left.iter().any(|(word, _)| word == "1 pending"),
            "the left group holds the state phrase that fills it: {header:?}"
        );
        for (word, rect) in &left {
            if rect.right() > edge {
                assert!(
                    rect.top() >= row_bottom - 1.0,
                    "{word:?} at {rect:?} runs under the controls, whose edge is {edge}"
                );
            }
        }
        assert!(
            left.iter().any(|(_, rect)| rect.top() >= row_bottom - 1.0),
            "at 720 px something has to wrap: {header:?}"
        );
    }

    /// The left group wraps only at the last stage. Until then the controls give up
    /// their words first, however wide the kind's own boxes make the left group.
    #[test]
    fn a_header_wraps_its_left_group_only_once_the_controls_are_short() {
        for width in (720..=1400).step_by(20) {
            let mut open = Open::file("Test Piano.npno", piano_bytes());
            open.width = width as f32;
            open.frame(Vec::new());
            let said = open.painted(Vec::new());
            let row = testing::where_(&said, "Test Piano");
            let size = said
                .iter()
                .find(|word| word.text.ends_with(" kB"))
                .expect("the size is painted");
            let wrapped = size.rect.top() > row.bottom();
            let short = !said.iter().any(|word| word.text == "Send to…");
            assert!(
                !wrapped || short,
                "at {width} px the size wrapped while the loud action kept its words"
            );
        }
    }

    /// The quiet actions go first, then the faces. The loud action keeps a short label
    /// and never becomes a bare glyph.
    #[test]
    fn a_narrowing_header_drops_labels_in_a_fixed_order() {
        let at = |width: f32| {
            let mut open = Open::fresh(Fresh::Program);
            open.width = width;
            open.twice()
        };

        let full = at(1100.0);
        assert!(full.contains(&"Export…".to_string()), "{full:?}");
        assert!(full.contains(&"Basic".to_string()));
        assert!(full.contains(&"Send to…".to_string()));

        let quiet = at(900.0);
        assert!(!quiet.contains(&"Export…".to_string()), "{quiet:?}");
        assert!(
            quiet.contains(&"Basic".to_string()),
            "the faces keep their labels"
        );
        assert!(quiet.contains(&"Send to…".to_string()));

        let faces = at(800.0);
        assert!(!faces.contains(&"Basic".to_string()), "{faces:?}");
        assert!(faces.contains(&"Send to…".to_string()));

        let narrow = at(700.0);
        assert!(!narrow.contains(&"Send to…".to_string()), "{narrow:?}");
        assert!(
            narrow.contains(&"Send".to_string()),
            "the loud action is never a bare glyph: {narrow:?}"
        );
    }

    /// The name box of a kept asset asks the browser to rename its file, and the name
    /// keeps the extension the box does not show.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn typing_in_the_name_box_asks_to_rename_the_file_and_keeps_its_extension() {
        let mut open = Open::fresh(Fresh::Program);
        open.place();
        assert_eq!(open.entity().name, "untitled.ne5p");

        let wanted = open.type_in_name_box("untitled", "X");
        assert_eq!(wanted.as_deref(), Some("Xuntitled.ne5p"));
        assert_eq!(
            open.entity().name,
            "untitled.ne5p",
            "the browser renames it, not the document"
        );

        open.rename(wanted.unwrap());
        let path = open
            .entity()
            .path
            .as_ref()
            .map(crate::store::LibPath::to_string);
        assert_eq!(path.as_deref(), Some("Xuntitled.ne5p"), "the file moves");
    }

    /// A rename from the name box leaves the document open as it was: its unsaved edit
    /// and the morph lens it shows.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_unsaved_edit_and_the_lens_survive_a_rename_from_the_name_box() {
        let mut open = Open::file("blank.ns4y", Fresh::Stage4Synth.bytes().unwrap());
        open.place();
        open.set(&[("synth_a_volume", "40"), ("synth_a_volume_wheel", "211")]);
        let edited = open.entity().bytes.to_vec();
        open.twice();
        open.state().fields.pretend_lens(0);

        let wanted = open.type_in_name_box("blank", "X").expect("a rename");
        open.rename(wanted);
        let words = open.twice();

        assert_eq!(open.entity().name, "Xblank.ns4y");
        assert!(open.entity().bytes[..] == edited[..], "the edit is kept");
        assert!(open.entity().is_unsaved(), "and still unsaved");
        assert!(
            words.iter().any(|word| word == "211"),
            "the lens still shows the wheel: {words:?}"
        );
    }

    /// A view of a keyboard slot has no file, so the rename of its file renames the view.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_view_of_a_slot_is_renamed_from_its_name_box_without_a_file() {
        let mut open = Open::empty();
        open.id = open.workspace.view(
            "Africa-Split.ne5p".into(),
            Origin::Device {
                class: ObjectClass::Program,
                at: Location { bank: 6, slot: 3 },
            },
            Fresh::Program.bytes().unwrap(),
            &mut open.log,
        );

        let wanted = open
            .type_in_name_box("Africa-Split", "X")
            .expect("a rename");
        open.rename(wanted);

        assert_eq!(open.entity().name, "XAfrica-Split.ne5p");
        assert!(open.workspace.is_view(open.id), "still a view");
        assert_eq!(open.entity().path, None, "with no file");
    }

    /// A name the library refuses leaves the asset as it was, and the box shows its name
    /// again rather than what was typed.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_refused_name_leaves_the_name_box_showing_the_assets_name() {
        let mut open = Open::fresh(Fresh::Program);
        open.place();

        let wanted = open.type_in_name_box("untitled", ":").expect("a rename");
        open.rename(wanted);
        let words = open.twice();

        assert_eq!(open.entity().name, "untitled.ne5p");
        assert!(words.iter().any(|word| word == "untitled"), "{words:?}");
        assert!(!words.iter().any(|word| word.contains(':')), "{words:?}");
    }

    /// The name box follows a rename made elsewhere, such as in the browser.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_name_box_follows_a_rename_made_in_the_browser() {
        let mut open = Open::fresh(Fresh::Program);
        open.place();
        open.twice();

        open.rename("Gig".into());
        let words = open.twice();

        assert_eq!(open.entity().name, "Gig.ne5p");
        assert!(words.iter().any(|word| word == "Gig"), "{words:?}");
        assert!(!words.iter().any(|word| word == "untitled"), "{words:?}");
    }

    /// A name still being typed stays in its box while another application is in front,
    /// and settles once the window is back.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_unfinished_name_is_still_in_its_box_after_the_window_was_left() {
        let mut open = Open::fresh(Fresh::Program);
        open.place();
        open.frame(Vec::new());
        open.frame(vec![open.on_name_box("untitled")]);
        open.frame(vec![egui::Event::Text("X".to_string())]);

        open.focused = false;
        let away = open.twice();
        open.focused = true;
        let wanted = open.wants(vec![testing::key(egui::Key::Enter)]).rename;

        assert!(away.iter().any(|word| word == "Xuntitled"), "{away:?}");
        assert_eq!(wanted.as_deref(), Some("Xuntitled.ne5p"));
    }

    /// Where the file stores the name, the box writes it through the format and leaves
    /// the asset's name alone.
    #[test]
    fn typing_in_a_samples_name_box_writes_the_name_the_file_stores() {
        let mut open = Open::file("whatever.nsmp", sample_bytes());
        let stored = |open: &Open| {
            sample::snapshot(open.entity().entity.as_deref().unwrap())
                .unwrap()
                .unwrap()
                .name
        };
        assert_eq!(stored(&open), "Marimba");

        open.frame(Vec::new());
        open.frame(vec![open.on_name_box("Marimba")]);
        open.frame(vec![egui::Event::Text("X".to_string())]);
        open.frame(vec![testing::key(egui::Key::Enter)]);

        assert_ne!(stored(&open), "Marimba", "the instrument was renamed");
        assert!(stored(&open).contains('X'), "{}", stored(&open));
        assert_eq!(
            open.entity().name,
            "whatever.nsmp",
            "the box does not rename the asset"
        );
    }

    /// A box holding a name its file stores, in two files of one kind.
    struct StoredName {
        file: &'static str,
        bytes: [Vec<u8>; 2],
        shown: [&'static str; 2],
    }

    fn stored_name_boxes() -> [StoredName; 3] {
        let sample = |name: &str| {
            let source = drawbar_format::wav::read_pcm16(&wav_bytes()).unwrap();
            let options = drawbar_format::formats::nsmp::encode::Options::new(name);
            let made = drawbar_format::formats::nsmp::encode::instrument(&source.samples, &options);
            made.unwrap().to_bytes().unwrap()
        };
        let piano = |name: &str| {
            let mut piano = drawbar_format::formats::npno::synthetic::Build::new().piano();
            let body = &mut piano.file.body.0;
            let old = b"Test Piano#Variant";
            assert_eq!(name.len(), old.len());
            let at = body.windows(old.len()).position(|held| held == old);
            body[at.unwrap()..][..old.len()].copy_from_slice(name.as_bytes());
            drawbar_format::to_bytes(&drawbar_format::Entity::Piano(piano)).unwrap()
        };
        let pianos = || [piano("Test Piano#Variant"), piano("Blue Grand#Another")];
        [
            StoredName {
                file: "a.nsmp",
                bytes: [sample("Marimba"), sample("Ukulele")],
                shown: ["Marimba", "Ukulele"],
            },
            StoredName {
                file: "a.npno",
                bytes: pianos(),
                shown: ["Test Piano", "Blue Grand"],
            },
            StoredName {
                file: "a.npno",
                bytes: pianos(),
                shown: ["Variant", "Another"],
            },
        ]
    }

    #[test]
    fn escape_in_a_stored_name_box_leaves_the_name_alone() {
        for StoredName { file, bytes, shown } in stored_name_boxes() {
            let ([bytes, _], [shown, _]) = (bytes, shown);
            for (key, renames) in [(egui::Key::Enter, true), (egui::Key::Escape, false)] {
                let mut open = Open::file(file, bytes.clone());
                open.frame(Vec::new());
                open.frame(vec![open.on_name_box(shown)]);
                open.frame(vec![egui::Event::Text("X".to_string())]);
                open.frame(vec![testing::key(key)]);
                open.frame(Vec::new());

                assert_eq!(open.entity().is_unsaved(), renames, "{shown}, {key:?}");
                let old = open.said.iter().any(|word| word.text == shown);
                assert_eq!(old, !renames, "{shown}, {key:?}: the box");
            }
        }
    }

    #[test]
    fn escape_in_a_name_box_takes_its_refusal_away() {
        let [_, piano, _] = stored_name_boxes();
        let ([bytes, _], [shown, _]) = (piano.bytes, piano.shown);
        let mut open = Open::file(piano.file, bytes);
        open.frame(Vec::new());
        open.frame(vec![open.on_name_box(shown)]);
        open.frame(vec![egui::Event::Text("#".to_string())]);
        open.frame(vec![testing::key(egui::Key::Enter)]);
        open.frame(Vec::new());
        assert!(open.document.refusal().is_some(), "a name holds no #");

        open.frame(vec![open.on_name_box("#Test Piano")]);
        open.frame(vec![testing::key(egui::Key::Escape)]);
        open.frame(Vec::new());
        assert_eq!(open.document.refusal(), None);
        assert!(open.said.iter().any(|word| word.text == shown));
    }

    #[test]
    fn escape_in_an_untouched_name_box_keeps_another_refusal() {
        let mut open = Open::file("whatever.nsmp", sample_bytes());
        open.frame(Vec::new());
        open.document.refused(Some("out of range".to_string()));
        open.frame(Vec::new());
        open.frame(vec![open.on_name_box("Marimba")]);
        open.frame(vec![testing::key(egui::Key::Escape)]);
        assert_eq!(open.document.refusal(), Some("out of range"));
    }

    #[test]
    fn undo_in_an_address_box_brings_back_no_address_from_another_set_list() {
        let command_z = egui::Event::Key {
            key: egui::Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::COMMAND,
        };
        let list = |at: &str| {
            let fresh = Fresh::SetList.bytes().unwrap();
            setlist::apply(&fresh, &[("slot1".to_string(), at.to_string())]).unwrap()
        };
        // The first entry's bank, then its slot.
        for (first, second, shown, other) in [("7:1", "8:1", "7", "8"), ("1:7", "1:8", "7", "8")] {
            let mut open = Open::file("a.ne5t", list(first));
            open.frame(Vec::new());
            open.frame(vec![open.on_name_box(shown)]);
            open.frame(vec![
                testing::key(egui::Key::Delete),
                egui::Event::Text("6".to_string()),
            ]);
            open.frame(vec![testing::key(egui::Key::Enter)]);
            assert!(open.entity().is_unsaved(), "{first}: the first is changed");

            let origin = Origin::File("b.ne5t".to_string());
            let bytes = list(second);
            open.id = (open.workspace).ingest("b.ne5t".to_string(), origin, bytes, &mut open.log);
            open.frame(Vec::new());
            open.frame(Vec::new());
            open.frame(vec![open.on_name_box(other)]);
            open.frame(vec![command_z.clone()]);
            open.frame(vec![testing::key(egui::Key::Enter)]);
            assert!(!open.entity().is_unsaved(), "{second}: the second is not");
        }
    }

    #[test]
    fn undo_in_a_stored_name_box_brings_back_no_name_from_another_file() {
        for StoredName { file, bytes, shown } in stored_name_boxes() {
            let ([first, second], [shown, other]) = (bytes, shown);
            let mut open = Open::file(file, first);
            open.frame(Vec::new());
            open.frame(vec![open.on_name_box(shown)]);
            open.frame(vec![egui::Event::Text("X".to_string())]);
            open.frame(vec![testing::key(egui::Key::Enter)]);
            assert!(open.entity().is_unsaved(), "{shown}: the first is renamed");

            let name = format!("other {file}");
            let origin = Origin::File(name.clone());
            open.id = open.workspace.ingest(name, origin, second, &mut open.log);
            open.frame(Vec::new());
            open.frame(Vec::new());
            open.frame(vec![open.on_name_box(other)]);
            open.frame(vec![egui::Event::Key {
                key: egui::Key::Z,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND,
            }]);
            open.frame(vec![testing::key(egui::Key::Enter)]);
            assert!(!open.entity().is_unsaved(), "{other}: the second is not");
        }
    }

    /// Where the instrument stores no name, its name box renames the asset, the only
    /// name such an instrument has.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_sample_storing_no_name_renames_the_asset_from_its_name_box() {
        let mut open = Open::file("whatever.nsmp", nameless_sample_bytes());
        let wanted = open.type_in_name_box("whatever", "X").expect("a rename");
        open.rename(wanted);

        assert_eq!(open.document.refusal(), None);
        let renamed = open.entity().name.clone();
        assert!(renamed.contains('X'), "the asset was renamed: {renamed}");
        assert!(renamed.ends_with(".nsmp"), "the extension stays: {renamed}");
    }

    /// ⚠️ A stored name box is limited to the field's length in bytes. A box counting
    /// characters would accept an accented name twice that long, and the format would
    /// refuse it only after the whole name was typed.
    #[test]
    fn a_stored_name_box_holds_no_more_bytes_than_the_field_does() {
        let mut open = Open::file("whatever.nsmp", sample_bytes());
        let held = |open: &Open| {
            sample::snapshot(open.entity().entity.as_deref().expect("it decoded"))
                .expect("an instrument")
                .expect("it reads")
        };
        let limit = held(&open).max_name_len.expect("the file stores a name");
        assert!(limit > 2, "there is room for an accented letter");

        open.frame(Vec::new());
        open.frame(vec![open.on_name_box("Marimba")]);
        open.frame(vec![egui::Event::Text("é".repeat(limit))]);
        open.frame(vec![testing::key(egui::Key::Enter)]);

        let stored = held(&open).name;
        assert!(stored.contains('é'), "é was stored: {stored:?}");
        assert!(stored.len() <= limit, "{} bytes: {stored:?}", stored.len());
        assert_eq!(
            open.document.refusal(),
            None,
            "the box never passes the field more bytes than it holds"
        );
    }

    /// The bottom-right corner of the page a document draws in, which is inside a
    /// note's box only if the box fills the page.
    const PAGE_CORNER: egui::Pos2 = egui::pos2(SCREEN.x - 24.0, SCREEN.y - 24.0);

    fn render_view(sets: &[(&str, &str)], kind: Fresh, face: Face) {
        let mut open = Open::fresh(kind);
        open.document.views.insert(open.id, face);
        if !sets.is_empty() {
            open.set(sets);
        }
        open.twice();
    }

    #[test]
    fn a_program_document_paints_for_every_organ_the_panel_offers() {
        for organ in ["B3", "B3Bass", "Vox", "Farfisa", "Pipe", "unknown (6)"] {
            render(&[("center_panel.organ_type", organ)], Fresh::Program);
        }
    }

    /// A part pointed at each instrument in turn: every section opens at least once.
    #[test]
    fn a_program_document_paints_with_each_part_in_use() {
        for instrument in ["Organ", "Piano", "Sample"] {
            render(&[("center_panel.upper_part", instrument)], Fresh::Program);
        }
    }

    #[test]
    fn the_header_counts_the_fields_that_differ_from_the_saved_bytes() {
        let mut open = Open::fresh(Fresh::Program);
        let said = open.twice();
        assert!(
            !said.iter().any(|word| word.ends_with("pending")),
            "nothing has been touched: {said:?}"
        );

        open.set(&[("center_panel.gain", "96")]);
        let said = open.twice();
        assert!(said.iter().any(|word| word == "1 pending"), "{said:?}");
        assert!(
            !said.iter().any(|word| word == "edited"),
            "a field document counts what moved: {said:?}"
        );

        open.set(&[("center_panel.split", "true")]);
        let said = open.twice();
        assert!(said.iter().any(|word| word == "2 pending"), "{said:?}");
    }

    /// Where the page under the header starts: the top of the first field's caption.
    fn page_top(said: &[Word]) -> f32 {
        testing::where_(said, "LOWER PLAYS").top()
    }

    /// A program in a folder whose long path leaves the header's left group little room,
    /// with one field pending, drawn until its header has settled, and then a second
    /// field changed and not yet drawn.
    fn before_a_count_change(width: f32) -> (Open, f32) {
        let mut open = Open::file(
            "/Users/x/Music/Keyboards/Electro 5/Sunday Service/Africa-Split.ne5p",
            Fresh::Program.bytes().unwrap(),
        );
        open.width = width;
        open.set(&[("center_panel.gain", "96")]);
        open.painted(Vec::new());
        let top = page_top(&open.painted(Vec::new()));
        open.set(&[("center_panel.split", "true")]);
        (open, top)
    }

    /// A header whose words change starts again from its widest stage, and steps down
    /// until its left group fits.
    #[test]
    fn a_header_settles_in_the_frame_its_pending_count_changes() {
        let mut restaged = 0;
        for width in (760..=1300).step_by(10) {
            let (mut open, _) = before_a_count_change(width as f32);
            let (output, _) = open.run(Vec::new());
            restaged += usize::from(output.platform_output.num_completed_passes > 1);
            assert!(
                !output.platform_output.requested_discard(),
                "at {width} wide the frame was shown while its header still asked for another"
            );
            let shown = page_top(&testing::painted(&output));
            let next = page_top(&open.painted(Vec::new()));
            assert_eq!(shown, next, "at {width} wide the page moved a frame later");
        }
        assert!(restaged > 0, "no width made the header draw twice");
    }

    /// A pass that is thrown away still reads the pointer, so it lays the page out where
    /// the last frame did. A frame that runs out of passes shows that, and asks for the
    /// next frame at once.
    #[test]
    fn a_header_still_settling_leaves_the_page_where_it_was() {
        let mut unsettled = 0;
        for width in (760..=1300).step_by(10) {
            let (mut open, before) = before_a_count_change(width as f32);
            open.ctx.options_mut(|options| {
                options.max_passes = std::num::NonZeroUsize::new(2).unwrap();
            });
            let (output, _) = open.run(Vec::new());
            let shown = page_top(&testing::painted(&output));
            assert_eq!(shown, before, "at {width} wide the page moved");
            if output.platform_output.requested_discard() {
                unsettled += 1;
                // egui hands a pass's repaint causes over when the next pass starts.
                open.ctx
                    .options_mut(|options| options.max_passes = 1.try_into().unwrap());
                open.run(Vec::new());
                let asked = open.ctx.repaint_causes();
                assert!(
                    asked.iter().any(|cause| cause.file.ends_with("header.rs")),
                    "at {width} wide: {asked:?}"
                );
            }
        }
        assert!(
            unsettled > 0,
            "no width left the header unsettled after two passes"
        );
    }

    /// A group is not in use when the file's state leaves its controls without effect.
    /// Basic folds it away, and the registration in use is drawn.
    #[test]
    fn a_group_the_instrument_is_not_using_is_not_drawn() {
        let mut open = Open::fresh(Fresh::Program);
        let said = open.twice();
        assert!(
            said.iter().any(|word| word == "B3 · Preset 1"),
            "the B3 registrations are in use: {said:?}"
        );
        assert!(
            !said.iter().any(|word| word.contains("Vox")),
            "a B3 program keeps the other models' registrations out of sight: {said:?}"
        );
    }

    /// Advanced opens on the file's own record, and the table under it holds every
    /// field, including those Basic hides, with a count of how many that is.
    #[test]
    fn the_advanced_face_holds_the_record_and_the_fields_basic_hides() {
        let mut open = Open::fresh(Fresh::Program);
        open.document.views.insert(open.id, Face::Advanced);
        let said = open.twice();
        let reading = said
            .iter()
            .find(|word| word.contains("hidden from Basic"))
            .unwrap_or_else(|| panic!("the table counts what Basic does not draw: {said:?}"));
        assert!(!reading.contains("· 0 hidden"), "{reading}");
        for section in ["About this file", "Every field"] {
            assert!(
                said.iter().any(|word| word == section),
                "{section}: {said:?}"
            );
        }
    }

    /// The body is the longest block, so it comes last.
    #[test]
    fn the_advanced_face_reads_from_the_record_down_to_the_body() {
        let mut open = Open::fresh(Fresh::Program);
        open.document.views.insert(open.id, Face::Advanced);
        open.frame(Vec::new());
        let placed = open.painted(Vec::new());
        let top = |word: &str| testing::where_(&placed, word).top();

        let order = ["About this file", "Container", "Every field"];
        for pair in order.windows(2) {
            assert!(
                top(pair[0]) < top(pair[1]),
                "{} is not above {}",
                pair[0],
                pair[1],
            );
        }
    }

    #[test]
    fn every_column_of_the_advanced_face_reads_down_from_its_heading() {
        let mut open = Open::fresh(Fresh::Program);
        open.document.views.insert(open.id, Face::Advanced);
        open.frame(Vec::new());
        let placed = open.painted(Vec::new());
        let left = |word: &str| testing::where_(&placed, word).left();

        let edge = left("Format");
        for word in ["Fields", "Layout", "Stored at", "Instrument", "PATH"] {
            assert_eq!(left(word), edge, "{word} is not aligned with Format");
        }
        assert!(
            left("program v4") > edge,
            "the value column starts right of the labels"
        );

        for (head, cell) in [
            ("PATH", "center_panel.lower_part"),
            ("BITS", "0..=2"),
            ("CONTROL", "selector"),
            ("RAW", "Organ"),
        ] {
            let under = left(head);
            assert!(
                placed
                    .iter()
                    .any(|word| word.text == cell && word.rect.left() == under),
                "no {cell} cell is aligned under {head} at {under}",
            );
        }
    }

    /// The playing registration says so, and the other offers a switch to it.
    #[test]
    fn both_stored_alternatives_paint_and_the_playing_one_says_so() {
        let mut open = Open::fresh(Fresh::Program);
        let said = open.twice();
        for title in ["B3 · Preset 1", "B3 · Preset 2"] {
            assert!(said.iter().any(|word| word == title), "{title}: {said:?}");
        }
        assert!(said.iter().any(|word| word == "playing"), "{said:?}");
        assert!(said.iter().any(|word| word == "select"), "{said:?}");
    }

    /// The lens shows each morphed control's value under one performance control, and a
    /// banner above the sections says so.
    #[test]
    fn the_morph_lens_shows_what_a_control_becomes_under_the_wheel() {
        let mut open = Open::file("blank.ns4y", Fresh::Stage4Synth.bytes().unwrap());
        open.set(&[("synth_a_volume", "40"), ("synth_a_volume_wheel", "211")]);
        let panel = open.twice();
        assert!(
            !panel.iter().any(|word| word == "211"),
            "without the lens, the panel value shows: {panel:?}"
        );

        open.state().fields.pretend_lens(0);
        let wheel = open.twice();
        assert!(wheel.iter().any(|word| word == "211"), "{wheel:?}");
        assert!(
            wheel
                .iter()
                .any(|word| word.contains("writes the morph slot")),
            "the banner says where an edit lands: {wheel:?}"
        );
    }

    /// Real files hold unnamed positions, and that spelling is the only way to write one
    /// back.
    #[test]
    fn a_position_the_library_cannot_name_is_shown() {
        let mut open = Open::fresh(Fresh::Program);
        open.set(&[("center_panel.organ_type", "unknown (6)")]);
        let said = open.twice();
        assert!(
            said.iter().any(|word| word == "unrecognized value (6)"),
            "{said:?}"
        );
    }

    /// A field with no label is named after its path, in the type every caption uses.
    #[test]
    fn a_path_with_no_label_is_captioned_like_any_other() {
        let mut open = Open::file("blank.ns4y", Fresh::Stage4Synth.bytes().unwrap());
        open.frame(Vec::new());
        let output = open.output(Vec::new());
        assert!(!strings::known("synth_a_volume"));
        let font = testing::painted(&output)
            .into_iter()
            .find(|word| word.text == "SYNTH A VOLUME")
            .expect("the caption is painted")
            .galley
            .job
            .sections[0]
            .format
            .font_id
            .family
            .clone();
        assert_eq!(font, egui::FontFamily::Proportional);
    }

    #[test]
    fn every_section_of_a_stage_program_is_open_and_named_in_the_nav() {
        let bytes = Fresh::Stage4Program.bytes().unwrap();
        let (registry, _) = fields::apply(&bytes, &[]).unwrap();
        let resolved = drawbar_format::formats::ns4::program::PANEL.resolve(&registry);
        let titles: Vec<&str> = resolved
            .sections
            .iter()
            .filter(|section| section.relevant)
            .map(|section| section.group.title)
            .collect();
        assert!(titles.len() > 1, "{titles:?}");

        let mut open = Open::file("blank.ns4p", bytes);
        let said = open.twice();
        for title in titles {
            let drawn = said.iter().filter(|word| *word == title).count();
            assert!(
                drawn >= 2,
                "{title} was painted {drawn} times; expected the nav chip and the heading",
            );
        }
    }

    /// The Advanced face paints for a program with an edit and for a settings file
    /// without one, including the container grid and the folded dump.
    #[test]
    fn the_advanced_face_paints() {
        render_view(
            &[("center_panel.gain", "96")],
            Fresh::Program,
            Face::Advanced,
        );
        render_view(&[], Fresh::Settings, Face::Advanced);
    }

    /// Anything with a panel offers both faces. Bytes that did not decode offer only
    /// Advanced, which holds their record.
    #[test]
    fn the_faces_offered_are_the_ones_the_asset_has() {
        let Bench {
            mut workspace,
            mut log,
            ..
        } = Bench::new();

        let offered = |workspace: &Workspace, id: u64| -> Vec<&'static str> {
            faces(shape(workspace.get(id).unwrap()))
                .iter()
                .map(|face| face.label())
                .collect()
        };

        let program = workspace.create(Fresh::Program, &mut log).unwrap();
        assert_eq!(offered(&workspace, program), ["Basic", "Advanced"]);

        let song = workspace.ingest(
            "blank.ne5t".into(),
            Origin::File("blank.ne5t".into()),
            Fresh::SetList.bytes().unwrap(),
            &mut log,
        );
        assert_eq!(
            offered(&workspace, song),
            ["Basic", "Advanced"],
            "the four entries, and the record with the addresses as stored"
        );

        let stub = workspace.ingest(
            "blank.ns3s".into(),
            Origin::File("blank.ns3s".into()),
            crate::fields::blank::stage3_song(),
            &mut log,
        );
        assert_eq!(
            offered(&workspace, stub),
            ["Basic", "Advanced"],
            "a body no registry describes still says so, and shows its bytes"
        );

        let junk = workspace.ingest(
            "junk.bin".into(),
            Origin::File("junk.bin".into()),
            junk_bytes(),
            &mut log,
        );
        assert_eq!(offered(&workspace, junk), ["Advanced"]);
    }

    /// A document opens on the face it was left on, or Basic if it was never left on
    /// one. When that face is not offered, it falls back to one that is.
    #[test]
    fn a_document_falls_back_to_a_face_it_has() {
        let both = [Face::Basic, Face::Advanced];
        assert_eq!(showing(&both, Face::default()), Face::Basic);
        assert_eq!(showing(&both, Face::Advanced), Face::Advanced);

        let record_only = [Face::Advanced];
        for left_on in [Face::Basic, Face::Advanced] {
            assert_eq!(showing(&record_only, left_on), Face::Advanced);
        }
    }

    /// A cell the library refuses stays open with what was typed in it, because that is
    /// the only copy of what the user meant.
    #[test]
    fn a_refused_cell_keeps_its_error() {
        let mut open = Open::fresh(Fresh::Program);
        open.frame(Vec::new());
        let (id, before) = (open.id, open.entity().bytes.to_vec());

        // The same call the frame makes, so this covers how the table handles the
        // library's answer.
        let refused = open.document.apply(
            id,
            vec![("center_panel.gain".into(), "200".into())],
            &mut open.workspace,
            &mut open.log,
        );
        assert!(refused.is_err());
        assert!(
            refused.as_ref().unwrap_err().contains("0 .. 127"),
            "the library's message reaches the user: {refused:?}"
        );
        assert_eq!(
            open.entity().bytes,
            before,
            "a refused value leaves the file untouched"
        );
        open.document.advanced.settled(refused);
        assert!(open.document.refusal().is_some());

        let taken = open.document.apply(
            id,
            vec![("center_panel.gain".into(), "96".into())],
            &mut open.workspace,
            &mut open.log,
        );
        assert!(taken.is_ok());
        open.document.advanced.settled(taken);
        assert!(open.document.refusal().is_none());
    }

    /// A set that writes a field's current value is not an edit: the asset keeps its
    /// bytes and the stamp that caches are keyed on.
    #[test]
    fn a_set_that_leaves_the_bytes_alone_is_not_an_edit() {
        let Bench {
            mut workspace,
            mut log,
            ..
        } = Bench::new();
        let mut document = Document::default();
        let id = workspace.create(Fresh::Program, &mut log).expect("a fresh");

        let entity = workspace.get(id).expect("it is open");
        let (stamp, bytes) = (entity.stamp, entity.bytes.clone());
        let held = fields::apply(&bytes, &[]).expect("it decodes").0;
        let gain = held
            .iter()
            .find(|field| field.path == "center_panel.gain")
            .expect("a gain field")
            .value
            .clone();

        let outcome = document.apply(
            id,
            vec![("center_panel.gain".into(), gain)],
            &mut workspace,
            &mut log,
        );
        assert!(outcome.is_ok(), "{outcome:?}");

        let entity = workspace.get(id).expect("it is open");
        assert_eq!(entity.bytes, bytes);
        assert_eq!(entity.stamp, stamp, "the stamp did not change");
        assert!(!entity.is_unsaved());
    }

    /// ⚠️ The tab strip and the body are two scroll regions in one `Ui`. On one id they
    /// would share scroll state, and the wheel over the document would scroll the tab
    /// strip.
    #[test]
    fn the_tab_strip_and_the_document_body_scroll_independently() {
        let Bench {
            ctx,
            mut workspace,
            mut device,
            mut log,
            ..
        } = Bench::new();
        let mut document = Document::default();
        let mut tabs = crate::tabs::Tabs::default();
        let queue = Queue::default();

        let id = workspace.create(Fresh::Program, &mut log).unwrap();
        tabs.open(id);

        let mut ids = None;
        for frame in 0..4 {
            // The first frame lays the document out; the rest wheel over its middle.
            let events = match frame {
                0 => Vec::new(),
                _ => vec![
                    egui::Event::PointerMoved(egui::pos2(900.0, 400.0)),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, -200.0),
                        modifiers: egui::Modifiers::default(),
                    },
                ],
            };
            testing::run(&ctx, testing::screen(SCREEN, events), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    ids = Some((
                        ui.make_persistent_id(egui::Id::new(crate::tabs::SCROLL)),
                        ui.make_persistent_id(egui::Id::new(PAGE))
                            .with(egui::Id::new(SCROLL)),
                    ));
                    tabs.ui(
                        ui,
                        &workspace,
                        &crate::folders::Folders::default(),
                        true,
                        &mut Vec::new(),
                    );
                    ui.separator();
                    document.ui(
                        ui,
                        id,
                        &mut workspace,
                        &mut device,
                        &mut log,
                        &Around {
                            sync: &Rows::default(),
                            queue: &queue,
                            builds: &crate::builds::Builds::default(),
                            folders: &crate::folders::Folders::default(),
                        },
                    );
                });
            });
        }

        let (strip, body) = ids.expect("the panel drew");
        assert_ne!(strip, body, "one state each");
        let offset = |id| egui::scroll_area::State::load(&ctx, id).map(|state| state.offset.y);
        assert_eq!(offset(strip), Some(0.0), "the strip has nothing to scroll");
        assert!(
            offset(body).is_some_and(|y| y > 0.0),
            "the body scrolled: {:?}",
            offset(body)
        );
    }

    /// A program stores its piano's id, and the piano is named by the file or slot whose
    /// name hashes to it. 0x92e0cba2 is the `library_id` of `drawbar-tine`.
    #[test]
    fn a_pianos_name_is_that_of_the_file_or_slot_its_id_hashes_from() {
        let Bench {
            mut workspace,
            mut device,
            mut log,
            ..
        } = Bench::new();
        let bytes = Fresh::Program.bytes().unwrap();
        let fields = fields::apply(&bytes, &[(panel::PIANO_ID.into(), "0x92e0cba2".into())])
            .unwrap()
            .0;
        let named = |workspace: &Workspace, device: &Device| {
            piano_lookup(Some(&fields), workspace, device).name
        };
        assert_eq!(
            named(&workspace, &device),
            None,
            "no piano goes by that name"
        );

        device.pretend_lengths(ObjectClass::Piano, 4, &[Some(("drawbar-tine", 1000))]);
        assert_eq!(named(&workspace, &device).as_deref(), Some("drawbar-tine"));

        let offline = Device::new(egui::Context::default());
        workspace.ingest(
            "drawbar-tine.npno".into(),
            Origin::Fresh,
            crate::testing::piano(1),
            &mut log,
        );
        assert_eq!(
            named(&workspace, &offline).as_deref(),
            Some("drawbar-tine"),
            "a piano file on this computer"
        );
    }

    /// A program's name for its piano is worked out, so a document asks the instrument
    /// nothing about what its slot plays.
    #[test]
    fn a_document_from_a_slot_asks_nothing_about_what_it_plays() {
        let at = Location { bank: 6, slot: 3 };
        let mut open = Open::empty();
        open.device.pretend_attached();
        let bytes = Fresh::Program.bytes().unwrap();
        let (_, plays) = fields::apply(&bytes, &[("piano_panel.id".into(), "16909060".into())])
            .expect("a program can name a piano");
        open.id = open.workspace.ingest(
            "Africa-Split.ne5p".into(),
            Origin::Device {
                class: ObjectClass::Program,
                at,
            },
            plays,
            &mut open.log,
        );

        open.frame(Vec::new());
        let asked = open
            .device
            .queued()
            .into_iter()
            .filter(|cmd| matches!(cmd, crate::device::DeviceCmd::Deps { .. }))
            .count();
        assert_eq!(asked, 0);
    }

    /// Without a scan, the dial stays numeric and never shows a guessed name.
    #[test]
    fn the_model_dial_lists_the_scanned_pianos_of_the_current_category() {
        let Bench {
            mut workspace,
            mut device,
            mut log,
            ..
        } = Bench::new();

        let id = workspace.create(Fresh::Program, &mut log).unwrap();
        let bytes = workspace.get(id).unwrap().bytes.to_vec();
        let fields = fields::apply(&bytes, &[]).unwrap().0;

        let unscanned = piano_lookup(Some(&fields), &workspace, &device);
        assert!(unscanned.models.is_empty());

        // A fresh program's category sits at stored position 0, so its bank is 1.
        device.pretend_scanned(ObjectClass::Piano, 1, &["Royal Grand", "", "White Grand"]);
        let scanned = piano_lookup(Some(&fields), &workspace, &device);
        assert_eq!(
            scanned.models,
            vec![
                (0, "Royal Grand".to_string()),
                (2, "White Grand".to_string())
            ],
            "empty slots keep their positions"
        );
        assert!(scanned.scan_disagrees.is_none(), "the id is 0");

        let mut other = Device::new(egui::Context::default());
        other.pretend_scanned(ObjectClass::Piano, 3, &["Clav D6"]);
        let elsewhere = piano_lookup(Some(&fields), &workspace, &other);
        assert!(
            elsewhere.models.is_empty(),
            "another bank, another category"
        );
    }

    #[test]
    fn dials_pointing_away_from_the_piano_the_id_names_are_called_out() {
        let Bench {
            workspace,
            mut device,
            ..
        } = Bench::new();
        let white = crate::plays::slot_key(ObjectClass::Piano, "White Grand").1;
        let sets = [
            (panel::PIANO_ID.into(), white.to_string()),
            (panel::PIANO_MODEL.into(), "0".into()),
        ];
        let fields = fields::apply(&Fresh::Program.bytes().unwrap(), &sets)
            .unwrap()
            .0;
        device.pretend_scanned(ObjectClass::Piano, 1, &["Royal Grand", "", "White Grand"]);

        let lookup = piano_lookup(Some(&fields), &workspace, &device);
        assert_eq!(lookup.name.as_deref(), Some("White Grand"));
        assert_eq!(lookup.scan_disagrees.as_deref(), Some("Royal Grand"));
    }

    #[test]
    fn a_sample_id_shows_the_name_of_the_sample_it_names() {
        let Bench {
            workspace,
            mut device,
            ..
        } = Bench::new();
        let marimba = crate::plays::slot_key(ObjectClass::Sample, "Marimba").1;
        let sets = [(panel::SAMPLE_ID.into(), marimba.to_string())];
        let fields = fields::apply(&Fresh::Program.bytes().unwrap(), &sets)
            .unwrap()
            .0;
        let stored = fields
            .iter()
            .find(|field| field.path == panel::SAMPLE_ID)
            .unwrap();
        assert_eq!(
            piano_lookup(Some(&fields), &workspace, &device).names(stored),
            None,
            "nothing goes by it yet"
        );

        device.pretend_lengths(ObjectClass::Sample, 1, &[Some(("Marimba", 1000))]);
        let lookup = piano_lookup(Some(&fields), &workspace, &device);
        assert_eq!(lookup.names(stored), Some("Marimba"));
    }

    #[test]
    fn a_zero_id_shows_the_dialed_piano() {
        let Bench {
            workspace,
            mut device,
            ..
        } = Bench::new();
        let bytes = Fresh::Program.bytes().unwrap();
        let fields = fields::apply(&bytes, &[(panel::PIANO_ID.into(), "0".into())])
            .unwrap()
            .0;
        let stored = fields
            .iter()
            .find(|field| field.path == panel::PIANO_ID)
            .unwrap();
        assert_eq!(
            piano_lookup(Some(&fields), &workspace, &device).names(stored),
            None,
            "no instrument to dial"
        );

        device.pretend_scanned(ObjectClass::Piano, 1, &["Royal Grand"]);
        let lookup = piano_lookup(Some(&fields), &workspace, &device);
        assert_eq!(lookup.names(stored), Some("Royal Grand"));
    }

    /// 0x92e0cba2 is the `library_id` of `drawbar-tine`.
    #[test]
    fn moving_the_piano_dials_points_the_id_at_the_piano_now_there() {
        let Bench {
            mut workspace,
            mut device,
            mut log,
            ..
        } = Bench::new();
        let id = workspace.create(Fresh::Program, &mut log).unwrap();
        let bytes = workspace.get(id).unwrap().bytes.to_vec();
        let plays_royal = [(panel::PIANO_ID.to_string(), "0x01020304".to_string())];
        let fields = fields::apply(&bytes, &plays_royal).unwrap().0;

        device.pretend_scanned(ObjectClass::Piano, 1, &["Royal Grand", "", "drawbar-tine"]);
        let follows = |device: &Device, sets: &[(&str, &str)]| {
            let sets: Sets = sets
                .iter()
                .map(|(path, value)| (path.to_string(), value.to_string()))
                .collect();
            piano_follows(&sets, &fields, device).map(|(_, id)| id)
        };

        assert_eq!(
            follows(&device, &[(panel::PIANO_MODEL, "2")]),
            Some(0x92e0_cba2_u32.to_string()),
            "the id of the name the scan read there"
        );
        assert_eq!(
            follows(&device, &[(panel::PIANO_MODEL, "1")]),
            Some("0".to_string()),
            "an empty position"
        );
        assert_eq!(
            follows(&device, &[(panel::PIANO_CATEGORY, "Upright")]),
            Some("0".to_string()),
            "a bank nobody scanned"
        );
        assert_eq!(
            follows(
                &device,
                &[(panel::PIANO_MODEL, "2"), (panel::PIANO_ID, "5")]
            ),
            None,
            "an edit that sets the id keeps it"
        );
        assert_eq!(follows(&device, &[("piano_panel.touch", "2")]), None);

        device.pretend_scanned(ObjectClass::Piano, 2, &["drawbar-tine"]);
        assert_eq!(
            follows(&device, &[(panel::PIANO_CATEGORY, "Upright")]),
            Some(0x92e0_cba2_u32.to_string()),
            "the Type dial counts in its own bank"
        );
    }

    /// ⚠️ A cell being edited belongs to the document it was opened in. One table serves
    /// every tab, and two programs declare the same paths, so a half-typed value must be
    /// dropped on a switch. Otherwise it follows the user into the next tab and lands
    /// there on Enter.
    #[test]
    fn a_half_typed_cell_does_not_follow_the_operator_into_the_next_document() {
        let Bench {
            ctx,
            mut workspace,
            mut device,
            mut log,
            ..
        } = Bench::new();
        let mut document = Document::default();

        let queue = Queue::default();

        let first = workspace.create(Fresh::Program, &mut log).unwrap();
        let second = workspace.create(Fresh::Program, &mut log).unwrap();

        let mut show = |document: &mut Document, id: u64| {
            testing::run(&ctx, egui::RawInput::default(), |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    document.ui(
                        ui,
                        id,
                        &mut workspace,
                        &mut device,
                        &mut log,
                        &Around {
                            sync: &Rows::default(),
                            queue: &queue,
                            builds: &crate::builds::Builds::default(),
                            folders: &crate::folders::Folders::default(),
                        },
                    );
                });
            });
        };

        show(&mut document, first);
        document.advanced.pretend_editing("center_panel.gain", "0");
        assert_eq!(document.advanced.editing(), Some("center_panel.gain"));

        show(&mut document, second);
        assert_eq!(document.advanced.editing(), None, "dropped on the switch");
    }

    /// ⚠️ Only an Enter in the cell submits it. A refused cell stays open with what was
    /// typed, and an Enter read from the window would submit it again, and log the
    /// refusal again, wherever the user was typing.
    #[test]
    fn an_enter_elsewhere_does_not_submit_a_refused_cell_again() {
        let mut open = Open::fresh(Fresh::Program);
        open.document.views.insert(open.id, Face::Advanced);
        open.frame(Vec::new());
        open.document
            .advanced
            .pretend_editing("center_panel.gain", "200");
        // One frame takes the focus the cell asked for, the next types Enter in it.
        open.frame(Vec::new());
        open.frame(vec![testing::key(egui::Key::Enter)]);
        assert!(open.document.refusal().is_some(), "the library refused 200");
        assert_eq!(
            open.document.advanced.editing(),
            Some("center_panel.gain"),
            "and the cell keeps what was typed"
        );

        // Move the focus to the header's name box; the cell stays open behind it.
        open.frame(Vec::new());
        open.frame(vec![open.on_name_box("untitled")]);
        let said = open.log.len();
        open.frame(vec![testing::key(egui::Key::Enter)]);
        assert_eq!(open.log.len(), said, "nothing was submitted a second time");
    }

    /// The registry spells an id in decimal; a person spells it the way `drawbar-cli deps` does.
    #[test]
    fn a_library_id_reads_in_either_spelling() {
        assert_eq!(library_id("16909060"), Some(0x0102_0304));
        assert_eq!(library_id("0x01020304"), Some(0x0102_0304));
        assert_eq!(library_id(" 0 "), Some(0));
        assert_eq!(library_id("nothing"), None);
    }

    /// Paint a document over bytes the workspace has no fresh default for.
    fn render_file(name: &str, bytes: Vec<u8>, face: Face) {
        let mut open = Open::file(name, bytes);
        open.document.views.insert(open.id, face);
        open.twice();
    }

    /// The Stage bodies have no panel of their own here, so their field table is the
    /// registry's alone.
    #[test]
    fn a_stage_document_paints_from_the_registry_alone() {
        for (name, bytes) in [
            ("blank.ns2p", Fresh::Stage2Program.bytes().unwrap()),
            ("blank.ns3y", Fresh::Stage3Synth.bytes().unwrap()),
            ("blank.ns4p", Fresh::Stage4Program.bytes().unwrap()),
            ("blank.ns4o", Fresh::Stage4Organ.bytes().unwrap()),
            ("blank.ns4n", Fresh::Stage4Piano.bytes().unwrap()),
            ("blank.ns4y", Fresh::Stage4Synth.bytes().unwrap()),
        ] {
            render_file(name, bytes, Face::Advanced);
        }
    }

    /// An Electro 5 set list's view shows its four entries and does not come from the
    /// registry, which lists nothing for that body. Both faces paint.
    #[test]
    fn a_set_list_has_its_own_view() {
        let bytes = Fresh::SetList.bytes().unwrap();
        let song = drawbar_format::from_stream(&mut std::io::Cursor::new(&bytes)).unwrap();
        assert!(fields::is_set_list(&song));
        assert!(!fields::has_registry(&song));
        for face in [Face::Basic, Face::Advanced] {
            render_file("blank.ne5t", bytes.clone(), face);
        }
    }

    /// A body no registry describes says there is nothing to draw (not that nothing was
    /// read) and lists what the container records. Only the Advanced face shows its bytes.
    #[test]
    fn a_body_with_no_registry_says_why_and_shows_its_bytes() {
        let bytes = crate::fields::blank::stage3_song();
        let song = drawbar_format::from_stream(&mut std::io::Cursor::new(&bytes)).unwrap();
        assert!(!fields::is_set_list(&song));
        assert!(!fields::has_registry(&song));

        let mut open = Open::file("blank.ns3s", bytes);
        let said = open.twice();
        let has = |word: &str| said.iter().any(|held| held == word);
        assert!(has("Nothing to edit here yet"), "{said:?}");
        assert!(
            said.iter()
                .any(|word| word.starts_with("No registry declares this model's fields yet")),
            "the sentence: {said:?}"
        );
        for fact in ["Format", "Model", "Container", "Body", "Version", "Where"] {
            assert!(has(fact), "{fact} is one of the facts: {said:?}");
        }
        assert!(has("Save a copy…"), "the only action left: {said:?}");
        assert!(
            has("Send as-is"),
            "the loud action is the send, relabeled for this body: {said:?}"
        );
        assert!(
            !has("0000"),
            "the hex dump belongs on the Advanced face: {said:?}"
        );

        open.document.views.insert(open.id, Face::Advanced);
        let said = open.twice();
        assert!(
            said.iter().any(|word| word == "Body bytes"),
            "the Advanced face shows the whole body: {said:?}"
        );
        assert!(said.iter().any(|word| word == "3 rows"), "{said:?}");
        assert!(
            said.iter().any(|word| word == "0000"),
            "the bytes: {said:?}"
        );
    }

    /// A Stage Classic piano library (`nsp`): a container over a body this app does not
    /// decode. The stub is a zeroed body under the format's tag, built here instead of
    /// committed as a fixture.
    fn piano_library_bytes() -> Vec<u8> {
        use drawbar_format::cbin::{Cbin, Header, RawBody};
        use drawbar_format::formats::nsclassic;

        let file = Cbin {
            header: Header::new(nsclassic::piano_library::FORMAT, (0, 0), 0),
            body: RawBody(vec![0u8; 48]),
        };
        drawbar_format::to_bytes(&drawbar_format::Entity::PianoLibrary(file))
            .expect("a stub encodes")
    }

    /// Each editor claims the bodies it has a view for, and any other decoded body is
    /// verbatim.
    #[test]
    fn a_body_with_no_editor_of_its_own_is_verbatim_whatever_kind_it_is() {
        let held = |bytes: Vec<u8>| shape(Open::file("held", bytes).entity());
        assert_eq!(
            held(crate::workspace::Fresh::Stage4Program.bytes().unwrap()),
            Shape::Fields
        );
        assert_eq!(
            held(crate::workspace::Fresh::SetList.bytes().unwrap()),
            Shape::SetList
        );
        assert_eq!(held(sample_bytes()), Shape::Sample);
        assert_eq!(held(project_bytes()), Shape::Project);
        assert_eq!(held(piano_bytes()), Shape::Piano);
        assert_eq!(held(fields::blank::stage3_song()), Shape::Verbatim);
        assert_eq!(held(piano_library_bytes()), Shape::Verbatim);
        assert_eq!(held(wav_bytes()), Shape::Wav);
        assert_eq!(held(junk_bytes()), Shape::Undecoded);
        assert_eq!(
            held(b"Set 1\n  1. One More Time\n".to_vec()),
            Shape::Text,
            "undecoded bytes that are text open as text"
        );
    }

    #[test]
    fn typing_in_a_note_edits_its_bytes_and_marks_it_unsaved() {
        let mut open = Open::file("Set 1.txt", b"Set 1\n".to_vec());
        assert!(!open.entity().is_unsaved(), "just opened, it is saved");
        let said = open.twice();
        assert_eq!(
            faces(Shape::Text),
            vec![Face::Basic, Face::Advanced],
            "the box is the page, and the record is under Advanced"
        );
        assert!(
            said.iter().any(|word| word == "1 line"),
            "the strip counts the lines, and the page is only the words: {said:?}"
        );
        assert!(
            said.iter().any(|word| word == "Set 1\n"),
            "the page draws the text: {said:?}"
        );

        // ⚠️ Click the far corner of the page. A box that did not fill the space under
        // the header would not take the caret here, and nothing would be typed.
        open.frame(vec![testing::button(PAGE_CORNER, true)]);
        open.frame(vec![egui::Event::Text("X".to_string())]);

        let written = String::from_utf8(open.entity().bytes.to_vec()).expect("still text");
        assert!(written.contains('X'), "X is in the bytes: {written:?}");
        assert_eq!(
            written.replace('X', ""),
            "Set 1\n",
            "and nothing else changed: {written:?}"
        );
        assert!(open.entity().is_unsaved(), "the edit marks it unsaved");
        assert!(
            open.log
                .iter()
                .all(|entry| entry.level == crate::log::Level::Info),
            "a note has nothing to verify, and typing in one is not a warning: {}",
            open.log.transcript()
        );

        open.workspace.mark_saved(open.id);
        assert!(!open.entity().is_unsaved(), "a save clears unsaved");
    }

    #[test]
    fn an_unedited_note_keeps_its_bytes() {
        let bytes = "\u{feff}Set 1\r\n\tcue\r\nlast line".as_bytes().to_vec();
        let mut open = Open::file("Set 1.txt", bytes.clone());
        open.twice();
        open.frame(vec![testing::button(PAGE_CORNER, true)]);
        open.frame(Vec::new());
        open.document.leave();
        assert_eq!(open.entity().bytes, bytes);
        assert!(!open.entity().is_unsaved());
    }

    #[test]
    fn tab_in_a_note_types_a_tab() {
        let mut open = Open::file("Set 1.txt", b"Set 1\n".to_vec());
        open.twice();
        open.frame(vec![testing::button(PAGE_CORNER, true)]);
        // The box takes the Tab key for itself only from the frame after it gains focus.
        open.frame(Vec::new());
        open.frame(vec![testing::key(egui::Key::Tab)]);
        open.frame(vec![egui::Event::Text("cue".to_string())]);
        assert_eq!(
            String::from_utf8_lossy(&open.entity().bytes),
            "Set 1\n\tcue"
        );
    }

    /// A piano library this app cannot decode opens like any other verbatim body: a page
    /// that says so, its bytes, and Send as-is.
    #[test]
    fn a_stage_classic_piano_library_gets_the_verbatim_faces() {
        let mut open = Open::file("Grand.nsp", piano_library_bytes());
        assert_eq!(
            faces(shape(open.entity()))
                .iter()
                .map(|face| face.label())
                .collect::<Vec<_>>(),
            ["Basic", "Advanced"],
        );
        let said = open.twice();
        let has = |word: &str| said.iter().any(|held| held == word);
        assert!(has("Nothing to edit here yet"), "{said:?}");
        assert!(has("Send as-is"), "{said:?}");
    }

    /// A set list's header reports problems only after the instrument has been read: an
    /// unread bank is not four problems.
    #[test]
    fn a_set_lists_header_claims_only_what_the_instrument_showed() {
        // The body repeats the reading beside its heading, so only what is painted above
        // that heading is the header's.
        let header = |open: &mut Open| -> Vec<String> {
            open.frame(Vec::new());
            let said = open.painted(Vec::new());
            let body = testing::where_(&said, "The four programs this set list plays").top();
            said.into_iter()
                .filter(|word| word.rect.top() < body)
                .map(|word| word.text)
                .collect()
        };

        let mut open = Open::file("Blue Room.ne5t", Fresh::SetList.bytes().unwrap());
        let said = header(&mut open);
        assert!(
            !said.iter().any(|word| word.contains("needs attention")),
            "nothing is attached, so nothing is claimed: {said:?}"
        );

        // Bank 1 is read, and the slot the second entry names is empty.
        open.device.pretend_scanned(
            ObjectClass::Program,
            1,
            &["Africa Split", "", "Gospel Perc"],
        );
        let said = header(&mut open);
        assert!(
            said.iter().any(|word| word == "1 entry needs attention"),
            "{said:?}"
        );
    }

    /// Bytes that do not decode still open a document that says so.
    #[test]
    fn a_file_that_did_not_decode_still_paints() {
        let said = Open::file("junk.bin", junk_bytes()).twice();
        assert!(
            said.iter().any(|word| word.contains("did not decode")),
            "the record is all these bytes have: {said:?}"
        );
    }

    /// What a view of a slot holding `bytes` paints, and its shape.
    fn viewed(name: &str, class: ObjectClass, bytes: Vec<u8>) -> (Shape, Vec<String>) {
        let mut open = Open::empty();
        open.id = open.workspace.view(
            name.into(),
            Origin::Device {
                class,
                at: Location { bank: 0, slot: 1 },
            },
            bytes,
            &mut open.log,
        );
        (shape(open.entity()), open.twice())
    }

    const EDITS: &str = "Edits and Send back work from here; it is not on this computer.";
    const NO_EDITS: &str = "drawbar cannot edit it, and it is not on this computer.";

    /// A view of a slot this app cannot edit offers no edits on its banner, whether its
    /// bytes did not decode, only the container did, or its editor cannot read the body.
    #[test]
    fn a_view_of_a_slot_this_app_cannot_edit_offers_no_edits() {
        let song = fields::blank::stage3_song();
        for (name, class, bytes, expected) in [
            (
                "Preset.ne7r",
                ObjectClass::SynthPreset,
                junk_bytes(),
                Shape::Undecoded,
            ),
            ("Song.ns3s", ObjectClass::SetList, song, Shape::Verbatim),
            (
                "Marimba.nsmp",
                ObjectClass::Sample,
                unmapped_sample_bytes(),
                Shape::Sample,
            ),
            (
                "Grand.npno",
                ObjectClass::Piano,
                unread_piano_bytes(),
                Shape::Piano,
            ),
        ] {
            let (held, said) = viewed(name, class, bytes);
            assert_eq!(held, expected, "{name}");
            let whose = format!(
                "Viewing {} on the instrument.",
                strings::place(class, Location { bank: 0, slot: 1 })
            );
            assert!(said.contains(&whose), "{name} says whose it is: {said:?}");
            assert!(said.iter().any(|word| word == NO_EDITS), "{name}: {said:?}");
            assert!(!said.iter().any(|word| word == EDITS), "{name}: {said:?}");
        }
    }

    #[test]
    fn a_view_of_a_slot_this_app_can_edit_offers_edits() {
        for (name, class, bytes) in [
            (
                "Africa.ne5p",
                ObjectClass::Program,
                Fresh::Program.bytes().unwrap(),
            ),
            (
                "Marimba.nsmp",
                ObjectClass::Sample,
                crate::testing::sample_bytes(),
            ),
            ("Grand.npno", ObjectClass::Piano, piano_bytes()),
        ] {
            let (_, said) = viewed(name, class, bytes);
            assert!(said.iter().any(|word| word == EDITS), "{name}: {said:?}");
        }
    }

    /// A sample whose `map` section is of a version no zone layout is known for.
    fn unmapped_sample_bytes() -> Vec<u8> {
        use drawbar_format::formats::nsmp::section;
        let bytes = crate::testing::sample_bytes();
        let mut entity = drawbar_format::from_stream(&mut std::io::Cursor::new(bytes)).unwrap();
        let drawbar_format::Entity::Sample(drawbar_format::Sample::V2(sample)) = &mut entity else {
            panic!("the stand-in sample is a v2 instrument");
        };
        section::find_mut(&mut sample.body.sections, section::MAP)
            .unwrap()
            .version = u8::MAX;
        drawbar_format::to_bytes(&entity).unwrap()
    }

    /// A piano library whose container is sound and whose body holds no library.
    fn unread_piano_bytes() -> Vec<u8> {
        let piano = drawbar_format::formats::npno::Piano::new();
        drawbar_format::to_bytes(&drawbar_format::Entity::Piano(piano)).unwrap()
    }

    /// Bytes that are neither a format this app reads nor a note.
    fn junk_bytes() -> Vec<u8> {
        vec![0x00, 0xff, 0x01, 0xfe]
    }

    #[test]
    fn a_wav_offers_only_its_basic_face_and_no_face_control() {
        let mut open = Open::file("Marimba hit.wav", wav_bytes());
        assert_eq!(faces(shape(open.entity())), [Face::Basic]);
        open.document.views.insert(open.id, Face::Advanced);
        let said = open.twice();
        for absent in ["Basic", "Advanced", "Container"] {
            assert!(
                !said.iter().any(|word| word == absent),
                "{absent}: {said:?}"
            );
        }
        assert!(said.iter().any(|word| word == "Play"), "{said:?}");
    }

    /// A WAV edit the take refuses puts the pick back where it was before the edit moved
    /// it, so the pick never names a hit the take does not mark.
    #[test]
    fn a_refused_wav_edit_puts_the_pick_back() {
        use drawbar_format::formats::npno::encode::LayerTag;
        use drawbar_format::wav as prep;
        let audio = prep::Audio {
            rate: 44_100,
            channels: 1,
            samples: (0..44_100 * 3)
                .map(|i| 0.3 * (i as f32 * 0.06).sin())
                .collect(),
        };
        let region = |start: u32, frames: u32, label: &str| prep::Region {
            start,
            frames,
            label: label.into(),
        };
        let marks = prep::Marks {
            regions: vec![
                region(10_000, 30_000, "069-b0-v22"),
                region(70_000, 30_000, "069-b0-v60"),
            ],
            loops: Vec::new(),
        };
        let bytes = prep::write(&audio, prep::Encoding::Int { bits: 16 }).unwrap();
        let bytes = prep::with_marks(&bytes, &marks).unwrap();
        let mut open = Open::file("take.wav", bytes);
        open.frame(Vec::new());
        let was = Some((69, LayerTag::Value(22)));
        let state = open.state().wav.as_mut().expect("a WAV state");
        state.view.picked = was;
        state.before_edit = Some((state.view.clone(), state.close.clone()));
        state.view.picked = Some((69, LayerTag::Value(30)));

        let sets = vec![(format!("{}069-b0-v60", wav::RENAMED), "069-b0-v22".into())];
        let (id, ctx) = (open.id, &mut open);
        let outcome = ctx
            .document
            .apply(id, sets, &mut ctx.workspace, &mut ctx.log);
        assert!(outcome.is_err(), "a rename onto a marked hit is refused");
        let state = open.state().wav.as_ref().expect("a WAV state");
        assert_eq!(state.view.picked, was, "the pick is put back");
    }

    /// A WAV that reads offers audition and gain, and states its audio in the header. One that does not read says why and offers none of them.
    #[test]
    fn a_wav_document_offers_what_its_audio_allows() {
        let mut open = Open::file("Marimba hit.wav", wav_bytes());
        let said = open.twice();
        for offered in [
            "Play",
            "Gain",
            wav::APPLY_GAIN,
            "44100 Hz · mono · 16-bit · 1.000 s",
            "raw: no regions",
        ] {
            assert!(
                said.iter().any(|word| word == offered),
                "{offered}: {said:?}"
            );
        }

        let take = drawbar_format::wav::Audio {
            rate: 48_000,
            channels: 2,
            samples: vec![0.25; 96_000],
        };
        for (encoding, stated) in [
            (
                drawbar_format::wav::Encoding::Int { bits: 24 },
                "48000 Hz · stereo · 24-bit · 1.000 s",
            ),
            (
                drawbar_format::wav::Encoding::Float { bits: 32 },
                "48000 Hz · stereo · 32-bit float · 1.000 s",
            ),
        ] {
            let bytes = drawbar_format::wav::write(&take, encoding).unwrap();
            let mut open = Open::file("Wurli take.wav", bytes);
            let said = open.twice();
            for offered in ["Play", "Gain", wav::APPLY_GAIN, stated] {
                assert!(
                    said.iter().any(|word| word == offered),
                    "{offered}: {said:?}"
                );
            }
        }

        let mut odd = wav_bytes();
        odd[34] = 12;
        let mut open = Open::file("Marimba hit.wav", odd);
        let said = open.twice();
        assert!(
            said.iter().any(|word| word.contains("12-bit")),
            "it says why: {said:?}"
        );
        for refused in ["Play", "Gain", wav::APPLY_GAIN] {
            assert!(
                !said.iter().any(|word| word == refused),
                "{refused}: {said:?}"
            );
        }
    }

    /// The gain counts what it would clip before it is applied, lands on the working copy
    /// when applied and stays shown as the total, and Revert takes it back.
    #[test]
    fn an_applied_gain_is_an_edit_that_reverts() {
        let bytes = wav_bytes();
        let peak = |bytes: &[u8]| {
            let pcm = drawbar_format::wav::read_pcm16(bytes).unwrap();
            pcm.samples.iter().map(|sample| sample.unsigned_abs()).max()
        };
        let mut open = Open::file("Marimba hit.wav", bytes.clone());
        open.frame(Vec::new());
        open.state().wav.as_mut().unwrap().gain = 24.0;
        let said = open.frame(Vec::new());
        assert!(said.iter().any(|word| word == "it clips"), "{said:?}");

        open.state().wav.as_mut().unwrap().gain = 6.0;
        let said = open.painted(Vec::new());
        assert!(said.iter().any(|word| word.text == "nothing clips"));
        open.frame(testing::click(
            testing::where_(&said, wav::APPLY_GAIN).center(),
        ));
        assert!(open.entity().is_unsaved());
        // 11999 at 10^(6/20) = 1.995 times is 23941.
        assert_eq!(peak(&bytes), Some(11_999));
        assert_eq!(peak(&open.entity().bytes), Some(23_941));
        open.frame(Vec::new());
        assert_eq!(
            open.state().wav.as_ref().unwrap().gain,
            6.0,
            "the total stays"
        );

        // A second gain is a new total against the original, not 6 dB more.
        open.state().wav.as_mut().unwrap().gain = 1.5;
        let said = open.painted(Vec::new());
        open.frame(testing::click(
            testing::where_(&said, wav::APPLY_GAIN).center(),
        ));
        // 11999 at 10^(1.5/20) = 1.1885 times is 14261.
        assert_eq!(peak(&open.entity().bytes), Some(14_261));

        open.act(vec![crate::browser::Act::Revert(open.id)]);
        assert!(!open.entity().is_unsaved());
        assert!(open.entity().bytes == bytes);
        open.frame(Vec::new());
        let held = open.state().wav.as_ref().unwrap();
        assert_eq!(held.audio().map(|audio| audio.samples.len()), Some(44_100));
        assert_eq!(held.gain, 0.0, "reverted to the original");
        assert_eq!(peak(&open.entity().bytes), Some(11_999));
    }

    /// A cut point dragged on the hit's lane moves in the file's marks once let go, and
    /// the samples stay as they were.
    #[test]
    fn a_dragged_cut_point_moves_in_the_file() {
        use drawbar_format::wav as prep;
        let rate = 8000;
        let audio = prep::Audio {
            rate,
            channels: 1,
            samples: vec![0.1; rate as usize * 10],
        };
        let bytes = prep::write(&audio, prep::Encoding::Int { bits: 24 }).unwrap();
        let region = |start: u32, frames: u32, label: &str| prep::Region {
            start,
            frames,
            label: label.into(),
        };
        let marks = prep::Marks {
            regions: vec![
                region(rate, 3 * rate, "060-b0-v22"),
                region(4 * rate, rate / 2, "060-b2-v22"),
            ],
            loops: vec![prep::Loop::forward(2 * rate, 2 * rate + rate / 2 - 1)],
        };
        let bytes = prep::with_marks(&bytes, &marks).unwrap();
        let mut open = Open::file("take.wav", bytes.clone());
        open.twice();
        let said = open.painted(Vec::new());
        open.frame(testing::click(testing::where_(&said, "C4 v22").center()));
        open.frame(Vec::new());

        // The markers' handles, left to right: the first is the attack's start.
        let output = open.output(Vec::new());
        let mut handles: Vec<egui::Rect> = testing::rects(&output)
            .into_iter()
            .map(|shape| shape.rect)
            .filter(|rect| rect.size() == egui::Vec2::splat(10.0))
            .collect();
        // Lowest of the 10-point squares: the legend's swatches sit higher, in its caption.
        let low = handles.iter().map(|rect| rect.top()).fold(0.0, f32::max);
        handles.retain(|rect| rect.top() == low);
        handles.sort_by(|a, b| a.left().total_cmp(&b.left()));
        assert_eq!(handles.len(), 6, "{handles:?}");
        let from = handles[0].center();
        let to = from - egui::vec2(30.0, 0.0);
        open.frame(vec![
            egui::Event::PointerMoved(from),
            testing::button(from, true),
        ]);
        open.frame(vec![egui::Event::PointerMoved(
            from - egui::vec2(15.0, 0.0),
        )]);
        open.frame(vec![egui::Event::PointerMoved(to)]);
        assert!(
            open.state()
                .wav
                .as_ref()
                .unwrap()
                .close
                .dragging(Some((
                    60,
                    drawbar_format::formats::npno::encode::LayerTag::Value(22)
                )))
                .is_some(),
            "dragging the attack's start"
        );
        assert!(open.entity().bytes == bytes, "nothing written until let go");
        open.frame(vec![testing::button(to, false)]);
        open.frame(Vec::new());

        let moved = prep::read_marks(&open.body()).unwrap();
        let attack = &moved.regions[0];
        assert!(attack.start < rate, "moved earlier: {attack:?}");
        assert_eq!(attack.start + attack.frames, 4 * rate, "its end stays");
        assert_eq!(moved.regions[1], marks.regions[1]);
        assert_eq!(moved.loops, marks.loops);
        assert!(open.entity().is_unsaved());
        assert!(prep::read(&open.body()).unwrap().samples == prep::read(&bytes).unwrap().samples);

        open.act(vec![crate::browser::Act::Revert(open.id)]);
        assert!(open.entity().bytes == bytes, "reverted: the file as it was");
        assert!(!open.entity().is_unsaved());
    }

    /// A take's regions are drawn on its lane by note and layer; a click on one picks its
    /// hit, which Selected zooms to and a gain keeps.
    #[test]
    fn a_take_shows_its_regions_and_a_click_picks_a_hit() {
        use drawbar_format::wav as prep;
        let audio = prep::Audio {
            rate: 35_002,
            channels: 2,
            samples: vec![0.1; 2 * 35_002 * 60],
        };
        let bytes = prep::write(&audio, prep::Encoding::Int { bits: 24 }).unwrap();
        let region = |start: u32, frames: u32, label: &str| prep::Region {
            start,
            frames,
            label: label.into(),
        };
        let marks = prep::Marks {
            regions: vec![
                region(35_002 * 10, 35_002 * 15, "060-b0-v22"),
                region(35_002 * 25, 35_002 / 2, "060-b2-v22"),
                region(35_002 * 30, 35_002 * 20, "067-b0-v00"),
            ],
            loops: Vec::new(),
        };
        let bytes = prep::with_marks(&bytes, &marks).unwrap();
        let mut open = Open::file("Wurli take.wav", bytes);
        let said = open.twice();
        for shown in [
            "TAKE",
            "C4 v22",
            "G4 v00",
            take::WHOLE,
            "2 hits · 3 regions · 0 loops",
        ] {
            assert!(said.iter().any(|word| word == shown), "{shown}: {said:?}");
        }

        assert!(
            said.iter()
                .any(|word| word == "(select from the WAV, above)"),
            "{said:?}"
        );
        let said = open.painted(Vec::new());
        open.frame(testing::click(testing::where_(&said, "G4 v00").center()));
        let said = open.twice();
        let held = open.state().wav.as_ref().unwrap();
        assert_eq!(
            held.heard().map(<[f32]>::len),
            Some(2 * 35_002 * 20),
            "Play plays the picked hit: G4 v00, 20 s of stereo"
        );
        for shown in ["HIT", hit::WHOLE, wav::PLAY_ORIGINAL] {
            assert!(said.iter().any(|word| word == shown), "{shown}: {said:?}");
        }
        assert_eq!(
            said.iter().filter(|word| *word == "G4 v00").count(),
            1,
            "named in the take: {said:?}"
        );
        for shown in ["Note", "G4", "Layer", "00"] {
            assert!(said.iter().any(|word| word == shown), "{shown}: {said:?}");
        }
        let picked = open.state().wav.as_ref().unwrap().view.picked;
        assert_eq!(
            picked,
            Some((
                67,
                drawbar_format::formats::npno::encode::LayerTag::Value(0)
            ))
        );

        let said = open.painted(Vec::new());
        open.frame(testing::click(
            testing::where_(&said, take::ZOOM_IN).center(),
        ));
        let rate = 35_002.0;
        let shown = open.state().wav.as_ref().unwrap().view.shown(rate * 60.0);
        assert!(shown.end - shown.start < rate * 60.0, "zoomed in");

        open.state().wav.as_mut().unwrap().gain = 6.0;
        let said = open.painted(Vec::new());
        open.frame(testing::click(
            testing::where_(&said, wav::APPLY_GAIN).center(),
        ));
        open.frame(Vec::new());
        let view = &open.state().wav.as_ref().unwrap().view;
        assert_eq!(view.picked, picked, "a gain keeps the pick");
        assert_eq!(view.shown(rate * 60.0), shown, "and the view");
    }

    /// A layer typed in the Layer box renames the hit when the Note box is clicked next,
    /// and a note typed then renames it too. Enter in the frame of the last keystroke
    /// commits that keystroke.
    #[test]
    fn a_name_typed_in_either_box_renames_the_hit_however_the_box_is_left() {
        use drawbar_format::formats::npno::encode::LayerTag;
        use drawbar_format::wav as prep;
        let audio = prep::Audio {
            rate: 35_002,
            channels: 1,
            samples: vec![0.1; 35_002 * 40],
        };
        let bytes = prep::write(&audio, prep::Encoding::Int { bits: 24 }).unwrap();
        let marks = prep::Marks {
            regions: vec![prep::Region {
                start: 35_002 * 10,
                frames: 35_002 * 20,
                label: "067-b0-v00".into(),
            }],
            loops: Vec::new(),
        };
        let bytes = prep::with_marks(&bytes, &marks).unwrap();
        let mut open = Open::file("Wurli take.wav", bytes);
        open.twice();
        let said = open.painted(Vec::new());
        open.frame(testing::click(testing::where_(&said, "G4 v00").center()));
        open.twice();
        let picked = |open: &mut Open| open.state().wav.as_ref().unwrap().view.picked;
        assert_eq!(picked(&mut open), Some((67, LayerTag::Value(0))));
        let retyped = |typed: &str| {
            let mut events = vec![testing::key(egui::Key::End)];
            events.extend((0..3).map(|_| testing::key(egui::Key::Backspace)));
            events.push(egui::Event::Text(typed.into()));
            events
        };

        let said = open.painted(Vec::new());
        open.frame(testing::click(testing::where_(&said, "00").center()));
        open.frame(retyped("05"));
        let said = open.painted(Vec::new());
        open.frame(testing::click(testing::where_(&said, "G4").center()));
        open.twice();
        assert_eq!(
            picked(&mut open),
            Some((67, LayerTag::Value(5))),
            "the layer"
        );

        open.frame(retyped("A3"));
        let said = open.painted(Vec::new());
        open.frame(testing::click(testing::where_(&said, "05").center()));
        open.twice();
        assert_eq!(
            picked(&mut open),
            Some((57, LayerTag::Value(5))),
            "then the note"
        );

        let mut entered = retyped("07");
        entered.push(testing::key(egui::Key::Enter));
        open.frame(entered);
        open.twice();
        assert_eq!(
            picked(&mut open),
            Some((57, LayerTag::Value(7))),
            "Enter with the last keystroke"
        );
    }

    /// A name typed in one box that another hit has stays typed, and is taken once the
    /// other box frees it; picking another hit or Escape forgets it.
    #[test]
    fn a_refused_name_stays_typed_until_the_other_box_frees_it() {
        use drawbar_format::formats::npno::encode::LayerTag::Value;
        use drawbar_format::wav as prep;
        let rate = 35_002;
        let audio = prep::Audio {
            rate,
            channels: 1,
            samples: vec![0.1; rate as usize * 40],
        };
        let bytes = prep::write(&audio, prep::Encoding::Int { bits: 24 }).unwrap();
        let region = |at: u32, label: &str| prep::Region {
            start: rate * at,
            frames: rate * 5,
            label: label.into(),
        };
        let marks = prep::Marks {
            regions: vec![
                region(1, "060-b0-v00"),
                region(11, "060-b0-v80"),
                region(21, "057-b0-v00"),
            ],
            loops: Vec::new(),
        };
        let bytes = prep::with_marks(&bytes, &marks).unwrap();
        let mut open = Open::file("Wurli take.wav", bytes);
        open.twice();
        let picked = |open: &mut Open| open.state().wav.as_ref().unwrap().view.picked;
        let click = |open: &mut Open, word: &str| {
            let said = open.painted(Vec::new());
            open.frame(testing::click(testing::where_(&said, word).center()));
            open.twice();
        };
        let retype = |open: &mut Open, typed: &str, leave: egui::Key| {
            let mut events = vec![testing::key(egui::Key::End)];
            events.extend((0..3).map(|_| testing::key(egui::Key::Backspace)));
            events.push(egui::Event::Text(typed.into()));
            events.push(testing::key(leave));
            open.frame(events);
            open.twice();
        };
        let says = |open: &mut Open, word: &str| open.words().iter().any(|said| said == word);
        let refused = "the take already marks A3 v00";

        click(&mut open, "C4 v00");
        click(&mut open, "C4");
        retype(&mut open, "A3", egui::Key::Enter);
        assert_eq!(picked(&mut open), Some((60, Value(0))), "A3 v00 is taken");
        let said = open.words();
        assert!(
            says(&mut open, "A3") && says(&mut open, refused),
            "{said:?}"
        );

        click(&mut open, "C4 v80");
        assert!(
            !says(&mut open, "A3") && !says(&mut open, refused),
            "another hit"
        );

        click(&mut open, "C4 v00");
        click(&mut open, "C4");
        retype(&mut open, "A3", egui::Key::Enter);
        click(&mut open, "A3");
        open.frame(vec![testing::key(egui::Key::Escape)]);
        open.twice();
        assert!(says(&mut open, "C4") && !says(&mut open, refused), "Escape");

        click(&mut open, "C4");
        retype(&mut open, "A3", egui::Key::Enter);
        click(&mut open, "00");
        retype(&mut open, "80", egui::Key::Enter);
        assert_eq!(picked(&mut open), Some((57, Value(80))));
    }

    /// Add ▸ Hit names a hit for the WAV it is in, beside the layers the session's other
    /// WAVs mark.
    #[test]
    fn a_hit_added_in_a_session_takes_its_wav_s_name_among_the_other_wavs_layers() {
        use drawbar_format::formats::npno::encode::LayerTag::Value;
        use drawbar_format::wav as prep;
        let rate = 35_002;
        let samples = (0..rate * 4)
            .map(|i| {
                let t = i as f32 / rate as f32 - 1.0;
                f32::from(u8::from(t > 0.0)) * 0.3 * (std::f32::consts::TAU * 440.0 * t).sin()
            })
            .collect();
        let audio = prep::Audio {
            rate,
            channels: 1,
            samples,
        };
        let bytes = prep::write(&audio, prep::Encoding::Int { bits: 24 }).unwrap();
        let mut open = Open::file("105-b0-l02.wav", bytes);
        open.document.in_session = true;
        open.document.taken = vec![
            ((105, Value(0)), "105-b0-l01.wav".into()),
            ((105, Value(50)), "105-b0-l03.wav".into()),
        ];
        open.twice();
        open.state().wav.as_mut().unwrap().view.place = Some(rate);
        open.twice();
        for word in ["Add", "Hit"] {
            let said = open.painted(Vec::new());
            open.frame(testing::click(testing::where_(&said, word).center()));
            open.twice();
        }
        let picked = open.state().wav.as_ref().unwrap().view.picked;
        assert_eq!(picked, Some((105, Value(25))));
    }

    /// The hit editor shows a name typed and refused, or the hit's own: once the other
    /// hit of that name is gone, or at Escape with neither box in use, the hit's own.
    #[test]
    fn a_refused_name_left_typed_is_never_shown_as_the_hit_s_own() {
        use drawbar_format::formats::npno::encode::LayerTag::{Index, Value};
        use drawbar_format::wav as prep;
        let rate = 35_002;
        let audio = prep::Audio {
            rate,
            channels: 1,
            samples: vec![0.1; rate as usize * 40],
        };
        let bytes = prep::write(&audio, prep::Encoding::Int { bits: 24 }).unwrap();
        let region = |at: u32, label: &str| prep::Region {
            start: rate * at,
            frames: rate * 5,
            label: label.into(),
        };
        let marks = prep::Marks {
            regions: vec![
                region(1, "060-b0-v00"),
                region(11, "060-b0-v40"),
                region(21, "057-b0-v00"),
                region(31, "062-b0-l00"),
            ],
            loops: Vec::new(),
        };
        let bytes = prep::with_marks(&bytes, &marks).unwrap();
        let mut open = Open::file("Wurli take.wav", bytes);
        open.twice();
        let picked = |open: &mut Open| open.state().wav.as_ref().unwrap().view.picked;
        let click = |open: &mut Open, word: &str| {
            let said = open.painted(Vec::new());
            open.frame(testing::click(testing::where_(&said, word).center()));
            open.twice();
        };
        let retype = |open: &mut Open, typed: &str| {
            let mut events = vec![testing::key(egui::Key::End)];
            events.extend((0..3).map(|_| testing::key(egui::Key::Backspace)));
            events.push(egui::Event::Text(typed.into()));
            events.push(testing::key(egui::Key::Enter));
            open.frame(events);
            open.twice();
        };
        let says = |open: &mut Open, word: &str| open.words().iter().any(|said| said == word);

        click(&mut open, "C4 v00");
        click(&mut open, "C4");
        retype(&mut open, "A3");
        assert!(says(&mut open, "A3"));
        open.frame(vec![testing::key(egui::Key::Escape)]);
        open.twice();
        assert!(says(&mut open, "C4") && !says(&mut open, "A3"), "Escape");

        click(&mut open, "C4");
        retype(&mut open, "A3");
        assert!(says(&mut open, "A3"));
        let gone = format!("{}057-b0-v00/hit", wav::DELETED);
        open.document.docked.push((gone, String::new()));
        open.twice();
        open.twice();
        assert!(
            says(&mut open, "C4") && !says(&mut open, "A3"),
            "A3 is free"
        );
        assert_eq!(picked(&mut open), Some((60, Value(0))));

        // D4's layers are named by index, so a layer named by value is refused there.
        click(&mut open, "C4");
        retype(&mut open, "D4");
        assert_eq!(picked(&mut open), Some((60, Value(0))));
        assert!(says(&mut open, "D4"), "stays typed");
        click(&mut open, "00");
        retype(&mut open, "l01");
        assert_eq!(picked(&mut open), Some((62, Index(1))));
    }

    /// A take shows its category, the kind it is heard and built as, kept across a gain,
    /// and the picked sample's audition under it. A WAV that marks no sample shows no
    /// category.
    #[test]
    fn the_dock_auditions_the_picked_sample_as_the_take_s_kind() {
        use drawbar_format::formats::npno::encode::Kind;
        use drawbar_format::wav as prep;
        let rate = 35_002u32;
        let audio = prep::Audio {
            rate,
            channels: 1,
            samples: (0..rate * 8)
                .map(|i| 0.3 * (i as f32 * 0.05).sin())
                .collect(),
        };
        let raw = prep::write(&audio, prep::Encoding::Int { bits: 24 }).unwrap();
        let mut plain = Open::file("Raw take.wav", raw.clone());
        plain.twice();
        assert!(!plain.words().iter().any(|word| word == audition::CATEGORY));

        let marks = prep::Marks {
            regions: vec![
                prep::Region {
                    start: rate,
                    frames: 4 * rate,
                    label: "060-b0-v22".into(),
                },
                prep::Region {
                    start: 5 * rate,
                    frames: rate / 2,
                    label: "060-b2-v22".into(),
                },
            ],
            loops: vec![prep::Loop::forward(3 * rate, 4 * rate - 1)],
        };
        let bytes = prep::with_marks(&raw, &marks).unwrap();
        let mut open = Open::file("Wurli take.wav", bytes);
        open.twice();
        let said = open.words();
        for shown in [audition::CATEGORY, "Grand"] {
            assert!(said.iter().any(|word| word == shown), "{shown}: {said:?}");
        }

        let said = open.painted(Vec::new());
        open.frame(testing::click(testing::where_(&said, "C4 v22").center()));
        open.twice();
        let before = open.entity().bytes.to_vec();
        open.document
            .docked
            .push((wav::KIND.to_string(), Kind::Wurlitzer.word().to_string()));
        open.twice();
        assert!(open.words().iter().any(|word| word == "Reed piano"));
        let said = open.painted(Vec::new());
        for shown in [
            wav::PLAY_ORIGINAL,
            audition::CLEAN_AUDIO,
            audition::PLAY_HIT,
            audition::LOOP_WRAP,
            audition::RELEASE_ALONE,
        ] {
            assert!(
                said.iter().any(|word| word.text == shown),
                "{shown}: {said:?}"
            );
        }
        assert!(
            open.entity().is_unsaved(),
            "the kind is an edit, written on Save"
        );
        assert_eq!(
            prep::read_settings(&open.body()).unwrap().kind.as_deref(),
            Some("wurlitzer")
        );
        assert_eq!(
            prep::read(&open.body()).unwrap(),
            prep::read(&before).unwrap(),
            "no sample changed"
        );
        let held = open.state().wav.as_ref().unwrap();
        assert_eq!(held.kind(), Kind::Wurlitzer);
        assert!(held.clean(), "a take is cleaned unless it says not");
        let sounding = held.sounding(None).expect("the picked sample sounds");
        assert!(sounding.wrap().is_some(), "it loops");
        assert!(sounding.release().is_some(), "it has a release");

        open.document
            .docked
            .push((wav::CLEAN.to_string(), "off".to_string()));
        open.twice();
        assert!(!open.state().wav.as_ref().unwrap().clean());
        assert!(
            !open
                .painted(Vec::new())
                .iter()
                .any(|word| word.text.starts_with("finding")),
            "nothing to find for a take built as recorded"
        );

        open.state().wav.as_mut().unwrap().gain = 3.0;
        let said = open.painted(Vec::new());
        open.frame(testing::click(
            testing::where_(&said, wav::APPLY_GAIN).center(),
        ));
        open.twice();
        let said = open.words();
        assert!(
            said.iter().any(|word| word == "Reed piano"),
            "a gain keeps the kind: {said:?}"
        );
    }

    /// What Clean audio found never pushes the arrows off the row, in a narrow window as in
    /// a wide one: it is cut short where it does not fit, and with too little room left
    /// the arrows take the next row.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_arrows_stay_in_the_row_beside_what_clean_audio_found() {
        use drawbar_format::wav as prep;
        let rate = 35_002u32;
        let audio = prep::Audio {
            rate,
            channels: 1,
            samples: (0..rate * 6)
                .map(|i| match i < rate * 3 {
                    true => 0.3 * (i as f32 * 0.05).sin(),
                    false => 0.0,
                })
                .collect(),
        };
        let raw = prep::write(&audio, prep::Encoding::Int { bits: 24 }).unwrap();
        let marks = prep::Marks {
            regions: vec![prep::Region {
                start: 0,
                frames: 3 * rate,
                label: "060-b0-v22".into(),
            }],
            loops: Vec::new(),
        };
        let mut open = Open::file("Wurli take.wav", prep::with_marks(&raw, &marks).unwrap());
        open.twice();
        let said = open.painted(Vec::new());
        open.frame(testing::click(testing::where_(&said, "C4 v22").center()));
        let not_found = audition::not_cleaned(audition::NOT_FOUND);
        let mut words = open.twice();
        for _ in 0..1_000 {
            if words.contains(&not_found) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
            words = open.twice();
        }
        assert!(words.contains(&not_found), "{words:?}");
        for width in [736.0, 640.0, 560.0, 480.0, 300.0] {
            open.width = width;
            open.twice();
            let said = open.painted(Vec::new());
            let (back, on) = (testing::where_(&said, "←"), testing::where_(&said, "→"));
            assert!(
                on.right() <= width && back.left() >= 0.0,
                "{width}: ← {back:?}, → {on:?}"
            );
            for word in said
                .iter()
                .filter(|word| word.text == audition::CLEAN_AUDIO)
            {
                assert!(
                    back.left() >= word.rect.right() || back.top() >= word.rect.bottom(),
                    "{width}: Clean audio {:?}, ← {back:?}",
                    word.rect
                );
            }
            if width == 736.0 {
                testing::where_(&said, &not_found);
            }
        }
    }

    /// A three-zone project from the `drawbar-format` fixtures, written by this project's
    /// tools.
    fn project_bytes() -> Vec<u8> {
        include_bytes!("../../../drawbar-format/tests/fixtures/nsmpproj/three-zones.nsmpproj")
            .to_vec()
    }

    #[test]
    fn a_click_on_a_projects_ready_build_asks_the_app_to_build_it() {
        let mut open = Open::file("clarinet.nsmpproj", project_bytes());
        for at in ["audio/c3.wav", "audio/c4.wav", "audio/c5.wav"] {
            let at = crate::store::LibPath::parse(at).unwrap();
            let wav =
                open.workspace
                    .ingest(at.leaf().into(), Origin::Fresh, wav_bytes(), &mut open.log);
            open.workspace.place(wav, at);
        }
        let said = open.painted(Vec::new());
        let build = testing::where_(&said, project::BUILD).center();
        assert!(
            !open.wants(Vec::new()).build,
            "nothing asked before the click"
        );
        assert!(open.wants(testing::click(build)).build);
    }

    /// Basic shows the panel, and Advanced the record with the format's capability
    /// table.
    #[test]
    fn an_instrument_and_a_project_offer_both_faces() {
        for (name, bytes) in [
            ("Marimba.nsmp", sample_bytes()),
            ("clarinet.nsmpproj", project_bytes()),
        ] {
            let open = Open::file(name, bytes);
            let entity = open.entity();
            let registry = entity.entity.as_deref().and_then(fields::fields_of);
            assert!(registry.is_none(), "{name} declares no field registry");
            assert_eq!(
                faces(shape(entity))
                    .iter()
                    .map(|face| face.label())
                    .collect::<Vec<_>>(),
                ["Basic", "Advanced"],
                "{name}",
            );
        }
    }

    /// Both faces of an instrument and of a project paint, two frames each.
    #[test]
    fn a_project_document_paints_on_every_face() {
        for face in [Face::Basic, Face::Advanced] {
            render_file("clarinet.nsmpproj", project_bytes(), face);
            render_file("Marimba.nsmp", sample_bytes(), face);
        }
    }

    /// ⚠️ Inside the scroll area the key map would scroll away, and it is how a zone is
    /// picked.
    #[test]
    fn the_key_map_is_painted_above_the_scrolling_rows() {
        let mut open = Open::file("Marimba.nsmp", sample_bytes());
        open.frame(Vec::new());
        let said = open.painted(Vec::new());

        let placed = |word: &str| -> (egui::Rect, egui::Rect) {
            let painted = said
                .iter()
                .find(|painted| painted.text == word)
                .unwrap_or_else(|| panic!("{word} was never painted"));
            (painted.rect, painted.clip)
        };

        let (map, pinned) = placed("Key map");
        let (_, scrolling) = placed("Zones");
        assert_ne!(pinned, scrolling, "the map shares the rows' clip region");
        assert!(
            map.bottom() <= scrolling.top(),
            "the map at {map:?} overlaps the rows' region {scrolling:?}",
        );
    }

    /// ⚠️ A zone index belongs to the instrument it was opened on. Leaving the tab drops
    /// the selection and the open rows. Edits are already on the
    /// working copy and stay.
    #[test]
    fn leaving_a_document_forgets_the_open_zone_and_keeps_the_edit() {
        let mut open = Open::file("Marimba.nsmp", sample_bytes());
        open.frame(Vec::new());
        sample::pick_row(&mut open.state().sample, 0);
        assert_eq!(sample::selected(&open.state().sample), Some(0));

        let edited = sample::apply(
            &open.entity().bytes,
            &[("zone1.top_note".into(), "C6".into())],
        )
        .unwrap();
        open.workspace
            .replace_bytes(open.id, edited, Cause::User, &mut open.log);

        // Switch to another document and back, as the tab strip does.
        let elsewhere = open.workspace.ingest(
            "other.nsmp".into(),
            Origin::File("other.nsmp".into()),
            sample_bytes(),
            &mut open.log,
        );
        let id = open.id;
        open.id = elsewhere;
        open.frame(Vec::new());
        open.id = id;
        open.frame(Vec::new());

        assert_eq!(
            sample::selected(&open.state().sample),
            None,
            "the selection does not survive a switch"
        );
        let snapshot = sample::snapshot(open.entity().entity.as_deref().unwrap())
            .unwrap()
            .unwrap();
        assert_eq!(snapshot.zones[0].top_note, 84, "the edit survives");
    }

    fn piano_bytes() -> Vec<u8> {
        drawbar_format::formats::npno::synthetic::Build::new()
            .bytes()
            .expect("the builder lays out a library")
    }

    #[test]
    fn a_piano_document_offers_every_face_and_paints_on_each_of_them() {
        let mut open = Open::file("Test Piano.npno", piano_bytes());
        assert_eq!(
            faces(shape(open.entity()))
                .iter()
                .map(|face| face.label())
                .collect::<Vec<_>>(),
            ["Basic", "Advanced"],
        );

        for face in [Face::Basic, Face::Advanced] {
            for dark in [true, false] {
                let mut open = Open::file("Test Piano.npno", piano_bytes());
                open.ctx.set_theme(match dark {
                    true => egui::ThemePreference::Dark,
                    false => egui::ThemePreference::Light,
                });
                open.document.views.insert(open.id, face);
                let said = open.twice();
                let has = |word: &str| said.iter().any(|held| held == word);
                assert!(has("Test Piano"), "{face:?} in {dark}: {said:?}");
                match face {
                    Face::Basic => assert!(has("Trim to fit"), "{said:?}"),
                    Face::Advanced => {
                        assert!(has("About this file") && has("Container"), "{said:?}");
                        assert!(has("What this format holds"), "{said:?}");
                        assert!(!has("Key map"), "the map is only on Basic: {said:?}");
                    }
                }
            }
        }
        // Basic shows the map.
        open.document.views.insert(open.id, Face::Basic);
        assert!(open.twice().iter().any(|word| word == "Key map"));
    }

    /// ⚠️ A library is hundreds of megabytes, so an edit to one is a plan and the bytes
    /// are left alone. An act that would carry the bytes waits until the plan is laid
    /// out, and is released as soon as it is.
    #[test]
    fn a_piano_lays_its_plan_out_before_anything_carries_its_bytes() {
        let mut open = Open::file("Test Piano.npno", piano_bytes());
        let named = |open: &Open| {
            piano::snapshot(open.entity().entity.as_deref().unwrap())
                .unwrap()
                .unwrap()
                .name
        };
        open.frame(Vec::new());
        open.frame(vec![open.on_name_box("Test Piano")]);
        open.frame(vec![egui::Event::Text("X".to_string())]);
        open.frame(vec![testing::key(egui::Key::Enter)]);

        assert!(open.pends(), "the rename is a plan");
        assert_eq!(
            open.entity().bytes,
            *open.entity().saved.bytes(),
            "and nothing has copied the body for it",
        );
        assert_eq!(named(&open), "Test Piano", "nor written it");

        let ctx = open.ctx.clone();
        let mut acts = open.document.settle(
            &ctx,
            vec![crate::browser::Act::SaveDoc(open.id)],
            &mut open.workspace,
            &[],
            &mut open.log,
        );
        assert!(
            acts.is_empty() || !open.pends(),
            "the save waits for the apply",
        );
        if acts.is_empty() {
            let applied = open
                .document
                .piano
                .awaited(&ctx, &mut open.workspace, &mut open.log)
                .expect("the apply the save waits on is in flight");
            acts = open
                .document
                .put_back(applied, &mut open.workspace, &mut open.log);
        }
        assert!(
            matches!(acts.as_slice(), [crate::browser::Act::SaveDoc(id)] if *id == open.id),
            "the held save is released",
        );
        assert!(named(&open).contains('X'), "{}", named(&open));
        assert!(open.entity().is_unsaved(), "only the save clears unsaved");
        assert!(!open.pends());

        open.workspace.mark_saved(open.id);
        assert!(
            !open.entity().is_unsaved(),
            "the saved bytes include the plan",
        );
    }

    /// Type `X` in front of the piano library's name.
    fn rename_with_an_x(open: &mut Open) {
        open.frame(Vec::new());
        open.frame(vec![open.on_name_box("Test Piano")]);
        open.frame(vec![egui::Event::Text("X".to_string())]);
        open.frame(vec![testing::key(egui::Key::Enter)]);
        assert!(open.pends(), "the rename is a plan");
    }

    /// Lay the piano library's plan out as a save does, without saving, and return the
    /// name its body then stores.
    fn lay_out(open: &mut Open) -> String {
        let ctx = open.ctx.clone();
        let acts = open.document.settle(
            &ctx,
            vec![crate::browser::Act::SaveDoc(open.id)],
            &mut open.workspace,
            &[],
            &mut open.log,
        );
        if acts.is_empty() {
            let applied = open
                .document
                .piano
                .awaited(&ctx, &mut open.workspace, &mut open.log)
                .expect("the lay-out the save waits on is in flight");
            open.document
                .put_back(applied, &mut open.workspace, &mut open.log);
        }
        assert!(!open.pends(), "the plan is laid out");
        stored_name(open)
    }

    /// The name the piano library's body stores.
    fn stored_name(open: &Open) -> String {
        piano::snapshot(open.entity().entity.as_deref().unwrap())
            .unwrap()
            .unwrap()
            .name
    }

    /// [`piano_bytes`] with a third root.
    fn three_root_piano() -> Vec<u8> {
        use drawbar_format::formats::npno::synthetic::{take, Build};
        use drawbar_format::formats::npno::Bank;

        let mut library = Build::new();
        library.takes.push(take(84, Bank::Attack, 0, 3));
        library.map.push((84, 84));
        library.bytes().unwrap()
    }

    /// The counts of roots among the words a frame painted.
    fn roots(words: &[String]) -> Vec<&str> {
        words
            .iter()
            .filter(|word| word.ends_with(" roots"))
            .map(String::as_str)
            .collect()
    }

    #[test]
    fn a_piano_body_unlike_its_file_shows_the_roots_the_body_holds() {
        let mut open = Open::file("Test Piano.npno", three_root_piano());
        open.twice();
        open.workspace
            .replace_bytes(open.id, piano_bytes(), Cause::Follow, &mut open.log);
        let words = open.twice();
        assert_eq!(
            roots(&words),
            ["2 roots"],
            "the file holds 3 and the body 2"
        );
    }

    #[test]
    fn a_piano_plan_typed_back_after_a_lay_out_leaves_nothing_unsaved() {
        let mut open = Open::file("Test Piano.npno", piano_bytes());
        rename_with_an_x(&mut open);
        assert_eq!(lay_out(&mut open), "XTest Piano");

        open.frame(Vec::new());
        open.frame(vec![open.on_name_box("XTest Piano")]);
        open.frame(vec![testing::key(egui::Key::Delete)]);
        open.frame(vec![testing::key(egui::Key::Enter)]);
        open.twice();
        assert!(!open.entity().is_unsaved(), "pends {}", open.pends());
        assert!(open.entity().bytes == *open.entity().saved.bytes());
    }

    #[test]
    fn a_piano_plan_outlives_a_change_to_its_file_from_outside() {
        let mut open = Open::file("Test Piano.npno", piano_bytes());
        rename_with_an_x(&mut open);
        open.workspace
            .rebase(open.id, three_root_piano(), &mut open.log);
        open.twice();

        let (renamed, _) = open.document.piano.renaming(open.entity());
        assert_eq!(renamed.as_deref(), Some("XTest Piano"));
        assert_eq!(
            lay_out(&mut open),
            "XTest Piano",
            "keeping mine keeps the rename"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_piano_body_restored_over_a_lay_out_shows_what_it_holds() {
        let mut open = Open::file("Test Piano.npno", piano_bytes());
        rename_with_an_x(&mut open);
        assert_eq!(lay_out(&mut open), "XTest Piano");
        let id = open.id;
        open.act(vec![crate::browser::Act::Restore {
            id,
            bytes: three_root_piano(),
        }]);
        let words = open.twice();

        assert_eq!(
            roots(&words),
            ["3 roots"],
            "the rows show the restored body"
        );
        let (renamed, _) = open.document.piano.renaming(open.entity());
        assert_eq!(renamed, None, "a save writes the restored name");
        assert!(!open.pends());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn restoring_a_pianos_saved_body_over_a_lay_out_drops_the_plan() {
        let mut open = Open::file("Test Piano.npno", piano_bytes());
        rename_with_an_x(&mut open);
        assert_eq!(lay_out(&mut open), "XTest Piano");
        let id = open.id;
        open.act(vec![crate::browser::Act::Restore {
            id,
            bytes: piano_bytes(),
        }]);
        open.twice();

        let (renamed, _) = open.document.piano.renaming(open.entity());
        assert_eq!(renamed, None, "a save writes the restored name");
        assert!(!open.pends());
        assert!(!open.entity().is_unsaved());
    }

    /// Keep both over a piano library whose saved body is in memory, as a slot that
    /// changed since its edit was kept asks: the copy takes the edit, and the original
    /// is left as it was saved.
    #[cfg(not(target_arch = "wasm32"))]
    fn keep_both_over_a_saved_body(laid: bool) {
        let mut open = Open::file("Test Piano.npno", piano_bytes());
        open.place();
        open.workspace.take_file_asks();
        rename_with_an_x(&mut open);
        if laid {
            assert_eq!(lay_out(&mut open), "XTest Piano");
        }
        let id = open.id;
        open.act(vec![crate::browser::Act::KeepBoth(id)]);
        let ctx = open.ctx.clone();
        if let Some(applied) = open
            .document
            .piano
            .awaited(&ctx, &mut open.workspace, &mut open.log)
        {
            let acts = open
                .document
                .put_back(applied, &mut open.workspace, &mut open.log);
            open.act(acts);
        }
        open.twice();

        assert_eq!(copies(&open), ["XTest Piano"], "the copy holds the rename");
        assert_eq!(stored_name(&open), "XTest Piano", "until it is written");
        assert!(open.entity().is_unsaved());
        open.copy_lands();
        open.twice();
        let (renamed, _) = open.document.piano.renaming(open.entity());
        assert_eq!(renamed, None, "the original keeps its saved name");
        assert!(!open.pends());
        assert!(!open.entity().is_unsaved());
        assert_eq!(stored_name(&open), "Test Piano");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn keeping_both_lets_go_of_a_pending_piano_plan_on_the_original() {
        keep_both_over_a_saved_body(false);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn keeping_both_lets_go_of_a_laid_out_piano_plan_on_the_original() {
        keep_both_over_a_saved_body(true);
    }

    /// The names of the piano libraries the workspace holds besides the open one.
    #[cfg(not(target_arch = "wasm32"))]
    fn copies(open: &Open) -> Vec<String> {
        open.workspace
            .entities()
            .iter()
            .filter(|entity| entity.id != open.id)
            .filter_map(|entity| piano::snapshot(entity.entity.as_deref()?)?.ok())
            .map(|snapshot| snapshot.name)
            .collect()
    }

    /// Record the piano library's working bytes as written to a slot.
    fn sent(open: &mut Open, bytes: Vec<u8>) {
        open.workspace.landed(open.id, bytes);
        open.twice();
    }

    #[test]
    fn a_piano_lay_out_that_lands_in_a_slot_ends_its_plan() {
        let mut open = Open::file("Test Piano.npno", piano_bytes());
        rename_with_an_x(&mut open);
        assert_eq!(lay_out(&mut open), "XTest Piano");
        let bytes = open.entity().bytes.to_vec();
        sent(&mut open, bytes);

        assert_eq!(open.document.piano.renaming(open.entity()).0, None);
        assert!(!open.pends());
        assert!(!open.entity().is_unsaved());
    }

    #[test]
    fn a_piano_edit_made_while_a_send_is_in_flight_outlives_the_send() {
        let mut open = Open::file("Test Piano.npno", piano_bytes());
        rename_with_an_x(&mut open);
        assert_eq!(lay_out(&mut open), "XTest Piano");
        let bytes = open.entity().bytes.to_vec();
        open.frame(Vec::new());
        open.frame(vec![open.on_name_box("XTest Piano")]);
        open.frame(vec![egui::Event::Text("Y".to_string())]);
        open.frame(vec![testing::key(egui::Key::Enter)]);
        sent(&mut open, bytes);

        let (renamed, _) = open.document.piano.renaming(open.entity());
        assert_eq!(renamed.as_deref(), Some("YXTest Piano"));
        assert!(open.pends() && open.entity().is_unsaved());
        assert_eq!(lay_out(&mut open), "YXTest Piano", "a save writes it");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_piano_lay_out_over_a_body_since_replaced_leaves_the_newer_body() {
        let mut open = Open::file("Test Piano.npno", piano_bytes());
        rename_with_an_x(&mut open);
        let (ctx, id) = (open.ctx.clone(), open.id);
        // ⚠️ Not through `settle`, which polls the lay-out and may take its answer
        // before the body is replaced.
        let export = crate::browser::Act::Export(id);
        let held = open.document.piano.hold(&ctx, export, &open.workspace);
        assert_eq!(held, None, "the export waits for the lay-out");
        open.workspace
            .replace_bytes(id, three_root_piano(), Cause::Follow, &mut open.log);
        let applied = open
            .document
            .piano
            .awaited(&ctx, &mut open.workspace, &mut open.log)
            .expect("the lay-out answers");
        assert!(applied.made.is_none(), "what it made is dropped");
        let acts = open
            .document
            .put_back(applied, &mut open.workspace, &mut open.log);

        assert!(open.entity().bytes[..] == three_root_piano()[..]);
        assert!(
            matches!(acts.as_slice(), [crate::browser::Act::Export(at)] if *at == id),
            "the export carries the body the document holds"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_duplicate_of_a_piano_holds_its_pending_plan() {
        let mut open = Open::file("Test Piano.npno", piano_bytes());
        open.place();
        open.workspace.take_file_asks();
        rename_with_an_x(&mut open);
        let id = open.id;
        open.act(vec![crate::browser::Act::DuplicateLocal(id)]);
        let ctx = open.ctx.clone();
        // The lay-out may have answered inside that settle, which polls it.
        if let Some(applied) = open
            .document
            .piano
            .awaited(&ctx, &mut open.workspace, &mut open.log)
        {
            let acts = open
                .document
                .put_back(applied, &mut open.workspace, &mut open.log);
            open.act(acts);
        }

        assert_eq!(copies(&open), ["XTest Piano"]);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn removing_or_restoring_a_piano_leaves_a_library_switch_waiting_on_its_lay_out_to_run() {
        use crate::browser::Act;

        let switch = || Act::OpenLibrary("/elsewhere".into());
        let lets_go = [
            |id| Act::Remove(id),
            |id| Act::Restore {
                id,
                bytes: piano_bytes(),
            },
        ];
        for act in lets_go {
            let mut open = Open::file("Test Piano.npno", piano_bytes());
            rename_with_an_x(&mut open);
            let Open {
                ctx,
                document,
                workspace,
                log,
                id,
                ..
            } = &mut open;
            let held = document.piano.hold(ctx, switch(), workspace);
            assert_eq!(held, None, "the switch waits for the lay-out");

            let mut ran = document.settle(ctx, vec![act(*id)], workspace, &[], log);
            if let Some(applied) = document.piano.awaited(ctx, workspace, log) {
                ran.extend(document.put_back(applied, workspace, log));
            }
            assert!(ran.contains(&switch()), "the switch runs: {ran:?}");
            assert!(ran.contains(&act(*id)), "and so does the act: {ran:?}");
        }
    }

    /// The library folder a piano library held in memory is saved into, as the store
    /// writes it and finds it changed.
    #[cfg(not(target_arch = "wasm32"))]
    struct Library {
        store: crate::store::Store,
        browser: crate::browser::Browser,
        timeline: crate::timeline::Timeline,
        root: testing::Temp,
    }

    #[cfg(not(target_arch = "wasm32"))]
    impl Library {
        /// A library holding "Test Piano.npno", saved from [`piano_bytes`] held in memory.
        fn with_a_held_piano() -> (Open, Library) {
            let mut open = Open::empty();
            let mut library = Library::opened(&mut open, testing::Temp::new());
            open.id = open.workspace.ingest(
                "Test Piano.npno".into(),
                Origin::File("Test Piano.npno".into()),
                piano_bytes(),
                &mut open.log,
            );
            crate::folders::place_new(&mut open.workspace, &library.browser.folders);
            library.sync(&mut open);
            assert!(library.file() == piano_bytes());
            assert!(open.entity().rests().is_none(), "held in memory");
            (open, library)
        }

        /// The library at `root`, opened in `open` and listed.
        fn opened(open: &mut Open, root: testing::Temp) -> Library {
            let store = crate::store::Store::start(testing::backend(&open.ctx, &root));
            let mut library = Library {
                store,
                browser: crate::browser::Browser::default(),
                timeline: crate::timeline::Timeline::default(),
                root,
            };
            assert!(library.next(open), "the library opens");
            while library.store.listing() || library.store.scanning() {
                assert!(library.next(open), "the listing answers");
            }
            library
        }

        /// Quit, and open the library again in a new window with its one file read and
        /// open.
        fn reopened(self, mut open: Open) -> (Open, Library) {
            let Library {
                mut store,
                mut browser,
                mut timeline,
                root,
            } = self;
            let (workspace, log) = (&mut open.workspace, &mut open.log);
            store.close(workspace, &mut browser, &open.queue, &mut timeline, log);
            drop(store);
            let mut open = Open::empty();
            let mut library = Library::opened(&mut open, root);
            open.id = open
                .workspace
                .listed()
                .next()
                .expect("the file is listed")
                .id;
            open.workspace.hurry(open.id);
            loop {
                let (workspace, log) = (&mut open.workspace, &mut open.log);
                library
                    .store
                    .ask(workspace, &library.browser, &open.queue, log);
                while open.workspace.asking() {
                    assert!(library.next(&mut open), "the read answers");
                }
                if !open.workspace.wants() {
                    break;
                }
            }
            open.workspace.settle_files(&mut open.log);
            (open, library)
        }

        fn next(&mut self, open: &mut Open) -> bool {
            let (workspace, log) = (&mut open.workspace, &mut open.log);
            self.store.next(
                workspace,
                &mut self.browser,
                &open.queue,
                &mut self.timeline,
                log,
            )
        }

        /// Write everything, and wait until the disk has it.
        fn sync(&mut self, open: &mut Open) {
            let pass = crate::store::Pass::Last;
            assert!(self
                .store
                .sync(&mut open.workspace, &mut self.browser, pass));
            self.store.rescan();
            while self.store.scanning() {
                assert!(self.next(open), "the rescan answers");
            }
        }

        /// Another program saves a three-root library over the file, and the window gets
        /// the focus back.
        fn saved_over_outside(&mut self, open: &mut Open) {
            std::fs::write(self.root.at("Test Piano.npno"), three_root_piano()).unwrap();
            self.store.focus(false);
            self.store.focus(true);
            while self.store.scanning() {
                assert!(self.next(open), "the rescan answers");
            }
            let (title, _) = self.browser.asking().expect("a question");
            assert_eq!(title, "“Test Piano.npno” changed on disk");
        }

        /// Answer the question, and run what the answer asks as the app runs a frame's
        /// acts, through every lay-out they wait on.
        fn answer(&mut self, open: &mut Open, answer: &str) {
            let acts = self.browser.answer(answer);
            self.act(open, acts);
        }

        fn act(&mut self, open: &mut Open, acts: Vec<crate::browser::Act>) {
            let ctx = open.ctx.clone();
            let mut acts = acts;
            loop {
                let sync = crate::bring::writes(&open.device);
                let ran =
                    open.document
                        .settle(&ctx, acts, &mut open.workspace, &sync, &mut open.log);
                crate::browser::apply(
                    &mut self.browser,
                    &mut crate::shell::Shell::default(),
                    ran,
                    &mut open.workspace,
                    &mut open.device,
                    &mut crate::tabs::Tabs::default(),
                    &mut open.queue,
                    &mut open.builds,
                    &mut open.log,
                );
                let piano = &mut open.document.piano;
                let Some(applied) = piano.awaited(&ctx, &mut open.workspace, &mut open.log) else {
                    return;
                };
                acts = open
                    .document
                    .put_back(applied, &mut open.workspace, &mut open.log);
            }
        }

        fn file(&self) -> Vec<u8> {
            self.root.read("Test Piano.npno")
        }

        /// The files in the library folder, without its own state.
        fn files(&self) -> Vec<String> {
            let mut names = self.root.names("");
            names.retain(|name| !name.starts_with('.'));
            names
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn name_in(bytes: &[u8]) -> String {
        drawbar_format::formats::npno::Library::borrow(bytes)
            .unwrap()
            .name()
            .0
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn keeping_mine_after_a_change_outside_saves_my_piano_plan(laid: bool) {
        let (mut open, mut library) = Library::with_a_held_piano();
        rename_with_an_x(&mut open);
        if laid {
            assert_eq!(lay_out(&mut open), "XTest Piano");
        }
        library.saved_over_outside(&mut open);
        let words = open.twice();
        assert_eq!(roots(&words), ["2 roots"], "the rows show mine");
        let (renamed, _) = open.document.piano.renaming(open.entity());
        assert_eq!(renamed.as_deref(), Some("XTest Piano"));

        library.answer(&mut open, "Keep mine");
        let id = open.id;
        library.act(&mut open, vec![crate::browser::Act::SaveDoc(id)]);
        library.sync(&mut open);
        assert_eq!(
            name_in(&library.file()),
            "XTest Piano",
            "the save writes mine"
        );
        assert!(!open.entity().is_unsaved());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn keeping_mine_after_a_change_outside_saves_a_pending_piano_plan() {
        keeping_mine_after_a_change_outside_saves_my_piano_plan(false);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn keeping_mine_after_a_change_outside_saves_a_laid_out_piano_plan() {
        keeping_mine_after_a_change_outside_saves_my_piano_plan(true);
    }

    /// A plan over a piano library held whole that nothing has laid out yet is kept as
    /// its draft, and is the library's edit again after a quit.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_pending_plan_over_a_held_piano_comes_back_after_a_quit() {
        let (mut open, mut library) = Library::with_a_held_piano();
        rename_with_an_x(&mut open);
        library.sync(&mut open);

        let (mut open, _library) = library.reopened(open);
        open.twice();
        assert!(open.entity().is_unsaved());
        let (renamed, _) = open.document.piano.renaming(open.entity());
        assert_eq!(
            renamed.as_deref(),
            Some("XTest Piano"),
            "the plan came back"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn keeping_both_after_a_change_outside_writes_a_pending_piano_plan_beside_theirs() {
        let (mut open, mut library) = Library::with_a_held_piano();
        rename_with_an_x(&mut open);
        library.saved_over_outside(&mut open);
        open.twice();

        library.answer(&mut open, "Keep both");
        library.sync(&mut open);
        assert_eq!(library.files(), ["Test Piano 2.npno", "Test Piano.npno"]);
        assert_eq!(
            name_in(&library.root.read("Test Piano 2.npno")),
            "XTest Piano"
        );
        assert!(
            library.file() == three_root_piano(),
            "theirs is left as it is"
        );
        let words = open.twice();
        assert_eq!(roots(&words), ["3 roots"], "the original shows theirs");
        assert!(!open.entity().is_unsaved());
    }

    /// A plan over a piano library resting in its file is saved through that file: the
    /// document holds the rewrite of its index, never the library, and a save waits for
    /// the store to write the file again from itself, then runs with the plan gone.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_resting_pianos_plan_is_saved_through_its_file() {
        use crate::browser::Act;

        let bytes = piano_bytes();
        let dir = testing::Temp::new();
        let file = testing::on_disk(&dir, "Test Piano.npno", &bytes);
        let mut open = Open::empty();
        let id = testing::rest(&mut open.workspace, "Test Piano.npno", file.clone());
        open.id = id;
        open.frame(Vec::new());
        open.frame(vec![open.on_name_box("Test Piano")]);
        open.frame(vec![egui::Event::Text("X".to_string())]);
        open.frame(vec![testing::key(egui::Key::Enter)]);

        assert!(open.pends(), "the rename is a plan");
        assert!(open.workspace.edit_of(id).is_some(), "held as a rewrite");
        assert!(open.entity().rests().is_some() && open.entity().held_whole() == 0);
        assert_eq!(file.take_reads(), [], "nothing was read to plan it");

        let ctx = open.ctx.clone();
        let Open {
            document,
            workspace,
            log,
            ..
        } = &mut open;
        let ran = document.settle(&ctx, vec![Act::SaveDoc(id)], workspace, &[], log);
        assert_eq!(ran, [], "the save waits for the file");
        assert!(!document.piano.applying(), "nothing lays it out in memory");

        let (from, edit) = workspace.send_edit(id).expect("the store takes it");
        let (out, _) = testing::streamed(&edit.pieces(&from).unwrap(), &bytes);
        std::fs::write(dir.at("Saved.npno"), out.unwrap()).unwrap();
        let saved = crate::ondisk::OnDisk::open(dir.at("Saved.npno"), None)
            .unwrap()
            .unwrap();
        workspace.edit_saved(id, std::sync::Arc::new(saved));
        let ran = document.settle(&ctx, Vec::new(), workspace, &[], log);
        assert_eq!(ran, [Act::SaveDoc(id)]);

        let renamed = piano::snapshot(
            &drawbar_format::from_stream(&mut std::io::Cursor::new(dir.read("Saved.npno")))
                .unwrap(),
        );
        assert!(renamed.unwrap().unwrap().name.contains('X'));
        open.frame(Vec::new());
        assert!(!open.pends(), "the plan went with the save");
        assert!(!open.entity().is_unsaved());
    }

    /// A plan over a piano library resting in its file stays when the file is saved over
    /// outside drawbar: the document shows it made again over the file as it is now.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_resting_pianos_plan_follows_its_file_saved_over_outside() {
        let dir = testing::Temp::new();
        let file = testing::on_disk(&dir, "Test Piano.npno", &piano_bytes());
        let mut open = Open::empty();
        let id = testing::rest(&mut open.workspace, "Test Piano.npno", file);
        open.id = id;
        open.frame(Vec::new());
        open.frame(vec![open.on_name_box("Test Piano")]);
        open.frame(vec![egui::Event::Text("X".to_string())]);
        open.frame(vec![testing::key(egui::Key::Enter)]);
        assert!(open.workspace.edit_of(id).is_some(), "the rename is a plan");

        let theirs = testing::on_disk(&dir, "Theirs.npno", &piano_bytes());
        open.workspace.adopt_file(id, theirs.clone());
        open.act(Vec::new());
        open.twice();

        let (over, _) = open.workspace.edit_of(id).expect("the plan is kept");
        assert!(
            std::sync::Arc::ptr_eq(over, &theirs),
            "made over their file"
        );
        assert!(open.pends() && open.entity().is_unsaved());
        let (renamed, _) = open.document.piano.renaming(open.entity());
        assert!(
            renamed.is_some_and(|name| name.contains('X')),
            "the document shows the plan over their file"
        );
    }

    /// A pending plan marks the asset unsaved, which offers Revert. A revert drops the
    /// plan whichever control raised it; the File menu raises the same act as the
    /// header.
    #[test]
    fn reverting_a_piano_from_the_menu_drops_the_plan_it_was_holding() {
        let mut open = Open::file("Test Piano.npno", piano_bytes());
        open.frame(Vec::new());
        open.frame(vec![open.on_name_box("Test Piano")]);
        open.frame(vec![egui::Event::Text("X".to_string())]);
        open.frame(vec![testing::key(egui::Key::Enter)]);
        assert!(open.pends());
        assert!(
            open.entity().is_unsaved(),
            "which offers Revert in the menu",
        );
        assert_eq!(
            open.entity().bytes,
            *open.entity().saved.bytes(),
            "though no body was copied for it",
        );

        let ctx = open.ctx.clone();
        let acts = open.document.settle(
            &ctx,
            vec![crate::browser::Act::Revert(open.id)],
            &mut open.workspace,
            &[],
            &mut open.log,
        );
        assert!(acts.is_empty(), "the document reverts it");
        assert!(!open.pends(), "the revert drops the plan");
        assert!(
            !open.entity().is_unsaved(),
            "the asset is back to its saved bytes",
        );
        assert!(
            open.log.status().1.contains("back as it was last saved"),
            "{}",
            open.log.status().1,
        );
    }

    /// What one recorded working copy is, without dumping its body.
    fn told(working: &Working) -> String {
        match working {
            Working::Body(bytes) => format!("a body of {} bytes", bytes.len()),
            Working::Edit { over, edit } => format!("an edit over {over}: {edit:?}"),
        }
    }

    impl Open {
        fn working(&self) -> Working {
            self.document
                .working(&self.workspace, self.id)
                .expect("it is read")
        }

        fn hold(&mut self, working: &Working) -> bool {
            let Open {
                document,
                workspace,
                log,
                ..
            } = self;
            document.hold(self.id, working, workspace, log)
        }

        fn apply(&mut self, sets: &[(&str, &str)]) {
            let sets = sets
                .iter()
                .map(|(path, value)| ((*path).to_string(), (*value).to_string()))
                .collect();
            let Open {
                document,
                workspace,
                log,
                ..
            } = self;
            document.apply(self.id, sets, workspace, log).unwrap();
        }

        /// Hold `working`, and check it is held exactly, and that holding what is held
        /// then changes nothing.
        fn holds(&mut self, working: &Working) {
            assert!(self.hold(working), "{} is held", told(working));
            let now = self.working();
            assert!(
                now == *working,
                "{} reads back as {}",
                told(working),
                told(&now)
            );
            let (stamp, pending) = (
                self.entity().stamp,
                self.document.pends(self.id, &self.workspace),
            );
            assert!(self.hold(&now));
            assert_eq!(
                (
                    self.entity().stamp,
                    self.document.pends(self.id, &self.workspace)
                ),
                (stamp, pending),
                "holding what it holds changes nothing"
            );
        }
    }

    #[test]
    fn a_program_held_back_holds_the_bytes_it_held() {
        let mut open = Open::fresh(Fresh::Program);
        open.frame(Vec::new());
        let (before, unsaved) = (open.working(), open.entity().is_unsaved());
        open.set(&[("center_panel.gain", "96")]);
        let after = open.working();
        assert!(after != before, "the edit is a working copy of its own");

        open.holds(&before);
        assert!(open.entity().bytes == *body_of(&before));
        assert_eq!(open.entity().is_unsaved(), unsaved);
        open.holds(&after);
        assert!(open.entity().is_unsaved());
    }

    fn body_of(working: &Working) -> &crate::workspace::Bytes {
        match working {
            Working::Body(bytes) => bytes,
            Working::Edit { .. } => panic!("{} is no body", told(working)),
        }
    }

    #[test]
    fn a_note_held_back_shows_the_words_it_held() {
        let mut open = Open::file("Set 1.txt", b"Set 1\n".to_vec());
        open.frame(Vec::new());
        let before = open.working();
        open.apply(&[("text", "Set 2\n")]);
        let after = open.working();

        open.holds(&before);
        assert!(open.twice().iter().any(|word| word == "Set 1\n"));
        assert!(!open.entity().is_unsaved(), "it holds what it was saved as");
        open.holds(&after);
        assert!(open.twice().iter().any(|word| word == "Set 2\n"));
        assert!(open.entity().is_unsaved());
    }

    #[test]
    fn a_name_box_shows_the_name_held_back() {
        let mut open = Open::file("whatever.nsmp", sample_bytes());
        open.frame(Vec::new());
        let before = open.working();
        open.apply(&[("name", "Vibes")]);
        open.frame(Vec::new());
        assert_eq!(open.state().name, "Vibes");
        let after = open.working();

        open.holds(&before);
        open.frame(Vec::new());
        assert_eq!(open.state().name, "Marimba");
        assert!(!open.entity().is_unsaved());
        open.holds(&after);
        open.frame(Vec::new());
        assert_eq!(open.state().name, "Vibes");
    }

    #[test]
    fn a_path_box_shows_the_path_held_back() {
        let mut open = Open::file("clarinet.nsmpproj", project_bytes());
        open.frame(Vec::new());
        let decoded = open.entity().entity.as_deref().unwrap();
        let file = project::snapshot(decoded).unwrap().unwrap().files[0].id;
        let before = open.working();
        let path = format!("file{file}.path");
        open.apply(&[(&path, "audio/elsewhere.wav")]);
        open.frame(Vec::new());
        open.state()
            .paths
            .insert(file, "audio/elsewhere.wav".to_string());

        open.holds(&before);
        open.frame(Vec::new());
        assert_ne!(
            open.state().paths.get(&file).map(String::as_str),
            Some("audio/elsewhere.wav")
        );
    }

    impl Open {
        /// The gain the open take's control reads, and whether the bytes the next gain
        /// is applied to are `original`.
        fn gain_over(&mut self, original: &[u8]) -> (f64, bool) {
            self.frame(Vec::new());
            let state = self.state().wav.as_ref().expect("a WAV state");
            (state.gain, state.original() == original)
        }
    }

    /// A take's gain is measured against the bytes it was saved as, wherever that
    /// baseline moves: a save, its undo and redo, a refused save, and a change made
    /// outside kept under the user's own.
    #[test]
    fn a_takes_gain_follows_its_saved_baseline_moving() {
        let mut open = Open::file("take.wav", wav_bytes());
        let path = crate::store::LibPath::parse("take.wav").unwrap();
        open.workspace.place(open.id, path);
        open.workspace.take_file_asks();
        open.frame(Vec::new());
        let (id, filed, first) = (open.id, wav_bytes(), open.entity().saved.clone());
        open.apply(&[(wav::GAIN, "6.0")]);
        let louder = open.entity().bytes.to_vec();
        assert_eq!(open.gain_over(&filed), (6.0, true));

        open.workspace.mark_saved(id);
        assert_eq!(open.gain_over(&louder), (0.0, true), "saved");
        let second = open.entity().saved.clone();
        open.workspace.take_file_asks();
        open.workspace.send_save(id, true);
        open.workspace.save_landed(id);
        open.workspace.refile(id, first);
        assert!(open.entity().is_unsaved());
        assert_eq!(open.gain_over(&filed), (6.0, true), "the save undone");
        open.workspace.refile(id, second);
        assert_eq!(open.gain_over(&louder), (0.0, true), "and redone");

        open.apply(&[(wav::GAIN, "3.0")]);
        open.workspace.mark_saved(id);
        open.frame(Vec::new());
        open.workspace.take_file_asks();
        open.workspace.send_save(id, true);
        assert!(!open.workspace.unsave(id));
        assert_eq!(open.gain_over(&louder), (3.0, true), "the save refused");

        let theirs = marked_take(&["069-b0-v22"]);
        open.workspace.rebase(id, theirs, &mut open.log);
        let mine = open.entity().bytes.to_vec();
        assert_eq!(open.gain_over(&mine), (0.0, true), "theirs kept under mine");
    }

    /// A take with two hits, both of key 69.
    fn marked_take(labels: &[&str]) -> Vec<u8> {
        use drawbar_format::wav as prep;
        let audio = prep::Audio {
            rate: 44_100,
            channels: 1,
            samples: (0..44_100 * 3)
                .map(|i| 0.3 * (i as f32 * 0.06).sin())
                .collect(),
        };
        let regions = labels
            .iter()
            .enumerate()
            .map(|(at, label)| prep::Region {
                start: 10_000 + 60_000 * at as u32,
                frames: 30_000,
                label: (*label).into(),
            })
            .collect();
        let marks = prep::Marks {
            regions,
            loops: Vec::new(),
        };
        let bytes = prep::write(&audio, prep::Encoding::Int { bits: 16 }).unwrap();
        prep::with_marks(&bytes, &marks).unwrap()
    }

    #[test]
    fn a_wav_held_back_drops_a_pick_it_does_not_mark_and_a_search_of_other_bytes() {
        use drawbar_format::formats::npno::encode::LayerTag;
        let mut open = Open::file("take.wav", marked_take(&["069-b0-v22", "069-b0-v60"]));
        open.frame(Vec::new());
        let ctx = open.ctx.clone();
        let state = open.state().wav.as_mut().unwrap();
        state.view.picked = Some((69, LayerTag::Value(60)));
        let audio = state.audio().unwrap().clone();
        state.detect.start(&ctx, &audio);

        let fewer = Working::Body(marked_take(&["069-b0-v22"]).into());
        assert!(open.hold(&fewer));
        assert!(!open.state().wav.as_ref().unwrap().detect.running());
        open.frame(Vec::new());
        assert_eq!(open.state().wav.as_ref().unwrap().view.picked, None);
    }

    #[test]
    fn a_wav_held_back_keeps_a_pick_it_still_marks() {
        use drawbar_format::formats::npno::encode::LayerTag;
        let mut open = Open::file("take.wav", marked_take(&["069-b0-v22", "069-b0-v60"]));
        open.frame(Vec::new());
        let before = open.working();
        let picked = Some((69, LayerTag::Value(22)));
        open.state().wav.as_mut().unwrap().view.picked = picked;
        open.apply(&[(&format!("{}069-b0-v60", wav::RENAMED), "069-b0-v90")]);
        let after = open.working();

        open.holds(&before);
        open.frame(Vec::new());
        assert_eq!(open.state().wav.as_ref().unwrap().view.picked, picked);
        open.holds(&after);
    }

    /// The edit [`a_take_edited`] makes: the hit of v60 renamed to v90, and the kind.
    fn take_edit() -> [(String, &'static str); 2] {
        [
            (format!("{}069-b0-v60", wav::RENAMED), "069-b0-v90"),
            (wav::KIND.to_string(), "wurlitzer"),
        ]
    }

    /// A take of two hits, saved in the library as take.wav and open.
    fn a_take() -> Open {
        let mut open = Open::file("take.wav", marked_take(&["069-b0-v22", "069-b0-v60"]));
        let path = crate::store::LibPath::parse("take.wav").unwrap();
        open.workspace.place(open.id, path);
        open.workspace.take_file_asks();
        open.frame(Vec::new());
        open
    }

    /// [`a_take`] with [`take_edit`] made of it.
    fn a_take_edited() -> Open {
        let mut open = a_take();
        let edit = take_edit();
        open.apply(&edit.each_ref().map(|(path, value)| (path.as_str(), *value)));
        open.frame(Vec::new());
        open
    }

    /// What [`take_edit`] makes of `saved`, a take [`marked_take`] made of two hits,
    /// written by the format's own writers.
    fn take_edited(saved: &[u8]) -> Vec<u8> {
        use drawbar_format::wav as prep;
        let settings = prep::Settings {
            kind: Some("wurlitzer".into()),
            ..prep::Settings::default()
        };
        let region = |start, label: &str| prep::Region {
            start,
            frames: 30_000,
            label: label.into(),
        };
        let marks = prep::Marks {
            regions: vec![region(10_000, "069-b0-v22"), region(70_000, "069-b0-v90")],
            loops: Vec::new(),
        };
        prep::with_marks(&prep::with_settings(saved, &settings).unwrap(), &marks).unwrap()
    }

    /// Save the open document as the app does, and land the save.
    fn saved(open: &mut Open) {
        open.workspace.mark_saved(open.id);
        assert_eq!(
            open.workspace.take_file_asks(),
            vec![crate::workspace::FileAsk::Save(open.id)]
        );
        open.workspace.send_save(open.id, true);
        open.workspace.save_landed(open.id);
    }

    #[test]
    fn an_unsaved_edit_of_a_takes_marks_holds_its_audio_once() {
        let mut open = a_take_edited();
        let len = marked_take(&["069-b0-v22", "069-b0-v60"]).len() as u64;
        assert!(open.entity().is_unsaved());
        assert_eq!(open.entity().held_whole(), len, "the take's bytes, once");
        let working = open.working();
        assert!(working.size() < 1024, "{}", told(&working));
        let said = open.frame(Vec::new());
        assert!(said.iter().any(|word| word == "Reed piano"), "{said:?}");
    }

    #[test]
    fn saving_an_edit_of_a_takes_marks_writes_them_into_the_saved_file() {
        let mut open = a_take_edited();
        let filed = marked_take(&["069-b0-v22", "069-b0-v60"]);
        saved(&mut open);
        assert!(!open.entity().is_unsaved());
        assert!(*open.entity().saved.bytes() == take_edited(&filed));
        assert_eq!(open.entity().held_whole(), take_edited(&filed).len() as u64);
    }

    #[test]
    fn an_edit_of_a_takes_marks_undone_past_its_save_is_saved_back() {
        use drawbar_format::wav as prep;
        let mut open = a_take();
        let filed = open.entity().bytes.to_vec();
        let before = open.working();
        let edit = take_edit();
        open.apply(&edit.each_ref().map(|(path, value)| (path.as_str(), *value)));
        let after = open.working();
        saved(&mut open);
        assert!(open.working() == after, "the save leaves the working copy");

        open.holds(&before);
        assert!(open.entity().is_unsaved(), "the file holds the edit");
        saved(&mut open);
        let back = open.entity().saved.bytes();
        assert_eq!(
            prep::read_marks(back).unwrap(),
            prep::read_marks(&filed).unwrap()
        );
        assert_eq!(
            prep::read_settings(back).unwrap(),
            prep::read_settings(&filed).unwrap()
        );
        assert!(prep::read(back).unwrap() == prep::read(&filed).unwrap());

        let back = back.to_vec();
        open.holds(&after);
        saved(&mut open);
        assert!(
            *open.entity().saved.bytes() == take_edited(&back),
            "and redone"
        );
    }

    #[test]
    fn a_takes_marks_edit_is_kept_as_its_bytes_under_a_file_changed_outside() {
        let mut open = a_take();
        let edit = take_edit();
        open.apply(&edit.each_ref().map(|(path, value)| (path.as_str(), *value)));
        let after = open.working();
        let theirs = marked_take(&["069-b0-v22"]);
        open.workspace
            .rebase(open.id, theirs.clone(), &mut open.log);
        open.frame(Vec::new());
        let mine = take_edited(&marked_take(&["069-b0-v22", "069-b0-v60"]));
        assert!(open.working() == Working::Body(mine.clone().into()));
        assert!(open.entity().is_unsaved());
        let held = open
            .document
            .holds(&open.workspace, open.id, &mut after.clone());
        assert!(!held, "Undo lets the edit's step go");

        let kept = open.working();
        open.document
            .revert(open.id, &mut open.workspace, &mut open.log);
        assert!(open.entity().bytes == theirs, "theirs taken");
        open.holds(&kept);
        assert!(open.entity().bytes == mine);
    }

    #[test]
    fn a_takes_marks_edit_stays_after_its_save_fails() {
        let mut open = a_take_edited();
        let filed = marked_take(&["069-b0-v22", "069-b0-v60"]);
        let working = open.working();
        open.workspace.mark_saved(open.id);
        open.workspace.take_file_asks();
        open.workspace.send_save(open.id, true);
        assert!(!open.workspace.unsave(open.id));
        assert!(open.entity().is_unsaved(), "the file holds what it held");
        assert!(open.working() == working);
        saved(&mut open);
        assert!(*open.entity().saved.bytes() == take_edited(&filed));
    }

    #[test]
    fn a_gain_over_a_takes_marks_edit_is_a_body_that_undoes_back_to_the_edit() {
        use drawbar_format::wav as prep;
        let mut open = a_take_edited();
        let edited = take_edited(&marked_take(&["069-b0-v22", "069-b0-v60"]));
        let take = open.working();
        open.apply(&[(wav::GAIN, "6.0")]);
        let gained = open.working();
        assert!(matches!(gained, Working::Body(_)), "{}", told(&gained));
        assert_eq!(
            prep::read_marks(&open.body()).unwrap(),
            prep::read_marks(&edited).unwrap()
        );

        open.holds(&take);
        assert!(open.body() == edited);
        open.holds(&gained);
    }

    #[test]
    fn a_gain_undone_past_its_save_puts_the_take_back_as_it_was() {
        let mut open = a_take();
        let filed = open.entity().bytes.to_vec();
        let before = open.working();
        open.apply(&[(wav::GAIN, "6.0")]);
        saved(&mut open);
        assert!(*open.entity().saved.bytes() != filed);

        open.holds(&before);
        assert!(open.entity().is_unsaved());
        saved(&mut open);
        assert!(*open.entity().saved.bytes() == filed, "the take as it was");
    }

    impl Open {
        /// Make `sets` as the user does, and return the step the timeline records of it:
        /// what the document held before, as noted, and after.
        fn step(&mut self, sets: &[(&str, &str)]) -> (Working, Working) {
            self.workspace.take_notes();
            self.apply(sets);
            let notes = self.workspace.take_notes();
            let note = notes.into_iter().find(|note| note.id == self.id);
            (note.expect("the edit is noted").before, self.working())
        }
    }

    #[test]
    fn a_gain_between_edits_of_the_marks_undoes_past_their_save() {
        let mut open = a_take();
        let filed = open.entity().bytes.to_vec();
        let edit = take_edit();
        open.step(&edit.each_ref().map(|(path, value)| (path.as_str(), *value)));
        let (before_gain, _) = open.step(&[(wav::GAIN, "6.0")]);
        let (before_clean, _) = open.step(&[(wav::CLEAN, "off")]);
        saved(&mut open);

        open.holds(&before_clean);
        open.holds(&before_gain);
        assert!(open.entity().is_unsaved());
        saved(&mut open);
        assert!(*open.entity().saved.bytes() == take_edited(&filed));
    }

    #[test]
    fn a_take_stays_over_its_bytes_when_they_are_counted_saved_again() {
        let mut open = a_take_edited();
        let working = open.working();
        let bytes = open.entity().bytes.clone();
        let stamp = open.entity().saved.stamp() + 1_000;
        open.workspace
            .refile(open.id, crate::workspace::Baseline::read(bytes, stamp));
        assert!(open.working() == working, "{}", told(&open.working()));
        assert!(open.entity().is_unsaved());
    }

    #[test]
    fn a_take_overwritten_by_its_own_bytes_is_let_go() {
        let mut open = a_take_edited();
        let filed = marked_take(&["069-b0-v22", "069-b0-v60"]);
        open.workspace
            .save_over(open.id, filed.clone(), None, &mut open.log);
        open.workspace.mark_saved(open.id);
        assert!(
            *open.entity().saved.bytes() == filed,
            "the bytes written over it"
        );
        assert!(open.workspace.take(open.id).is_none());
    }

    #[test]
    fn a_take_is_not_laid_over_audio_it_was_not_made_over() {
        let mut open = a_take();
        let edit = take_edit();
        open.apply(&edit.each_ref().map(|(path, value)| (path.as_str(), *value)));
        saved(&mut open);
        open.apply(&[(wav::CLEAN, "off")]);
        let after = open.working();
        saved(&mut open);
        let theirs = crate::testing::wav_bytes();
        open.workspace.adopt(open.id, theirs.clone(), &mut open.log);
        assert!(!open.hold(&after), "the step's audio is gone");
        assert!(open.entity().bytes == theirs);
        assert!(!open.entity().is_unsaved());
    }

    #[test]
    fn an_edit_of_a_takes_marks_reverted_after_a_save_is_redone_after_every_undo() {
        let mut open = a_take();
        let first = open.entity().saved.clone();
        let edit = take_edit();
        let (b1, a1) = open.step(&edit.each_ref().map(|(path, value)| (path.as_str(), *value)));
        saved(&mut open);
        let (b2, _) = open.step(&[(wav::CLEAN, "off")]);
        open.workspace.take_notes();
        open.document
            .revert(open.id, &mut open.workspace, &mut open.log);
        let notes = open.workspace.take_notes();
        let reverted = notes.into_iter().find(|note| note.id == open.id).unwrap();

        open.holds(&reverted.before);
        open.holds(&b2);
        open.workspace.refile(open.id, first);
        open.holds(&b1);
        open.holds(&a1);
        assert!(open.entity().is_unsaved());
    }

    #[test]
    fn a_take_a_gain_left_is_let_go_when_its_bytes_are_written_over_it() {
        let mut open = a_take_edited();
        let filed = marked_take(&["069-b0-v22", "069-b0-v60"]);
        open.apply(&[(wav::GAIN, "6.0")]);
        open.workspace
            .save_over(open.id, filed.clone(), None, &mut open.log);
        open.workspace.mark_saved(open.id);
        assert!(
            *open.entity().saved.bytes() == filed,
            "the bytes written over it"
        );
    }

    #[test]
    fn a_takes_row_is_named_by_the_marks_its_unsaved_edit_leaves() {
        use crate::browser::{qualifier, Kept, Qualifier};
        let mut open = Open::file("take.wav", marked_take(&[]));
        open.frame(Vec::new());
        let named = |open: &Open| {
            let kept = Kept::of(&open.workspace);
            qualifier(&open.workspace, open.entity(), &kept, None)
        };
        assert_eq!(named(&open), None, "as recorded");
        open.apply(&[(&format!("{}069-b0-v22", wav::ADDED), "10000..40000")]);
        assert!(open.entity().is_unsaved());
        assert_eq!(
            named(&open),
            Some(Qualifier::Processed),
            "it marks a hit now"
        );
    }

    #[test]
    fn a_duplicate_of_a_take_holds_its_unsaved_marks() {
        let mut open = a_take_edited();
        let filed = marked_take(&["069-b0-v22", "069-b0-v60"]);
        let copy = open.workspace.duplicate(open.id, &mut open.log).unwrap();
        let copy = open.workspace.get(copy).unwrap();
        assert!(copy.bytes == take_edited(&filed));
    }

    /// A sample instrument resting in its file, with the edit `sets` make of it.
    #[cfg(not(target_arch = "wasm32"))]
    fn resting_sample(dir: &testing::Temp, sets: &[(&str, &str)]) -> Open {
        let file = testing::on_disk(dir, "Marimba.nsmp", &sample_bytes());
        let mut open = Open::empty();
        open.id = testing::rest(&mut open.workspace, "Marimba.nsmp", file);
        open.twice();
        open.apply(sets);
        open
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_resting_sample_held_back_shows_the_edit_held() {
        let dir = testing::Temp::new();
        let mut open = resting_sample(&dir, &[]);
        let before = open.working();
        open.apply(&[("name", "Vibes")]);
        let after = open.working();
        assert!(
            matches!(
                &after,
                Working::Edit {
                    edit: Some(Edit::Sample(_)),
                    ..
                }
            ),
            "{}",
            told(&after)
        );

        open.holds(&before);
        assert_eq!(
            open.document.instrument_name(open.id, &open.workspace),
            "Marimba"
        );
        assert!(!open.document.pends(open.id, &open.workspace) && !open.entity().is_unsaved());
        open.holds(&after);
        open.frame(Vec::new());
        assert_eq!(
            open.document.instrument_name(open.id, &open.workspace),
            "Vibes"
        );
        assert_eq!(open.state().name, "Vibes");
        assert!(open.entity().is_unsaved());
    }

    /// A save asked of a document waits on the store while Undo waits on it. Where a
    /// hold comes anyway, as a Save and an Undo picked in one frame, the save writes the
    /// edit the document holds after it, which is the one it shows, and the act that
    /// waited runs once that is saved.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_hold_while_a_save_waits_saves_the_edit_it_puts_back() {
        let dir = testing::Temp::new();
        let mut open = resting_sample(&dir, &[("name", "Vibes")]);
        let vibes = open.working();
        open.apply(&[("name", "Bells")]);
        let id = open.id;
        assert!(!open.document.awaits_save(id, &open.workspace));
        let export = || crate::browser::Act::Export(id);
        assert_eq!(open.settled(vec![export()]), []);
        assert!(open.document.awaits_save(id, &open.workspace), "Undo waits");

        assert!(open.hold(&vibes));
        open.frame(Vec::new());
        assert_eq!(open.document.instrument_name(id, &open.workspace), "Vibes");
        let (from, edit) = open.workspace.send_edit(id).expect("the save goes on");
        let (out, _) = testing::streamed(&edit.pieces(&from).unwrap(), &sample_bytes());
        let saved = sample::apply(&sample_bytes(), &[("name".into(), "Vibes".into())]);
        assert!(out.unwrap() == saved.unwrap(), "it writes the edit shown");
        std::fs::write(
            dir.at("Saved.nsmp"),
            sample::apply(&sample_bytes(), &[("name".into(), "Vibes".into())]).unwrap(),
        )
        .unwrap();
        let file = crate::ondisk::OnDisk::open(dir.at("Saved.nsmp"), None)
            .unwrap()
            .unwrap();
        open.workspace.edit_saved(id, std::sync::Arc::new(file));
        assert_eq!(open.settled(Vec::new()), [export()], "what waited runs");
        assert!(!open.document.awaits_save(id, &open.workspace));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_resting_sample_set_there_and_back_holds_what_it_held() {
        let dir = testing::Temp::new();
        let mut open = resting_sample(&dir, &[("name", "Vibes")]);
        let before = open.working();

        open.apply(&[("name", "Bells")]);
        open.apply(&[("name", "Vibes")]);

        assert!(open.working() == before, "{}", told(&open.working()));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn undo_waits_for_each_document_an_act_waiting_on_a_save_carries() {
        let dir = testing::Temp::new();
        let mut open = resting_sample(&dir, &[("name", "Vibes")]);
        let mut fresh = || open.workspace.create(Fresh::Program, &mut open.log);
        let (carried, other) = (fresh().unwrap(), fresh().unwrap());
        let bundle = crate::browser::Act::ExportBundle {
            ids: vec![open.id, carried],
            slots: Vec::new(),
            reading: Vec::new(),
            gathered: false,
        };

        assert_eq!(open.settled(vec![bundle]), []);

        let waits = |id: u64| open.document.awaits_save(id, &open.workspace);
        assert!(waits(open.id) && waits(carried));
        assert!(!waits(other), "one the act does not carry goes on");
    }

    /// The plan a resting piano's edit holds names no baseline: the edit's working copy
    /// does. A file read again unchanged, which marks the editor's plan afresh, leaves a
    /// plan edited there and back holding what it held.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_resting_pianos_plan_edited_there_and_back_over_its_file_read_again_is_no_change() {
        let dir = testing::Temp::new();
        let file = testing::on_disk(&dir, "Test Piano.npno", &piano_bytes());
        let mut open = Open::empty();
        open.id = testing::rest(&mut open.workspace, "Test Piano.npno", file);
        open.frame(Vec::new());
        renamed_piano(&mut open);
        let again = testing::on_disk(&dir, "Test Piano.npno", &piano_bytes());
        open.workspace.rest_again(open.id, again);
        open.twice();
        let renamed = open.document.piano.shown().clone();
        open.workspace.take_notes();

        for plan in [piano::Plan::trimmed("B", 72, 0), renamed] {
            open.document.piano.redraft(plan);
            let Open {
                document,
                workspace,
                log,
                id,
                ..
            } = &mut open;
            document.replan(*id, workspace, log);
        }
        let noted = open.workspace.take_notes();
        let [note] = noted.as_slice() else {
            panic!("{} notes", noted.len());
        };
        assert!(
            note.before == open.working(),
            "{} came back as {}",
            told(&note.before),
            told(&open.working())
        );
    }

    /// A frame that moves no baseline allocates nothing to follow the plans it keeps.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_idle_settle_allocates_nothing_for_a_piano_it_keeps() {
        let mut open = Open::file("Test Piano.npno", piano_bytes());
        renamed_piano(&mut open);
        open.settled(Vec::new());
        let ctx = open.ctx.clone();
        let Open {
            document,
            workspace,
            log,
            ..
        } = &mut open;
        let (ran, largest) =
            testing::largest_allocation(|| document.settle(&ctx, Vec::new(), workspace, &[], log));
        assert_eq!((ran, largest), (Vec::new(), 0));
    }

    /// A piano library held whole over the file it was read from, as a kept draft of its
    /// bytes leaves it, renamed in its editor.
    #[cfg(not(target_arch = "wasm32"))]
    fn drafted_piano(dir: &testing::Temp) -> Open {
        let file = testing::on_disk(dir, "Test Piano.npno", &piano_bytes());
        let mut open = Open::empty();
        open.id = testing::rest(&mut open.workspace, "Test Piano.npno", file);
        open.frame(Vec::new());
        let draft =
            piano::rebuild(&piano_bytes(), &piano::Plan::trimmed("Test Piano", 60, 0)).unwrap();
        open.workspace
            .replace_bytes(open.id, draft, Cause::Follow, &mut open.log);
        open.frame(Vec::new());
        assert!(piano::held_whole(open.entity()));
        renamed_piano(&mut open);
        open
    }

    /// The body a kept draft holds is in no file, so the step of a revert that lets it go
    /// carries it, and Undo, Redo and Undo again each hold what they name.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_revert_of_a_drafted_piano_undoes_to_the_draft_and_its_plan() {
        for laid in [false, true] {
            let dir = testing::Temp::new();
            let mut open = drafted_piano(&dir);
            let edited = open.working();
            if laid {
                open.lay_out();
                assert!(open.working() == edited, "a lay-out changes nothing held");
            }
            open.workspace.take_notes();
            let Open {
                document,
                workspace,
                log,
                id,
                ..
            } = &mut open;
            document.revert(*id, workspace, log);
            let noted = open.workspace.take_notes();
            let [note] = noted.as_slice() else {
                panic!("{} notes", noted.len());
            };
            assert!(note.revert && note.before == edited);
            let reverted = open.working();
            assert!(open.entity().rests().is_some() && !renames(&open));

            open.holds(&note.before);
            open.frame(Vec::new());
            assert!(renames(&open) && open.entity().is_unsaved());
            assert!(
                open.working() == edited,
                "the steps before the revert match"
            );
            open.holds(&reverted);
            open.frame(Vec::new());
            assert!(open.entity().rests().is_some() && !open.entity().is_unsaved());
            open.holds(&note.before);
            open.lay_out();
            let draft = piano::rebuild(&piano_bytes(), &piano::Plan::trimmed("Test Piano", 60, 0));
            let renamed = piano::Plan::trimmed("XTest Piano", 60, 0);
            let wanted = piano::rebuild(&piano_bytes(), &renamed).unwrap();
            assert!(draft.unwrap() != wanted);
            assert!(*open.entity().bytes == *wanted, "the draft, renamed");
        }
    }

    impl Open {
        /// What a hold could change: the bytes and their stamp, the baseline, the edit
        /// held over the file, and what the editors hold.
        fn held_state(&self) -> String {
            let entity = self.entity();
            format!(
                "bytes {} crc {:08x} stamp {}, saved {}, resting {}, edit {:?}, pending {}, \
                 renaming {:?}",
                entity.bytes.len(),
                drawbar_format::crc::crc32(&entity.bytes),
                entity.stamp,
                entity.saved.stamp(),
                entity.rests().is_some(),
                self.workspace.edit(self.id),
                self.document.pends(self.id, &self.workspace),
                self.document.renaming(entity),
            )
        }

        /// Check `hold` refuses `working` and leaves everything as it was.
        fn refuses(&mut self, working: Working, said: &str) {
            let was = self.held_state();
            assert!(!self.hold(&working), "{said}: it is held");
            assert_eq!(self.held_state(), was, "{said}: a refused hold changed it");
            self.frame(Vec::new());
            assert_eq!(self.held_state(), was, "{said}: and the next frame");
        }
    }

    /// A hold is all or nothing: a working copy the document cannot hold exactly changes
    /// nothing.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_hold_the_document_cannot_take_changes_nothing() {
        let dir = testing::Temp::new();
        let mut open = drafted_piano(&dir);
        let elsewhere = Working::Edit {
            over: open.entity().saved.stamp() + 1_000,
            edit: Some(Edit::Piano(piano::Plan::trimmed("A", 60, 0))),
        };
        open.refuses(elsewhere, "a plan over a body the piano does not hold");
        let body = Working::Body(open.entity().saved.bytes().clone());
        open.refuses(body, "a body of a piano held whole");

        let mut open = Open::empty();
        let file = testing::on_disk(&dir, "Test Piano.npno", &piano_bytes());
        open.id = testing::rest(&mut open.workspace, "Test Piano.npno", file);
        open.twice();
        let draft = piano::rebuild(&piano_bytes(), &piano::Plan::trimmed("A", 60, 0)).unwrap();
        open.refuses(Working::Body(draft.into()), "a body of a resting piano");

        let mut open = resting_sample(&dir, &[("name", "Vibes")]);
        let over = open.entity().saved.stamp();
        let moved = Working::Edit {
            over: over + 1,
            edit: None,
        };
        open.refuses(moved, "an edit over another baseline");
        let nothing = Edit::Sample(vec![("name".into(), "Marimba".into())]);
        let nothing = Working::Edit {
            over,
            edit: Some(nothing),
        };
        open.refuses(nothing, "an edit that changes nothing over the file");

        let mut open = Open::empty();
        std::fs::write(dir.at("Checked.nsmp"), sample_bytes()).unwrap();
        let crc = drawbar_format::crc::crc32(&sample_bytes());
        let checked = crate::ondisk::OnDisk::open(dir.at("Checked.nsmp"), Some(crc))
            .unwrap()
            .unwrap();
        open.id = testing::rest(&mut open.workspace, "Checked.nsmp", checked.into());
        open.twice();
        open.refuses(
            Working::Body(sample_bytes().into()),
            "a body the checked file it rests in holds",
        );

        let mut open = Open::fresh(Fresh::Program);
        open.frame(Vec::new());
        let over = open.entity().saved.stamp();
        let edit = Working::Edit { over, edit: None };
        open.refuses(edit, "an edit of a document with no file");
    }

    /// A piano library the user renamed by typing `X` into its name box.
    fn renamed_piano(open: &mut Open) {
        open.frame(Vec::new());
        open.frame(vec![open.on_name_box("Test Piano")]);
        open.frame(vec![egui::Event::Text("X".to_string())]);
        open.frame(vec![testing::key(egui::Key::Enter)]);
    }

    fn renames(open: &Open) -> bool {
        let (name, _) = open.document.piano.renaming(open.entity());
        name.is_some_and(|name| name.contains('X'))
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_resting_piano_held_back_takes_up_the_plan_held() {
        let dir = testing::Temp::new();
        let file = testing::on_disk(&dir, "Test Piano.npno", &piano_bytes());
        let mut open = Open::empty();
        open.id = testing::rest(&mut open.workspace, "Test Piano.npno", file);
        open.frame(Vec::new());
        let before = open.working();
        renamed_piano(&mut open);
        let after = open.working();

        open.holds(&before);
        open.frame(Vec::new());
        assert!(!renames(&open) && !open.document.pends(open.id, &open.workspace));
        assert!(!open.entity().is_unsaved());
        open.holds(&after);
        open.frame(Vec::new());
        assert!(renames(&open) && open.entity().is_unsaved());
    }

    /// An export or a send lays a plan out into the body, which is still the edit it was:
    /// a step recorded before the lay-out applies after it.
    #[test]
    fn a_piano_held_whole_holds_its_plan_back_across_a_lay_out() {
        for laid in [false, true] {
            let mut open = Open::file("Test Piano.npno", piano_bytes());
            open.frame(Vec::new());
            open.workspace.take_notes();
            let before = open.working();
            renamed_piano(&mut open);
            let after = open.working();
            let revert = false;
            let id = open.id;
            let note = crate::workspace::Note {
                id,
                before: before.clone(),
                revert,
            };
            assert_eq!(open.workspace.take_notes(), [note]);
            if laid {
                open.lay_out();
            }

            open.holds(&before);
            open.frame(Vec::new());
            assert!(!renames(&open) && !open.entity().is_unsaved());
            assert!(*open.entity().bytes == *piano_bytes());
            open.holds(&after);
            open.frame(Vec::new());
            assert!(renames(&open) && open.entity().is_unsaved());
            open.shows_its_body("after the redo");
        }
    }

    /// A landed save moves what a plan is over, so no step from before it applies. A
    /// refused one gives the plan back, and its steps with it.
    #[test]
    fn a_step_of_a_piano_held_whole_outlives_a_refused_save_and_no_landed_one() {
        for landed in [false, true] {
            let mut open = filed_piano();
            let before = open.working();
            renamed_piano(&mut open);
            let after = open.working();
            open.lay_out();
            open.workspace.mark_saved(open.id);
            assert!(open.working() == after, "until the save is answered");
            open.frame(Vec::new());
            assert!(open.working() == after, "until the save is answered");
            open.workspace.take_file_asks();
            open.workspace.send_save(open.id, true);
            match landed {
                true => open.workspace.save_landed(open.id),
                false => assert!(!open.workspace.unsave(open.id)),
            }
            open.frame(Vec::new());
            if landed {
                assert!(open.working() != after);
                open.refuses(before, "a plan over the body before the save");
                continue;
            }
            assert!(open.working() == after);
            open.holds(&before);
            open.frame(Vec::new());
            assert!(!renames(&open) && !open.entity().is_unsaved());
        }
    }

    #[test]
    fn a_piano_that_is_gone_is_looked_for_once() {
        let mut open = Open::file("Test Piano.npno", piano_bytes());
        open.frame(Vec::new());
        open.workspace.forget(open.id);
        open.settled(Vec::new());
        let searched = open.workspace.searched.get();

        open.settled(Vec::new());

        assert_eq!(open.workspace.searched.get(), searched);
    }

    /// A small deterministic walk, so a failing seed replays.
    struct Walk(u64);

    impl Walk {
        fn below(&mut self, sides: u64) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0 % sides
        }
    }

    impl Open {
        /// Lay the plan in hand out, as an act that carries the bytes would.
        fn lay_out(&mut self) {
            let ctx = self.ctx.clone();
            self.document.piano.start(&ctx, self.id, &self.workspace);
            let Open {
                document,
                workspace,
                log,
                ..
            } = self;
            if let Some(applied) = document.piano.awaited(&ctx, workspace, log) {
                document.put_back(applied, workspace, log);
            }
        }

        /// A save of what the library holds, laid out first, as the store makes it: the
        /// baseline moves, a frame runs, and the library answers whether it `landed`.
        /// Refused, the baseline the file holds comes back.
        fn save(&mut self, landed: bool) {
            self.lay_out();
            if !self.entity().is_unsaved() {
                return;
            }
            self.workspace.mark_saved(self.id);
            self.frame(Vec::new());
            self.workspace.take_file_asks();
            self.workspace.send_save(self.id, true);
            match landed {
                true => self.workspace.save_landed(self.id),
                false => assert!(!self.workspace.unsave(self.id), "no newer save waits"),
            }
        }

        /// Check the piano editor shows, its saved facts under its plan, what its body
        /// holds once that plan is laid out.
        fn shows_its_body(&mut self, said: &str) {
            self.lay_out();
            let saved = self.entity().saved.bytes();
            let shown = piano::rebuild(saved, self.document.piano.shown()).expect("it lays out");
            assert!(
                shown == *self.entity().bytes,
                "{said}: it shows other content than its body holds"
            );
        }
    }

    /// A library held whole, named by a path, so a save of it keeps what its file holds.
    fn filed_piano() -> Open {
        let mut open = Open::file("Test Piano.npno", piano_bytes());
        let path = crate::store::LibPath::parse("Test Piano.npno").unwrap();
        open.workspace.place(open.id, path);
        open.workspace.take_file_asks();
        open.frame(Vec::new());
        open
    }

    #[test]
    fn a_refused_save_of_a_piano_held_whole_gives_back_the_plan_it_folded() {
        let mut open = filed_piano();
        renamed_piano(&mut open);
        open.save(false);
        open.frame(Vec::new());
        assert!(renames(&open) && open.entity().is_unsaved());
        assert!(
            !open.document.pends(open.id, &open.workspace),
            "its body holds the plan already"
        );
        open.shows_its_body("after the refused save");
    }

    /// A save folds the plan into the baseline, and a refused one gives that plan back, so
    /// a plan edit made while the save is unanswered would be lost: it is refused, and
    /// says so.
    #[test]
    fn a_piano_held_whole_takes_no_plan_edit_while_its_save_is_unanswered() {
        let mut open = filed_piano();
        renamed_piano(&mut open);
        open.lay_out();
        open.workspace.mark_saved(open.id);
        open.frame(Vec::new());
        assert!(open.workspace.saves_asked(open.id));

        open.document
            .piano
            .redraft(piano::Plan::trimmed("B", 72, 0));
        let Open {
            document,
            workspace,
            log,
            id,
            ..
        } = &mut open;
        document.replan(*id, workspace, log);
        assert!(open.document.refusal().is_some(), "the edit is refused");
        assert!(
            !open.document.pends(open.id, &open.workspace),
            "and not taken"
        );

        open.workspace.take_file_asks();
        open.workspace.send_save(open.id, true);
        assert!(!open.workspace.unsave(open.id));
        open.frame(Vec::new());
        assert!(renames(&open));
        open.shows_its_body("after the refused save");
    }

    #[test]
    fn a_piano_held_whole_read_back_as_its_old_bytes_holds_no_plan() {
        let mut open = filed_piano();
        let old = open.entity().bytes.to_vec();
        renamed_piano(&mut open);
        open.save(true);
        open.workspace.adopt(open.id, old.clone(), &mut open.log);
        open.act(Vec::new());
        open.frame(Vec::new());
        assert!(*open.entity().bytes == *old);
        assert!(!renames(&open) && !open.entity().is_unsaved());
        open.shows_its_body("after the old bytes were read back");
    }

    /// The library reading a piano's file again and finding the bytes it was saved as,
    /// as a copy or a browser's move does, moves nothing the user holds: an unsaved plan,
    /// laid out or not, is still held and shown.
    #[test]
    fn a_piano_held_whole_keeps_its_plan_over_its_file_read_again() {
        for (laid, unsaved) in [(false, false), (false, true), (true, true)] {
            let mut open = filed_piano();
            let saved = open.entity().saved.bytes().to_vec();
            renamed_piano(&mut open);
            if laid {
                open.lay_out();
            }
            let said = format!("laid {laid}, read as unsaved {unsaved}");
            match unsaved {
                true => open.workspace.rebase(open.id, saved, &mut open.log),
                false => open.workspace.adopt(open.id, saved, &mut open.log),
            }
            open.act(Vec::new());
            open.frame(Vec::new());
            assert!(renames(&open) && open.entity().is_unsaved(), "{said}");
            open.shows_its_body(&said);
        }
    }

    /// An act waiting for a plan to be laid out is asked of that plan: a revert drops it,
    /// so it never runs on content nobody asked to carry.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_revert_drops_an_act_waiting_on_the_lay_out() {
        let mut open = Open::file("Test Piano.npno", piano_bytes());
        renamed_piano(&mut open);
        let (ctx, id) = (open.ctx.clone(), open.id);
        let export = crate::browser::Act::Export(id);
        assert_eq!(
            open.document.piano.hold(&ctx, export, &open.workspace),
            None
        );
        assert!(open.document.waits_for_lay_out(id));
        let ran = open.settled(vec![crate::browser::Act::Revert(id)]);
        assert_eq!(ran, [], "nothing waited runs");
        assert!(!open.document.waits_for_lay_out(id));
    }

    impl Open {
        /// Run `acts` through the document's frames until no lay-out is in flight, and
        /// return what was let through.
        fn settled(&mut self, mut acts: Vec<crate::browser::Act>) -> Vec<crate::browser::Act> {
            let ctx = self.ctx.clone();
            let mut ran = Vec::new();
            loop {
                let Open {
                    document,
                    workspace,
                    log,
                    ..
                } = self;
                ran.extend(document.settle(&ctx, std::mem::take(&mut acts), workspace, &[], log));
                if !self.document.piano.applying() {
                    return ran;
                }
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
    }

    /// Opening another library waits for a piano's plan to be laid out, but does not
    /// carry that piano: a revert of the plan leaves the switch to run.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_revert_leaves_a_library_switch_waiting_on_the_lay_out_to_run() {
        let mut open = filed_piano();
        renamed_piano(&mut open);
        let (ctx, id) = (open.ctx.clone(), open.id);
        let switch = || crate::browser::Act::OpenLibrary("/elsewhere".into());
        assert_eq!(
            open.document.piano.hold(&ctx, switch(), &open.workspace),
            None
        );
        assert!(open.document.waits_for_lay_out(id), "the switch waits");
        let ran = open.settled(vec![crate::browser::Act::Revert(id)]);
        assert_eq!(ran, [switch()], "the switch the user asked for runs");
    }

    #[test]
    fn a_piano_held_whole_shows_what_its_body_holds_across_saves() {
        let plans = [
            piano::Plan::default(),
            piano::Plan::trimmed("A", 60, 0),
            piano::Plan::trimmed("B", 72, 0),
            piano::Plan::trimmed("A", 72, 0),
        ];
        for seed in 1..=24 {
            let mut walk = Walk(seed);
            let mut open = filed_piano();
            for step in 0..16 {
                match walk.below(4) {
                    0 => {
                        let plan = plans[walk.below(plans.len() as u64) as usize].clone();
                        open.document.piano.redraft(plan);
                        let Open {
                            document,
                            workspace,
                            log,
                            id,
                            ..
                        } = &mut open;
                        document.replan(*id, workspace, log);
                    }
                    1 => open.lay_out(),
                    2 => open.save(true),
                    _ => open.save(false),
                }
                open.frame(Vec::new());
                open.shows_its_body(&format!("seed {seed} step {step}"));
            }
        }
    }

    /// A revert drops the edit from the editor and the bytes alike, and notes, once,
    /// what the document held before it.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_revert_notes_what_the_document_held() {
        let dir = testing::Temp::new();
        let mut open = resting_sample(&dir, &[("name", "Vibes")]);
        let edited = open.working();
        open.workspace.take_notes();
        let ctx = open.ctx.clone();
        let id = open.id;
        let Open {
            document,
            workspace,
            log,
            ..
        } = &mut open;
        let acts = vec![crate::browser::Act::Revert(id)];
        assert_eq!(document.settle(&ctx, acts, workspace, &[], log), []);
        let noted = workspace.take_notes();
        assert!(
            matches!(noted.as_slice(), [note] if note.before == edited && note.revert),
            "{noted:?}"
        );
        assert!(!open.document.pends(id, &open.workspace) && !open.entity().is_unsaved());
        open.frame(Vec::new());
        assert_eq!(
            open.document.instrument_name(id, &open.workspace),
            "Marimba"
        );
        assert_eq!(open.state().name, "Marimba");
    }

    #[test]
    fn a_revert_of_a_piano_held_whole_drops_its_plan() {
        let mut open = Open::file("Test Piano.npno", piano_bytes());
        renamed_piano(&mut open);
        let Open {
            document,
            workspace,
            log,
            id,
            ..
        } = &mut open;
        document.revert(*id, workspace, log);
        open.frame(Vec::new());
        assert!(!renames(&open) && !open.document.pends(open.id, &open.workspace));
        assert!(!open.entity().is_unsaved());
        open.shows_its_body("after the revert");
    }

    /// Keep both moves the edit to a copy: the document shows the edit until the copy has
    /// landed, and then the asset's file as it is, with nothing noted for an undo.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn keep_both_shows_the_edit_until_its_copy_lands_and_then_the_file() {
        let dir = testing::Temp::new();
        let mut open = resting_sample(&dir, &[("name", "Vibes")]);
        open.workspace.take_notes();
        open.act(vec![crate::browser::Act::KeepBoth(open.id)]);
        assert_eq!(open.workspace.arrivals().count(), 1, "a copy is on its way");
        open.frame(Vec::new());
        assert!(open.entity().is_unsaved(), "the copy has not landed");
        assert_eq!(open.state().name, "Vibes");

        open.copy_lands();
        assert_eq!(open.workspace.take_notes(), []);
        open.frame(Vec::new());
        assert!(open.workspace.edit(open.id).is_none());
        assert!(!open.document.pends(open.id, &open.workspace) && !open.entity().is_unsaved());
        assert_eq!(open.state().name, "Marimba");
    }

    /// A copy of a piano library held whole waits for its plan to be laid out, so the
    /// copy holds the edit the asset lets go of.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn keep_both_of_a_piano_held_whole_copies_its_plan() {
        let mut open = Open::file("Test Piano.npno", piano_bytes());
        renamed_piano(&mut open);
        let ctx = open.ctx.clone();
        let mut acts = vec![crate::browser::Act::KeepBoth(open.id)];
        let released = loop {
            let Open {
                document,
                workspace,
                log,
                ..
            } = &mut open;
            let out = document.settle(&ctx, std::mem::take(&mut acts), workspace, &[], log);
            if !out.is_empty() {
                break out;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        let Open {
            workspace,
            device,
            queue,
            builds,
            log,
            ..
        } = &mut open;
        crate::browser::apply(
            &mut crate::browser::Browser::default(),
            &mut crate::shell::Shell::default(),
            released,
            workspace,
            device,
            &mut crate::tabs::Tabs::default(),
            queue,
            builds,
            log,
        );
        let copy = open
            .workspace
            .listed()
            .find(|entity| entity.id != open.id)
            .expect("the copy");
        let named = piano::snapshot(copy.entity.as_deref().unwrap())
            .unwrap()
            .unwrap();
        assert!(named.name.contains('X'), "{}", named.name);
        open.copy_lands();
        open.frame(Vec::new());
        assert!(!renames(&open) && !open.entity().is_unsaved());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_resting_sample_renamed_back_while_its_save_is_in_flight_keeps_the_last_name() {
        use crate::browser::Act;

        let bytes = sample_bytes();
        let dir = testing::Temp::new();
        let file = testing::on_disk(&dir, "Marimba.nsmp", &bytes);
        let mut open = Open::empty();
        let id = testing::rest(&mut open.workspace, "Marimba.nsmp", file.clone());
        open.id = id;
        open.twice();

        open.rename_sample("Vibes");
        let ctx = open.ctx.clone();
        let Open {
            document,
            workspace,
            log,
            ..
        } = &mut open;
        let ran = document.settle(&ctx, vec![Act::SaveDoc(id)], workspace, &[], log);
        assert_eq!(ran, [], "the save waits for the file");
        let (from, edit) = workspace.send_edit(id).expect("the store sends it");

        open.rename_sample("Marimba");
        let during = open.document.instrument_name(id, &open.workspace);
        assert_eq!(during, "Marimba", "the box keeps the name typed");

        let (out, _) = testing::streamed(&edit.pieces(&from).unwrap(), &bytes);
        std::fs::write(dir.at("Saved.nsmp"), out.unwrap()).unwrap();
        let saved = testing::on_disk(&dir, "Saved.nsmp", &dir.read("Saved.nsmp"));
        open.workspace.edit_saved(id, saved);
        open.twice();

        let after = open.document.instrument_name(id, &open.workspace);
        assert_eq!(after, "Marimba", "the name typed during the save stands");
        assert!(
            open.entity().is_unsaved(),
            "as an edit of the file the save wrote"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_sync_asked_during_the_save_of_an_edit_back_runs_once_that_edit_is_saved() {
        use crate::bring::Rows;
        use crate::browser::Act;
        use crate::device::DeviceCmd;

        let bytes = sample_bytes();
        let dir = testing::Temp::new();
        let file = testing::on_disk(&dir, "Marimba.nsmp", &bytes);
        let mut open = Open::empty();
        let id = testing::rest(&mut open.workspace, "Marimba.nsmp", file.clone());
        open.id = id;
        open.workspace.settle_files(&mut open.log);
        open.twice();
        let (class, at) = (ObjectClass::Sample, Location::from_user(1, 1));
        open.device.pretend_scanned(class, 1, &[""]);
        open.act(vec![Act::Send { id, class, at }]);

        open.rename_sample("Vibes");
        open.act(vec![Act::SaveDoc(id)]);
        let (from, edit) = open.workspace.send_edit(id).expect("the store sends it");
        open.rename_sample("Marimba");

        let sent = |open: &Open| {
            let mut queued = open.device.queued().into_iter();
            queued.any(|cmd| matches!(cmd, DeviceCmd::SendAll { .. }))
        };
        open.act(vec![Act::Sync(None)]);
        while let Some(class) = open.device.state.scan.take() {
            open.device.state.scan.finished(class);
        }
        let sync = Rows::of(&open.device.state, &open.workspace, &open.queue);
        crate::bring::accept(&mut open.device, &sync, &open.workspace);
        open.act(vec![Act::SyncAll]);
        let (_, status) = open.log.status();
        assert!(
            !sent(&open) && !status.starts_with("Nothing was synced"),
            "the Sync waits for the save in flight: {status}"
        );

        let (out, _) = testing::streamed(&edit.pieces(&from).unwrap(), &bytes);
        std::fs::write(dir.at("Saved.nsmp"), out.unwrap()).unwrap();
        let saved = testing::on_disk(&dir, "Saved.nsmp", &dir.read("Saved.nsmp"));
        open.workspace.edit_saved(id, saved);
        open.act(Vec::new());
        assert!(!sent(&open), "the edit back is not saved yet");

        let (from, edit) = open.workspace.send_edit(id).expect("the edit back is sent");
        let vibes = dir.read("Saved.nsmp");
        let (out, _) = testing::streamed(&edit.pieces(&from).unwrap(), &vibes);
        std::fs::write(dir.at("Again.nsmp"), out.unwrap()).unwrap();
        let again = testing::on_disk(&dir, "Again.nsmp", &dir.read("Again.nsmp"));
        open.workspace.edit_saved(id, again);
        open.workspace.settle_files(&mut open.log);
        open.act(Vec::new());

        assert!(sent(&open), "the Sync runs once the edit back is saved");
        assert!(dir.read("Again.nsmp") == bytes, "and the file is as it was");
    }

    /// A resting `Marimba` renamed `Vibes` and saved, `during` typed while the save is
    /// out, Save pressed then where `save`, and the save landing.
    #[cfg(not(target_arch = "wasm32"))]
    fn renamed_during_a_save(during: &[&str], save: bool) -> (testing::Temp, Open) {
        use crate::browser::Act;

        let dir = testing::Temp::new();
        let file = testing::on_disk(&dir, "Marimba.nsmp", &sample_bytes());
        let mut open = Open::empty();
        let id = testing::rest(&mut open.workspace, "Marimba.nsmp", file);
        open.id = id;
        open.twice();
        open.rename_sample("Vibes");
        open.act(vec![Act::SaveDoc(id)]);
        let (from, edit) = open.workspace.send_edit(id).expect("the store sends it");
        for name in during {
            open.rename_sample(name);
        }
        open.act(save.then_some(Act::SaveDoc(id)).into_iter().collect());
        let (out, _) = testing::streamed(&edit.pieces(&from).unwrap(), &sample_bytes());
        std::fs::write(dir.at("Saved.nsmp"), out.unwrap()).unwrap();
        let saved = testing::on_disk(&dir, "Saved.nsmp", &dir.read("Saved.nsmp"));
        open.workspace.edit_saved(id, saved);
        open.act(Vec::new());
        open.twice();
        (dir, open)
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn the_last_name_typed_during_a_save_stands_once_it_lands() {
        let cases: [(&[&str], &str, bool); 4] = [
            (&["Marimba", "Vibes", "Marimba"], "Marimba", true),
            (&["Marimba", "Bells"], "Bells", true),
            (&["Marimba", "Vibes"], "Vibes", false),
            (&["Bells", "Marimba"], "Marimba", true),
        ];
        for (during, name, unsaved) in cases {
            let (_dir, open) = renamed_during_a_save(during, false);
            let shown = open.document.instrument_name(open.id, &open.workspace);
            let now = open.entity().is_unsaved();
            assert_eq!(
                (shown.as_str(), now),
                (name, unsaved),
                "typed {during:?} during the save: shows {shown:?}, unsaved {now}"
            );
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_save_asked_during_a_save_saves_the_edit_made_since_once_the_first_lands() {
        for back in ["Marimba", "Bells"] {
            let (dir, mut open) = renamed_during_a_save(&[back], true);
            let id = open.id;
            let vibes = dir.read("Saved.nsmp");
            let asked = open.workspace.edits_to_save();
            assert_eq!(asked, [id], "the save asked of {back:?} goes to the store");
            let (from, edit) = open.workspace.send_edit(id).unwrap();
            let (out, _) = testing::streamed(&edit.pieces(&from).unwrap(), &vibes);
            std::fs::write(dir.at("Again.nsmp"), out.unwrap()).unwrap();
            let again = testing::on_disk(&dir, "Again.nsmp", &dir.read("Again.nsmp"));
            open.workspace.edit_saved(id, again);
            open.act(Vec::new());
            open.twice();

            let shown = open.document.instrument_name(id, &open.workspace);
            assert_eq!(shown, back);
            assert!(!open.entity().is_unsaved(), "{back:?} is saved");
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_resting_sample_renamed_back_then_edited_again_while_its_save_is_in_flight_keeps_both() {
        use crate::browser::Act;

        let bytes = sample_bytes();
        let dir = testing::Temp::new();
        let file = testing::on_disk(&dir, "Marimba.nsmp", &bytes);
        let mut open = Open::empty();
        let id = testing::rest(&mut open.workspace, "Marimba.nsmp", file);
        open.id = id;
        open.twice();

        open.rename_sample("Vibes");
        open.act(vec![Act::SaveDoc(id)]);
        let (from, edit) = open.workspace.send_edit(id).expect("the store sends it");
        open.rename_sample("Marimba");
        let sets = vec![("zone1.top_note".to_string(), "C6".to_string())];
        let (document, workspace) = (&mut open.document, &mut open.workspace);
        document.apply(id, sets, workspace, &mut open.log).unwrap();
        open.twice();

        let (out, _) = testing::streamed(&edit.pieces(&from).unwrap(), &bytes);
        std::fs::write(dir.at("Saved.nsmp"), out.unwrap()).unwrap();
        let saved = testing::on_disk(&dir, "Saved.nsmp", &dir.read("Saved.nsmp"));
        open.workspace.edit_saved(id, saved);
        open.act(Vec::new());
        open.twice();

        let sets = match open.workspace.edit(id) {
            Some(Edit::Sample(sets)) => sets.clone(),
            other => panic!("an edit is held: {other:?}"),
        };
        let last = |path: &str| {
            let set = sets.iter().rev().find(|(at, _)| at == path);
            set.map(|(_, value)| value.as_str())
        };
        assert_eq!(
            (last("name"), last("zone1.top_note")),
            (Some("Marimba"), Some("C6")),
            "the name typed back and the note set after it are both held: {sets:?}"
        );
        assert!(open.entity().is_unsaved());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_edit_made_again_replaces_one_that_no_longer_applies_to_its_file() {
        let zoned = testing::zoned_sample(drawbar_format::formats::nsmp::codec::Layout::V2, 92);
        let dir = testing::Temp::new();
        let file = testing::on_disk(&dir, "Zoned.nsmp", &zoned);
        let mut open = Open::empty();
        let id = testing::rest(&mut open.workspace, "Zoned.nsmp", file);
        open.id = id;
        open.twice();
        let sets = vec![("zone3.root_key".to_string(), "C5".to_string())];
        let (document, workspace) = (&mut open.document, &mut open.workspace);
        document.apply(id, sets, workspace, &mut open.log).unwrap();
        open.twice();

        let theirs = testing::on_disk(&dir, "Theirs.nsmp", &sample_bytes());
        open.workspace.rebase_file(id, theirs);
        open.twice();
        assert!(
            open.workspace.unapplied(id).is_some(),
            "their file has one zone"
        );

        open.rename_sample("Vibes");

        let renamed = Edit::Sample(vec![("name".to_string(), "Vibes".to_string())]);
        assert_eq!(open.workspace.edit(id), Some(&renamed));
        assert_eq!(open.workspace.unapplied(id), None);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_edit_made_while_a_save_is_out_over_a_file_changed_outside_is_taken() {
        use crate::browser::Act;

        let zoned = testing::zoned_sample(drawbar_format::formats::nsmp::codec::Layout::V2, 92);
        let dir = testing::Temp::new();
        let file = testing::on_disk(&dir, "Zoned.nsmp", &zoned);
        let mut open = Open::empty();
        let id = testing::rest(&mut open.workspace, "Zoned.nsmp", file);
        open.id = id;
        open.twice();
        let sets = vec![("zone3.root_key".to_string(), "C5".to_string())];
        let (document, workspace) = (&mut open.document, &mut open.workspace);
        document.apply(id, sets, workspace, &mut open.log).unwrap();
        open.act(vec![Act::SaveDoc(id)]);
        open.workspace.send_edit(id).expect("the store sends it");

        let theirs = testing::on_disk(&dir, "Theirs.nsmp", &sample_bytes());
        open.workspace.rebase_file(id, theirs);
        open.twice();
        open.rename_sample("Vibes");

        let renamed = Edit::Sample(vec![("name".to_string(), "Vibes".to_string())]);
        assert_eq!(
            open.workspace.edit(id),
            Some(&renamed),
            "their file has one zone, so the rename alone is the edit"
        );
    }
}
