//! The piano-library document. An edit decides which strokes go on the instrument: it is
//! a plan over the bytes the asset was last saved as, and the working bytes are what that
//! plan makes of them.
//!
//! ⚠️ An edit never makes those bytes, and nothing decodes to draw a frame. [`planned`]
//! applies a plan over the borrowed baseline, the facts the sections read are read from
//! it once, and a stroke's audio is decoded only when asked for. [`materialize`], the only
//! whole-body copy, runs off the frame when the library is saved, sent, or exported.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::RangeInclusive;

use eframe::egui;
use nord_format::formats::ne5::velocity;
use nord_format::formats::npno::encode::{Kind, ALL_KEYS_DAMPED};
use nord_format::formats::npno::{self, Bank, FINE_TUNE_CENTS_PER_UNIT};
use nord_format::note;
use nord_format::Entity;
use nord_usb::ObjectClass;
use serde::{Deserialize, Serialize};

use super::capability::{self, Fact, Offset, Stands, State as Cap};
use super::controls::{self, Sets};
use super::keys::{self, Audition, Scale, SizeCell, Span, Struck};
use super::{sample, table};
use super::{Click, Extras, Ink, Loud, SizeLine, StateLine, Tone};
use crate::app;
use crate::audio::Finger;
use crate::browser::Act;
use crate::device::DeviceState;
use crate::icon::{icon, painted, Glyph};
use crate::led;
use crate::log::Log;
use crate::midi;
use crate::ondisk::{self, OnDisk};
use crate::panel::cut;
use crate::rewrite::Rewrite;
use crate::room;
use crate::strings;
use crate::work;
use crate::workspace::{Bytes, LocalEntity, Workspace};

fn piano(entity: &Entity) -> Option<&npno::Piano> {
    match entity {
        Entity::Piano(piano) => Some(piano),
        _ => None,
    }
}

/// The two halves of the name field, split on its separator.
#[derive(Clone, PartialEq, Eq)]
pub struct Snapshot {
    pub name: String,
    /// The text after the `#`, whose last word the instrument shows as the library's
    /// size. Empty where the field carries none.
    pub variant: String,
}

pub fn snapshot(entity: &Entity) -> Option<Result<Snapshot, String>> {
    Some(read(piano(entity)?))
}

/// [`snapshot`] of an asset, decoded or resting in its file.
pub fn named(entity: &LocalEntity) -> Option<Result<Snapshot, String>> {
    if let Some(ondisk::Index::Piano(index)) = entity.indexed() {
        let (name, variant) = index.library().name();
        return Some(Ok(Snapshot { name, variant }));
    }
    snapshot(entity.entity.as_deref()?)
}

/// Whether an asset is a piano library this document reads, decoded or resting in its
/// file.
pub fn is_piano(entity: &LocalEntity) -> bool {
    entity.entity.as_deref().and_then(piano).is_some()
        || matches!(entity.indexed(), Some(ondisk::Index::Piano(_)))
}

/// Whether an asset is a piano library held whole, whose plan only this editor holds.
pub fn held_whole(entity: &LocalEntity) -> bool {
    entity.rests().is_none() && is_piano(entity)
}

fn read(piano: &npno::Piano) -> Result<Snapshot, String> {
    let (name, variant) = piano.name().map_err(|e| e.to_string())?;
    Ok(Snapshot { name, variant })
}

/// The stretch of keyboard the map draws: a full piano, A0 to C8.
const SPAN: Span = Span { low: 21, high: 108 };

/// What a plan edits.
///
/// ⚠️ A baseline resting in its file is marked by the indexing of the file, which a rescan
/// replaces whenever the file changed, and not by a checksum, which is known only once
/// the file is checked: a mark that moved when the check answered would discard the plan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mark {
    /// Against no baseline: the plan a working copy holds.
    #[default]
    Unmarked,
    /// Bytes held whole, by the [`LocalEntity::stamp`] of the body the plan was begun on.
    Held(u64),
    /// A file left on disk, by its [`crate::ondisk::OnDisk::serial`].
    Resting(u64),
}

/// Where a document's strokes are read from: bytes held whole, or a file left on disk and
/// read by range through its index.
#[derive(Clone, Copy)]
enum Source<'a> {
    Held(&'a [u8]),
    File(&'a OnDisk, &'a npno::Index),
}

impl<'a> Source<'a> {
    /// The bytes the asset holds now.
    fn of(entity: &'a LocalEntity) -> Source<'a> {
        Source::from(entity.rests().map(|file| &**file), &entity.bytes)
    }

    fn from(file: Option<&'a OnDisk>, bytes: &'a [u8]) -> Source<'a> {
        match file.map(|file| (file, &file.index)) {
            Some((file, ondisk::Index::Piano(index))) => Source::File(file, index),
            _ => Source::Held(bytes),
        }
    }

    /// Run `f` over the stroke directory. Held bytes carry each stroke's audio; a file's
    /// index carries none, and [`Source::decode`] reads it.
    fn with<T>(&self, f: impl FnOnce(&npno::Library<'_>) -> T) -> Result<T, String> {
        match self {
            Source::Held(bytes) => Ok(f(&npno::Library::borrow(bytes).map_err(|e| e.to_string())?)),
            Source::File(_, index) => Ok(f(index.library())),
        }
    }

    /// Decode the `at`-th stroke of the directory, reading only its own range of a file.
    fn decode(&self, at: usize) -> Result<Played, Unheard> {
        let error = |e: nord_format::error::Error| Unheard::Refused(e.to_string());
        let (audio, channels) = match self {
            Source::Held(bytes) => {
                let library = npno::Library::borrow(bytes).map_err(error)?;
                let stroke = library.strokes().get(at).ok_or_else(Unheard::none)?;
                (
                    npno::codec::decode(stroke, library.channels()),
                    library.channels(),
                )
            }
            Source::File(file, index) => {
                let range = index.audio_ranges().get(at).ok_or_else(Unheard::none)?;
                let read = file.read(range.clone()).map_err(Unheard::of)?;
                let stroke = index.stroke(at, &read).map_err(error)?;
                let channels = index.library().channels();
                (npno::codec::decode(&stroke, channels), channels)
            }
        };
        audio.map_err(error).map(|audio| Played {
            samples: audio.interleaved(),
            channels,
        })
    }
}

/// Why a stroke gave no audio.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Unheard {
    /// Its range is still being read from the file. A repaint follows once it lands, and
    /// asking again then decodes it.
    Reading,
    Refused(String),
}

impl std::fmt::Display for Unheard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unheard::Reading => f.write_str("its audio is still being read from the file"),
            Unheard::Refused(why) => f.write_str(why),
        }
    }
}

impl Unheard {
    fn none() -> Unheard {
        Unheard::Refused("no such stroke".to_string())
    }

    fn of(e: std::io::Error) -> Unheard {
        match e.kind() {
            std::io::ErrorKind::WouldBlock => Unheard::Reading,
            _ => Unheard::Refused(e.to_string()),
        }
    }
}

/// Every edit a piano document holds, against the baseline it is an edit of. A working
/// copy keeps it without its baseline, which a new session marks afresh.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    #[serde(skip)]
    against: Mark,
    /// Banks dropped whole. [`Bank::Attack`] is never one: a library with no attack
    /// strokes answers no key at all.
    #[serde(with = "codes::banks")]
    banks: BTreeSet<Bank>,
    /// Layer values dropped on every root.
    layers: BTreeSet<u8>,
    /// The exceptions one root makes to those switches, by `(root note, layer value)`.
    roots: BTreeMap<(u8, u8), bool>,
    /// The keys the library is cut to, where it is cut.
    range: Option<RangeInclusive<u8>>,
    name: Option<String>,
    variant: Option<String>,
    /// Retuned keys, in the file's own units (see [`FINE_TUNE_CENTS_PER_UNIT`]).
    fine_tune: BTreeMap<u8, i8>,
    /// A gain over the whole library, in signed tenths of a decibel.
    gain: Option<i8>,
    /// The highest key damped at note-off; [`ALL_KEYS_DAMPED`] leaves none ringing.
    damper_top: Option<u8>,
    /// The kind of instrument the library files itself under.
    #[serde(with = "codes::kind")]
    kind: Option<Kind>,
    /// The signed trim a stroke is attenuated by, in the file's units, keyed by `(root,
    /// bank code, layer value)` because a drop moves the stroke's index in the directory.
    trims: BTreeMap<(u8, u8, u8), i16>,
    /// The root a re-routed key plays, `None` where it plays nothing.
    key_roots: BTreeMap<u8, Option<u8>>,
}

/// A plan's banks and kind as a working copy writes them: by the codes the file stores.
mod codes {
    use serde::de::Error as _;
    use serde::{Deserialize, Deserializer, Serializer};

    pub mod banks {
        use super::*;
        use nord_format::formats::npno::Bank;
        use std::collections::BTreeSet;

        pub fn serialize<S: Serializer>(banks: &BTreeSet<Bank>, to: S) -> Result<S::Ok, S::Error> {
            to.collect_seq(banks.iter().map(|bank| bank.code()))
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<BTreeSet<Bank>, D::Error> {
            let codes = BTreeSet::<u8>::deserialize(from)?;
            let bank = |code: u8| {
                Bank::from_code(code).ok_or_else(|| D::Error::custom(format!("no bank {code}")))
            };
            codes.into_iter().map(bank).collect()
        }
    }

    pub mod kind {
        use super::*;
        use nord_format::formats::npno::encode::Kind;

        pub fn serialize<S: Serializer>(kind: &Option<Kind>, to: S) -> Result<S::Ok, S::Error> {
            match kind {
                Some(kind) => to.serialize_some(&kind.code()),
                None => to.serialize_none(),
            }
        }

        pub fn deserialize<'de, D: Deserializer<'de>>(from: D) -> Result<Option<Kind>, D::Error> {
            let Some(code) = Option::<u8>::deserialize(from)? else {
                return Ok(None);
            };
            match Kind::from_code(code) {
                Some(kind) => Ok(Some(kind)),
                None => Err(D::Error::custom(format!("no kind {code}"))),
            }
        }
    }
}

#[cfg(test)]
impl Plan {
    /// A plan renaming the library and dropping the strokes of one root on one layer.
    pub fn trimmed(name: &str, root: u8, layer: u8) -> Plan {
        Plan {
            name: Some(name.to_string()),
            roots: [((root, layer), false)].into(),
            ..Plan::default()
        }
    }
}

impl Plan {
    /// Whether it edits nothing. The baseline it is measured against is not an edit.
    ///
    /// ⚠️ Every other field's default must be "no edit".
    pub fn is_empty(&self) -> bool {
        *self
            == Plan {
                against: self.against,
                ..Plan::default()
            }
    }

    /// The edit alone, as the workspace holds it: an edit's working copy names its
    /// baseline, so the plan in it names none.
    pub fn unmarked(&self) -> Plan {
        Plan {
            against: Mark::default(),
            ..self.clone()
        }
    }

    /// About how many bytes it holds.
    pub fn size(&self) -> usize {
        fn entries<T>(len: usize) -> usize {
            len * std::mem::size_of::<T>()
        }
        let names = [&self.name, &self.variant].into_iter().flatten();
        std::mem::size_of::<Plan>()
            + names.map(String::len).sum::<usize>()
            + entries::<Bank>(self.banks.len())
            + entries::<u8>(self.layers.len())
            + entries::<((u8, u8), bool)>(self.roots.len())
            + entries::<(u8, i8)>(self.fine_tune.len())
            + entries::<((u8, u8, u8), i16)>(self.trims.len())
            + entries::<(u8, Option<u8>)>(self.key_roots.len())
    }

    /// Whether one root keeps one layer: its own exception, or what the switch says.
    fn keeps_layer(&self, root: u8, layer: u8) -> bool {
        match self.roots.get(&(root, layer)) {
            Some(kept) => *kept,
            None => !self.layers.contains(&layer),
        }
    }

    /// A bank code the format does not name is kept: no row of the trim section
    /// selects it, so nothing can have asked for it to go.
    fn keeps_bank(&self, bank: Option<Bank>) -> bool {
        bank.is_none_or(|bank| !self.banks.contains(&bank))
    }

    /// The keys the plan routes to the root at `index`, in no order: the ones the
    /// baseline sends it that no re-route has taken, and the ones a re-route has given
    /// it.
    fn routed<'a>(&'a self, facts: &'a Facts, index: usize) -> impl Iterator<Item = u8> + 'a {
        let note = facts.roots[index].note;
        facts.roots[index]
            .keys
            .iter()
            .copied()
            .filter(|key| !self.key_roots.contains_key(key))
            .chain(
                self.key_roots
                    .iter()
                    .filter(move |(_, root)| **root == Some(note))
                    .map(|(key, _)| *key),
            )
    }

    /// The keys the plan routes to the root at `index`, ascending.
    fn keys_of(&self, facts: &Facts, index: usize) -> Vec<u8> {
        let mut keys: Vec<u8> = self.routed(facts, index).collect();
        keys.sort_unstable();
        keys
    }

    /// The root the plan's map sends `key` to.
    fn answers(&self, facts: &Facts, key: u8) -> Option<usize> {
        match self.key_roots.get(&key) {
            Some(root) => root.and_then(|note| facts.index_of(note)),
            None => facts.answers(key),
        }
    }

    /// Whether a range cut still leaves this root a key to answer. A root keeping one
    /// key keeps every stroke it has.
    fn in_range(&self, facts: &Facts, index: usize) -> bool {
        match &self.range {
            None => true,
            Some(range) => self.routed(facts, index).any(|key| range.contains(&key)),
        }
    }

    fn keeps(&self, facts: &Facts, cell: &Cell) -> bool {
        let root = &facts.roots[cell.root];
        self.in_range(facts, cell.root)
            && self.keeps_bank(cell.bank)
            && self.keeps_layer(root.note, cell.layer)
    }

    /// Route `key` to a root or to nothing. An entry that matches the baseline is
    /// dropped, so an empty plan stays empty.
    fn route(&mut self, facts: &Facts, key: u8, root: Option<usize>) {
        let note = root.map(|index| facts.roots[index].note);
        match facts.answers(key).map(|index| facts.roots[index].note) == note {
            true => self.key_roots.remove(&key),
            false => self.key_roots.insert(key, note),
        };
    }

    /// Throw one layer's switch for every root.
    ///
    /// ⚠️ It clears that layer's per-root exceptions. A master switch that kept them
    /// would not do what it shows.
    fn switch_layer(&mut self, layer: u8, keep: bool) {
        self.roots.retain(|(_, held), _| *held != layer);
        match keep {
            true => self.layers.remove(&layer),
            false => self.layers.insert(layer),
        };
    }

    /// Record one root's exception to a layer's switch.
    ///
    /// ⚠️ An exception that agrees with the switch is dropped, not recorded: a plan
    /// holding one reads as an edit, and every save and send would lay the library out
    /// again to make the bytes it already holds.
    fn except(&mut self, root: u8, layer: u8, keep: bool) {
        match keep == !self.layers.contains(&layer) {
            true => self.roots.remove(&(root, layer)),
            false => self.roots.insert((root, layer), keep),
        };
    }

    fn switch_bank(&mut self, bank: Bank, keep: bool) {
        match keep {
            true => self.banks.remove(&bank),
            false => self.banks.insert(bank),
        };
    }

    /// The fine tune of `key` under the plan, in file units.
    fn tune(&self, facts: &Facts, key: u8) -> i8 {
        match self.fine_tune.get(&key) {
            Some(units) => *units,
            None => facts.tune(key),
        }
    }
}

/// The library a plan makes of the baseline, with nothing copied: every stroke's audio
/// is still borrowed from `saved`.
///
/// This is where a plan is checked, against the format's own refusals and the one this
/// editor adds, so throwing a switch costs one walk of the stroke directory. It starts
/// from the baseline every time, so turning a switch back on restores its strokes.
pub fn planned<'a>(saved: &'a [u8], plan: &Plan) -> Result<npno::Library<'a>, String> {
    replanned(
        npno::Library::borrow(saved).map_err(|e| e.to_string())?,
        plan,
    )
}

/// The rewrite that saves `plan` into the library `index` read, laid out from the index,
/// which reads no audio: `None` where it leaves the library as the index read it, as
/// over a file that already holds the plan. The plan is checked as [`State::check`]
/// checks it.
pub fn rewrite_over(index: &npno::Index, plan: &Plan) -> Result<Option<Rewrite>, String> {
    let library = replanned(index.library().clone(), plan)?;
    Ok((library != *index.library()).then_some(Rewrite::Piano(library)))
}

/// [`planned`] over a library already read.
fn replanned<'a>(mut library: npno::Library<'a>, plan: &Plan) -> Result<npno::Library<'a>, String> {
    if let Some(name) = &plan.name {
        library.set_name(name).map_err(|e| e.to_string())?;
    }
    if let Some(variant) = &plan.variant {
        library.set_variant(variant).map_err(|e| e.to_string())?;
    }
    for (key, units) in &plan.fine_tune {
        library
            .set_fine_tune(*key, *units)
            .map_err(|e| e.to_string())?;
    }
    if let Some(tenths) = plan.gain {
        library.set_gain(tenths);
    }
    if let Some(key) = plan.damper_top {
        library.set_damper_top(key).map_err(|e| e.to_string())?;
    }
    if let Some(kind) = plan.kind {
        library.set_kind(kind);
    }
    // Before anything is dropped, so that a route to a root the directory no longer
    // records is refused by the format rather than accepted against a shorter list.
    for (key, root) in &plan.key_roots {
        library
            .set_key_root(*key, *root)
            .map_err(|e| e.to_string())?;
    }
    if let Some(range) = &plan.range {
        library
            .cut_range(range.clone())
            .map_err(|e| e.to_string())?;
    }
    for bank in &plan.banks {
        library.drop_bank(*bank);
    }
    // One predicate over both: an exception keeps a layer its switch dropped.
    if !plan.layers.is_empty() || !plan.roots.is_empty() {
        library.retain_strokes(|stroke| plan.keeps_layer(stroke.root, stroke.layer()));
    }
    if library.strokes().is_empty() {
        return Err("that would leave the library with no strokes at all".to_string());
    }
    // After the drops: a trim names the stroke it belongs to, and the index that stroke
    // sits at moves as strokes before it go. A trim on a stroke that has gone has no
    // record left to write.
    for ((root, bank, layer), units) in &plan.trims {
        let at = library.strokes().iter().position(|stroke| {
            (stroke.root, stroke.bank_code(), stroke.layer()) == (*root, *bank, *layer)
        });
        if let Some(at) = at {
            library.set_trim(at, *units).map_err(|e| e.to_string())?;
        }
    }
    Ok(library)
}

/// The bytes a planned library is written as: the directory and every audio offset
/// re-laid, the container's checksum recomputed.
///
/// ⚠️ The whole body is copied here, and a vendor library is hundreds of megabytes. It
/// is the only slow step, and [`State::start`] keeps it off the frame.
pub fn materialize(library: &npno::Library<'_>) -> Result<Vec<u8>, String> {
    let edited = library.to_piano().map_err(|e| e.to_string())?;
    nord_format::to_bytes(&Entity::Piano(edited)).map_err(|e| e.to_string())
}

/// The bytes a plan makes of the baseline: [`planned`] and then [`materialize`], which
/// the app itself keeps apart so that it checks a plan without laying one out.
#[cfg(test)]
pub fn rebuild(saved: &[u8], plan: &Plan) -> Result<Vec<u8>, String> {
    materialize(&planned(saved, plan)?)
}

/// One root note: the recording, and the keys the map sends to it.
struct Root {
    note: u8,
    keys: Vec<u8>,
}

/// Ascending `keys` as the contiguous runs they form.
///
/// A root's keys form one run.
/// Inferred from specimens; not confirmed on hardware.
///
/// The key map can hold anything, so a root whose keys are not contiguous gets one cell
/// per run, not one cell spanning the keys between them.
fn runs(keys: &[u8]) -> Vec<(u8, u8)> {
    let mut out: Vec<(u8, u8)> = Vec::new();
    for key in keys {
        match out.last_mut() {
            Some((_, top)) if *top + 1 == *key => *top = *key,
            _ => out.push((*key, *key)),
        }
    }
    out
}

/// The audio of one root's layer in one bank. Every stroke belongs to one cell.
struct Cell {
    root: usize,
    layer: u8,
    /// `None` for a bank code the format does not name.
    bank: Option<Bank>,
    bytes: u64,
}

/// One stroke as the open root's row lists it.
struct Strike {
    root: usize,
    /// The record's bank byte. A trim is keyed by the byte because [`Bank`] cannot hold
    /// a code the format does not name.
    bank: u8,
    layer: u8,
    /// The threshold at `+0x74`, which a 6.x key selects the stroke by.
    threshold: u8,
    /// The signed `+0x34` attenuation; [`trim_unit`] says what a unit is.
    trim: i16,
    /// What the applied-decay ladder at `+0x36` states, in decibels a second; `None`
    /// where every entry of it applies nothing.
    decay: Option<f32>,
}

/// What the applied-decay ladder fades the stroke by on its own root, in decibels a
/// second: entry 1, the one the root plays, below [`npno::LADDER_UNITY`] in units of
/// [`npno::DECAY_PER_UNIT`].
///
/// `None` where every entry is [`npno::LADDER_UNITY`], which applies nothing.
fn decay_rate(ladder: &[u32; npno::DECAYS]) -> Option<f32> {
    let below = f64::from(npno::LADDER_UNITY) - f64::from(ladder[1]);
    ladder
        .iter()
        .any(|entry| *entry != npno::LADDER_UNITY)
        .then_some((below * npno::DECAY_PER_UNIT) as f32)
}

/// Everything the piano editor draws from, read once out of the baseline the plan edits.
///
/// ⚠️ Read from the baseline, not the working bytes: the plan drops strokes, and every
/// row must still offer what turning its switch back on would restore.
struct Facts {
    name: String,
    variant: String,
    stream: u16,
    version: npno::Version,
    channels: u16,
    /// The file's own size, which is the scale the trim section measures against.
    total: u64,
    strokes: usize,
    roots: Vec<Root>,
    /// Where each root note sits in `roots`.
    of_note: BTreeMap<u8, usize>,
    /// The layer values the directory holds, ascending, with 0 the loudest.
    layers: Vec<u8>,
    /// The banks present, in [`Bank::ALL`] order.
    banks: Vec<Bank>,
    cells: Vec<Cell>,
    /// Every stroke, in directory order.
    strikes: Vec<Strike>,
    /// The per-key fine tune table, in file units.
    fine_tune: Vec<i8>,
    /// The root the map sends each of the 128 keys to.
    of_key: Vec<Option<usize>>,
    /// The keys the map routes somewhere, ascending.
    covered: Vec<u8>,
    /// A gain over the whole library, in signed tenths of a decibel.
    gain: i8,
    /// The highest key damped at note-off.
    damper_top: u8,
    /// The instrument kind the library files itself under; [`kind_name`] spells it.
    kind: u8,
}

impl Facts {
    fn from(source: Source<'_>) -> Result<Facts, String> {
        match source {
            Source::Held(bytes) => Facts::of(bytes),
            Source::File(file, index) => {
                let sizes: Vec<u64> = index
                    .audio_ranges()
                    .iter()
                    .map(|range| range.end - range.start)
                    .collect();
                Facts::read(index.library(), &sizes, file.len)
            }
        }
    }

    fn of(saved: &[u8]) -> Result<Facts, String> {
        let library = npno::Library::borrow(saved).map_err(|e| e.to_string())?;
        let sizes: Vec<u64> = library
            .strokes()
            .iter()
            .map(|stroke| stroke.audio().len() as u64)
            .collect();
        Facts::read(&library, &sizes, saved.len() as u64)
    }

    /// The facts of `library`, whose `i`-th stroke's audio is `sizes[i]` bytes, in a file
    /// `total` bytes long.
    fn read(library: &npno::Library<'_>, sizes: &[u64], total: u64) -> Result<Facts, String> {
        let (name, variant) = library.name();
        let notes = library.roots();
        let roots: Vec<Root> = notes
            .iter()
            .map(|note| Root {
                note: *note,
                keys: library.keys_for(*note),
            })
            .collect();
        // `Library::roots` is the set of the strokes' own root notes, so every stroke
        // and every key the map covers names one of these.
        let of_note: BTreeMap<u8, usize> = notes.iter().copied().zip(0..).collect();

        let mut grouped: BTreeMap<(usize, u8, Option<Bank>), u64> = BTreeMap::new();
        let mut strikes: Vec<Strike> = Vec::with_capacity(library.strokes().len());
        for (stroke, size) in library.strokes().iter().zip(sizes) {
            let root = of_note[&stroke.root];
            *grouped
                .entry((root, stroke.layer(), stroke.bank()))
                .or_default() += size;
            strikes.push(Strike {
                root,
                bank: stroke.bank_code(),
                layer: stroke.layer(),
                threshold: stroke.threshold(),
                trim: stroke.trim(),
                decay: decay_rate(&stroke.ladder()),
            });
        }
        let cells: Vec<Cell> = grouped
            .into_iter()
            .map(|((root, layer, bank), bytes)| Cell {
                root,
                layer,
                bank,
                bytes,
            })
            .collect();
        let layers: BTreeSet<u8> = cells.iter().map(|cell| cell.layer).collect();
        let present: BTreeSet<Bank> = cells.iter().filter_map(|cell| cell.bank).collect();
        let of_key: Vec<Option<usize>> = library
            .key_map()
            .iter()
            .map(|note| of_note.get(note).copied())
            .collect();

        Ok(Facts {
            name,
            variant,
            stream: library.stream_version(),
            version: library.version(),
            channels: library.channels(),
            total,
            strokes: library.strokes().len(),
            roots,
            of_note,
            layers: layers.into_iter().collect(),
            banks: Bank::ALL
                .into_iter()
                .filter(|bank| present.contains(bank))
                .collect(),
            cells,
            strikes,
            fine_tune: (0..npno::NOTES)
                .map(|key| library.fine_tune(key as u8).unwrap_or(0))
                .collect(),
            covered: of_key
                .iter()
                .enumerate()
                .filter(|(_, root)| root.is_some())
                .map(|(key, _)| key as u8)
                .collect(),
            of_key,
            gain: library.gain(),
            damper_top: library.damper_top(),
            kind: library.kind_code(),
        })
    }

    fn tune(&self, key: u8) -> i8 {
        self.fine_tune.get(usize::from(key)).copied().unwrap_or(0)
    }

    /// The root the baseline's map sends `key` to.
    fn answers(&self, key: u8) -> Option<usize> {
        self.of_key.get(usize::from(key)).copied().flatten()
    }

    fn index_of(&self, note: u8) -> Option<usize> {
        self.of_note.get(&note).copied()
    }

    /// The layers as the sections list them, softest first, each with its rank among
    /// the layers the file holds; rank 0 is the loudest.
    fn shown_layers(&self) -> Vec<(usize, u8)> {
        let count = self.layers.len();
        (0..count)
            .rev()
            .map(|rank| (rank, self.layers[rank]))
            .collect()
    }

    fn channel_word(&self) -> &'static str {
        match self.channels {
            1 => "mono",
            _ => "stereo",
        }
    }
}

/// Bytes a plan keeps: the file, less the audio of every stroke it drops, so a plan
/// that drops nothing reads as the whole file.
fn kept_bytes(facts: &Facts, plan: &Plan) -> u64 {
    facts.total.saturating_sub(
        facts
            .cells
            .iter()
            .filter(|cell| !plan.keeps(facts, cell))
            .map(|cell| cell.bytes)
            .sum(),
    )
}

/// Bytes the cells `pick` selects hold, or still keep where a plan is given: what
/// dropping them would shed.
fn cell_bytes(facts: &Facts, plan: Option<&Plan>, pick: impl Fn(&Cell) -> bool) -> u64 {
    facts
        .cells
        .iter()
        .filter(|cell| pick(cell) && plan.is_none_or(|plan| plan.keeps(facts, cell)))
        .map(|cell| cell.bytes)
        .sum()
}

/// One switch of the trim section, and what it selects.
#[derive(Clone, Copy, PartialEq, Eq)]
enum What {
    Layer(u8),
    Bank(Bank),
}

/// A cut the constraint sentence could name: what it would shed, and the switches it
/// would throw.
struct Cut {
    shed: u64,
    picked: Vec<String>,
}

/// How many switches the search walks. Every subset is tried, so a library with more
/// switches than this offers only its banks and its softest layers, the cheap cuts.
const CUT_ITEMS: usize = 12;

/// The cheapest set of switches still on that would shed at least `over`.
///
/// Cheapest by megabytes first, then by layers spent, then by switches thrown: a trim
/// should cost the least audio and, of two that cost the same, keep more of the velocity
/// range. Nothing already off is offered, and nothing that would leave the library with
/// no strokes at all.
fn cheapest_cut(facts: &Facts, plan: &Plan, over: u64) -> Option<Cut> {
    let items = droppable(facts, plan);
    let live = cell_bytes(facts, Some(plan), |_| true);
    let mut best: Option<(u64, usize, usize, Vec<String>)> = None;
    for mask in 1..(1u32 << items.len()) {
        let pick: Vec<&(String, What)> = items
            .iter()
            .enumerate()
            .filter(|(index, _)| mask & (1 << index) != 0)
            .map(|(_, item)| item)
            .collect();
        let selects = |cell: &Cell| {
            pick.iter().any(|(_, what)| match what {
                What::Layer(layer) => cell.layer == *layer,
                What::Bank(bank) => cell.bank == Some(*bank),
            })
        };
        let shed = cell_bytes(facts, Some(plan), selects);
        // A cut that sheds every stroke still kept would leave nothing to play.
        if shed < over || shed >= live {
            continue;
        }
        let layers = pick
            .iter()
            .filter(|(_, what)| matches!(what, What::Layer(_)))
            .count();
        let rank = (shed, layers, pick.len());
        if best
            .as_ref()
            .is_none_or(|held| rank < (held.0, held.1, held.2))
        {
            best = Some((
                shed,
                layers,
                pick.len(),
                pick.iter().map(|(name, _)| name.to_lowercase()).collect(),
            ));
        }
    }
    best.map(|(shed, _, _, picked)| Cut { shed, picked })
}

/// The switches still on, as the search offers them.
fn droppable(facts: &Facts, plan: &Plan) -> Vec<(String, What)> {
    let mut items: Vec<(String, What)> = Vec::new();
    for bank in &facts.banks {
        if *bank != Bank::Attack && plan.keeps_bank(Some(*bank)) {
            items.push((bank_name(*bank).to_string(), What::Bank(*bank)));
        }
    }
    for (rank, layer) in facts.shown_layers() {
        if cell_bytes(facts, Some(plan), |cell| cell.layer == layer) > 0 {
            items.push((
                format!("{} layer", layer_name(rank, facts.layers.len())),
                What::Layer(layer),
            ));
        }
    }
    items.truncate(CUT_ITEMS);
    items
}

/// What a layer is called, by its rank among the layers the file holds; rank 0 is the
/// loudest. A library of three layers uses the panel's three words.
fn layer_name(rank: usize, count: usize) -> String {
    match (count, rank) {
        (3, 0) => "Hard".to_string(),
        (3, 1) => "Medium".to_string(),
        (3, 2) => "Soft".to_string(),
        (_, 0) => "Loudest".to_string(),
        (count, rank) if rank + 1 == count => "Softest".to_string(),
        (_, rank) => format!("Layer {}", rank + 1),
    }
}

/// The KBD Touch the velocity spans are given for, on an Electro 5, the only instrument
/// whose reach is measured. The setting belongs to the program that plays the library,
/// which the editor does not know, so it names this one.
const KBD_TOUCH: u8 = 0;

/// The velocities at which each of a root's layer values sounds at [`KBD_TOUCH`], for
/// `(value, threshold)` pairs loudest first, in the order they are given.
///
/// A key sounds the softest layer whose threshold its velocity reaches
/// ([`velocity::top_velocity`]), so a softer layer plays up to its own top and the louder one
/// from the next velocity up. A layer no velocity ever reaches gets an empty range.
fn spans(layers: &[(u8, u16)]) -> Vec<(u8, RangeInclusive<u8>)> {
    let touch = velocity::Touch::try_from(KBD_TOUCH).expect("a KBD Touch the panel offers");
    let mut out: Vec<(u8, RangeInclusive<u8>)> = Vec::with_capacity(layers.len());
    let mut below = 0u8;
    for &(value, threshold) in layers.iter().rev() {
        let top = velocity::top_velocity(threshold, touch);
        out.push((value, below.saturating_add(1)..=top));
        below = below.max(top);
    }
    out.reverse();
    out
}

/// The `(value, threshold)` pairs of a root holding every one of `values`, loudest
/// first, with the thresholds its values give in a `version` library.
fn every_layer(version: npno::Version, values: &[u8]) -> Vec<(u8, u16)> {
    let mut louder = None;
    values
        .iter()
        .map(|&value| {
            let threshold = version.threshold(louder, value);
            louder = Some(value);
            (value, threshold)
        })
        .collect()
}

/// A velocity span as the lanes print it.
fn span_text(span: &RangeInclusive<u8>) -> String {
    match span.start() > span.end() {
        true => "no velocity".to_string(),
        false => format!("v {}–{}", span.start(), span.end()),
    }
}

/// The letter a layer shows on a root's row.
fn layer_short(rank: usize, count: usize) -> String {
    match (count, rank) {
        (3, 0) => "H".to_string(),
        (3, 1) => "M".to_string(),
        (3, 2) => "S".to_string(),
        (_, rank) => (rank + 1).to_string(),
    }
}

fn bank_name(bank: Bank) -> &'static str {
    match bank {
        Bank::Attack => "Attack samples",
        Bank::Resonance => "Pedal resonance",
        Bank::Release => "Release samples",
    }
}

/// What a bank is called on a stroke's line, including a code the format does not name.
fn bank_word(code: u8) -> String {
    match Bank::from_code(code) {
        Some(bank) => bank_name(bank).to_string(),
        None => format!("bank {code}"),
    }
}

/// What the panel calls the kind a library files itself under, including a code the
/// format does not name.
pub(crate) fn kind_name(code: u8) -> String {
    let word = match Kind::from_code(code) {
        Some(Kind::ElectricGrand) => "Electric grand",
        Some(Kind::ElectricPiano) => "Electric piano",
        Some(Kind::Wurlitzer) => "Reed piano",
        Some(Kind::Clavinet) => "Clavinet",
        Some(Kind::Grand) => "Grand",
        Some(Kind::Upright) => "Upright",
        Some(Kind::Harpsichord) => "Harpsichord",
        Some(Kind::DigitalPiano) => "Digital piano",
        Some(Kind::Hybrid) => "Hybrid",
        Some(Kind::Mallet) => "Misc/Mallet",
        None => return format!("kind {code}"),
    };
    word.to_string()
}

fn bank_note(bank: Bank) -> &'static str {
    match bank {
        Bank::Attack => "every library has these",
        Bank::Resonance => "what the Small library leaves out",
        Bank::Release => "the key-up tail",
    }
}

/// The range the Keys switch cuts to when it goes off: the middle of the keyboard, as
/// far as the library reaches.
fn default_range(facts: &Facts) -> RangeInclusive<u8> {
    const MIDDLE: RangeInclusive<u8> = 36..=96;
    let low = facts.covered.first().copied().unwrap_or(*MIDDLE.start());
    let high = facts.covered.last().copied().unwrap_or(*MIDDLE.end());
    (*MIDDLE.start()).max(low)..=(*MIDDLE.end()).min(high)
}

/// One stroke, decoded.
struct Played {
    /// Frames interleaved by channel at [`npno::codec::RATE`], which is what both the
    /// speakers and a WAV take.
    samples: Vec<i16>,
    channels: u16,
}

/// The stroke a decode names: `(root, bank code, layer value)`.
type Pick = (u8, u8, u8);

/// How many decoded strokes are kept. A vendor stroke is seconds of audio, so the cache
/// is small and the least recently heard one goes.
const KEPT_STROKES: usize = 8;

/// The strokes decoded for an open row or a struck key, most recently used first, and
/// the waveform of each root an open row has shown.
///
/// ⚠️ Keyed by the asset's [`stamp`](LocalEntity::stamp) as well as its id, like the
/// sample editor's cache: a trim re-lays the file, and audio decoded from the old bytes
/// came from another library.
#[derive(Default)]
struct Cache {
    of: Option<(u64, u64)>,
    strokes: Vec<(Pick, Result<Played, String>)>,
    /// One waveform per root, kept whether the decode answered or refused, so an open
    /// row asks for it once. A picture is four kilobytes, so it outlives the strokes
    /// themselves.
    shapes: HashMap<u8, Drawn>,
    /// The plan the waveforms were last checked against.
    under: Plan,
    /// The root an open row has already spent one frame showing as being read.
    wanted: Option<u8>,
}

/// One root's waveform, and the stroke it is the picture of.
struct Drawn {
    /// `None` where the plan left the root no stroke to draw.
    from: Option<Pick>,
    shape: Result<Vec<(f32, f32)>, String>,
}

impl Cache {
    fn follow(&mut self, id: u64, stamp: u64) {
        if self.of != Some((id, stamp)) {
            self.of = Some((id, stamp));
            self.strokes.clear();
            self.shapes.clear();
            self.wanted = None;
        }
    }

    /// Drop the waveform of each root whose loudest kept stroke a changed plan has
    /// moved. A rename, a tune, or a trim leaves every waveform as it was.
    fn replan(&mut self, source: Source<'_>, plan: &Plan) {
        if self.under == *plan {
            return;
        }
        self.under = plan.clone();
        if self.shapes.is_empty() {
            return;
        }
        let shapes = &mut self.shapes;
        let read = source.with(|library| {
            shapes.retain(|root, drawn| drawn.from == pick(library, plan, *root));
        });
        if read.is_err() {
            self.shapes.retain(|_, drawn| drawn.from.is_none());
        }
    }

    /// Whether the row asking for `root` has already been drawn showing that it is
    /// reading. The decode blocks the frame it runs in, so the first frame that asks only
    /// paints.
    fn due(&mut self, root: u8) -> bool {
        let due = self.wanted == Some(root);
        self.wanted = Some(root);
        due
    }

    /// The waveform of this root's loudest kept stroke, where one was asked for.
    fn shape(&self, root: u8) -> Option<&Result<Vec<(f32, f32)>, String>> {
        self.shapes.get(&root).map(|drawn| &drawn.shape)
    }

    /// The newest decode of this root, which is the one a decode of it just made or
    /// reached for.
    fn newest(&self, root: u8) -> Option<(Pick, &Played)> {
        self.strokes
            .iter()
            .find(|(stroke, _)| stroke.0 == root)
            .and_then(|(stroke, played)| Some((*stroke, played.as_ref().ok()?)))
    }

    /// Move one stroke to the front, where it is held.
    fn touch(&mut self, stroke: Pick) -> Option<&Result<Played, String>> {
        let at = self.strokes.iter().position(|(held, _)| *held == stroke)?;
        let held = self.strokes.remove(at);
        self.strokes.insert(0, held);
        self.strokes.first().map(|(_, played)| played)
    }

    /// Decode one root's loudest kept attack stroke and draw its waveform, once. A
    /// refusal is remembered like a success: asking again would only produce it a
    /// second time. A stroke still being read from its file is not remembered.
    fn decode(&mut self, source: Source<'_>, plan: &Plan, root: u8) -> Result<(), Unheard> {
        self.wanted = None;
        let answer = self.stroke(source, plan, root);
        if answer == Err(Unheard::Reading) || self.shapes.contains_key(&root) {
            return answer;
        }
        let shape = match (&answer, self.newest(root)) {
            (Ok(()), Some((_, played))) => Ok(sample::envelope(
                &played.samples,
                played.channels,
                sample::COLUMNS,
            )),
            (Ok(()), None) => Err("the stroke decoded into nothing".to_string()),
            (Err(why), _) => Err(why.to_string()),
        };
        let from = source
            .with(|library| pick(library, plan, root))
            .ok()
            .flatten();
        self.shapes.insert(root, Drawn { from, shape });
        answer
    }

    /// The decode itself: the audio the player takes and the WAV is written from.
    ///
    /// ⚠️ One stroke, whatever else the library holds: the audio of a whole root is more
    /// than this app ever needs at once.
    fn stroke(&mut self, source: Source<'_>, plan: &Plan, root: u8) -> Result<(), Unheard> {
        let (at, key) = source
            .with(|library| {
                let at = loudest(library, plan, root)?;
                Ok::<_, String>((at, picked(root, &library.strokes()[at])))
            })
            .and_then(|found| found)
            .map_err(Unheard::Refused)?;
        if let Some(held) = self.touch(key) {
            return held
                .as_ref()
                .map(|_| ())
                .map_err(|why| Unheard::Refused(why.clone()));
        }
        let made = match source.decode(at) {
            Err(Unheard::Reading) => return Err(Unheard::Reading),
            made => made.map_err(|why| why.to_string()),
        };
        let answer = made
            .as_ref()
            .map(|_| ())
            .map_err(|why| Unheard::Refused(why.clone()));
        self.strokes.insert(0, (key, made));
        self.strokes.truncate(KEPT_STROKES);
        answer
    }
}

/// Where in the directory the root's loudest [`Bank::Attack`] stroke the plan keeps sits:
/// the recording a key on it plays at the top of the velocity range, by
/// [`Stroke::layer`](npno::Stroke::layer)'s law. Confirmed on hardware.
fn loudest(library: &npno::Library<'_>, plan: &Plan, root: u8) -> Result<usize, String> {
    library
        .strokes()
        .iter()
        .enumerate()
        .filter(|(_, stroke)| stroke.root == root && stroke.bank() == Some(Bank::Attack))
        .filter(|(_, stroke)| plan.keeps_layer(root, stroke.layer()))
        .min_by_key(|(_, stroke)| stroke.layer())
        .map(|(at, _)| at)
        .ok_or_else(|| {
            format!(
                "root {} has no attack stroke left to play",
                note::name(root)
            )
        })
}

/// The stroke [`loudest`] names, where the plan leaves the root one.
fn pick(library: &npno::Library<'_>, plan: &Plan, root: u8) -> Option<Pick> {
    loudest(library, plan, root)
        .ok()
        .map(|at| picked(root, &library.strokes()[at]))
}

fn picked(root: u8, stroke: &npno::Stroke<'_>) -> Pick {
    (root, Bank::Attack.code(), stroke.layer())
}

/// What a piano document's frame asked the app to do about one root's audio. Every
/// variant needs the root decoded, which is all that `Show` asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ask {
    /// Draw this root, because an open row is showing its waveform.
    Show(u8),
    /// Start this root, or stop it where it is sounding.
    Play(u8),
    /// Sound this root for a struck key, `semitones` from the root it was recorded at,
    /// on `finger`'s voice.
    Strike {
        root: u8,
        semitones: i16,
        finger: Finger,
    },
    Save(u8),
}

impl Ask {
    pub fn root(self) -> u8 {
        match self {
            Ask::Show(root) | Ask::Play(root) | Ask::Save(root) | Ask::Strike { root, .. } => root,
        }
    }
}

/// One root's decoded stroke, ready to play or to write.
pub struct Sound<'a> {
    pub samples: &'a [i16],
    pub channels: u16,
    pub rate: u32,
    /// The WAV's file name, spelled as `nord piano decode` writes it.
    pub name: String,
}

/// The row the map and the rows agree on, and what the keyboard is sounding. A tab
/// switch resets all of it, but never the plan, which is the edit.
#[derive(Default)]
struct View {
    rows: sample::Rows,
    key_table: bool,
    audition: Option<Audition>,
}

/// The document being drawn: its baseline, and the facts read out of it.
struct Open {
    id: u64,
    baseline: Mark,
    facts: Result<Facts, String>,
}

/// One plan being laid out, and the document it belongs to.
struct Laying {
    id: u64,
    /// What it is laying out, so an answer over a plan that has since moved is dropped.
    plan: Plan,
    /// The body it is laid out over.
    over: Bytes,
    job: work::Job<Result<Vec<u8>, String>>,
}

/// A plan laid out into a document's working bytes.
struct Laid {
    plan: Plan,
    /// The body it was laid out over.
    over: Bytes,
    /// The [`LocalEntity::stamp`] of the body the lay-out made.
    made: u64,
}

/// Where a document's plan stands between a switch being thrown and the bytes it makes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Standing {
    /// The working bytes hold it.
    Laid,
    /// It is an edit nothing has laid out yet.
    Pending,
    /// It is being laid out now.
    Applying,
}

/// A plan against a baseline the document left, with the lay-out of it the working bytes
/// held then.
struct Folded {
    plan: Plan,
    laid: Option<Laid>,
}

impl Folded {
    /// Whether the plan edits what `entity` holds again.
    fn stands(&self, entity: &LocalEntity) -> bool {
        edits(entity, Some(&self.plan), self.laid.as_ref()) == self.plan.against
    }
}

/// What `plan` edits, with `laid` the lay-out of it the working bytes may hold; see
/// [`State::baseline`].
fn edits(entity: &LocalEntity, plan: Option<&Plan>, laid: Option<&Laid>) -> Mark {
    if let Some(file) = entity.rests() {
        return Mark::Resting(file.serial);
    }
    let Some(Mark::Held(begun)) = plan.map(|plan| plan.against) else {
        return Mark::Held(entity.stamp);
    };
    let holds = match laid.filter(|laid| laid.made == entity.stamp) {
        Some(laid) => entity.stamp != entity.saved.stamp() || plan != Some(&laid.plan),
        None => begun == entity.stamp,
    };
    Mark::Held(if holds { begun } else { entity.stamp })
}

/// One act waiting on a document's apply.
type Held = (u64, Act);

/// What a finished apply left: whether one document's working bytes now hold its plan,
/// and the acts that have nothing left to wait for.
pub struct Applied {
    pub id: u64,
    /// `None` where the plan changed while the apply ran, so the bytes it made are of a
    /// library nobody wants anymore, and were dropped.
    pub made: Option<Result<(), String>>,
    pub acts: Vec<Act>,
}

#[derive(Default)]
pub struct State {
    /// The plan for each piano document, by id.
    ///
    /// ⚠️ Not dropped when the tab changes. The plan is the only record of what the
    /// working bytes were trimmed from, so leaving the tab must not throw it away.
    plans: HashMap<u64, Plan>,
    /// The plan each document's working bytes were last laid out from. A plan they still
    /// hold is not pending, and laying it again would copy the body for nothing.
    laid: HashMap<u64, Laid>,
    /// The plan each document held against a baseline it has since left, taken up again
    /// where that baseline comes back, as a refused save puts it back.
    folded: HashMap<u64, Folded>,
    /// The apply in flight, and the acts held until it answers.
    job: Option<Laying>,
    held: Vec<Held>,
    open: Option<Open>,
    /// The plan as this frame's controls have left it, to be tried before it is kept.
    draft: Plan,
    /// What the sections read off that plan, recomputed when it changes.
    summary: Option<Summary>,
    view: View,
    audio: Cache,
    /// What the attached instrument has free for pianos. It is read in `begin`, where
    /// the device is at hand, because the sections are drawn where it is not.
    free: Option<u64>,
}

impl State {
    /// Read the baseline, take up the plan, and return what the header shows for a
    /// piano library beyond what the asset alone says: [`Extras::default`] for anything
    /// else.
    ///
    /// `held` is the plan the workspace holds of a library resting in its file, which a
    /// plan over another baseline gives way to.
    pub fn begin(
        &mut self,
        id: u64,
        entity: &LocalEntity,
        device: &DeviceState,
        held: Option<&Plan>,
    ) -> Extras {
        if !is_piano(entity) {
            self.open = None;
            return Extras::default();
        }
        self.follow(entity, held);
        let baseline = self.baseline(entity);
        let moved = self
            .open
            .as_ref()
            .is_none_or(|open| (open.id, open.baseline) != (id, baseline));
        if moved {
            self.open = Some(Open {
                id,
                baseline,
                facts: Facts::from(self.base(entity)),
            });
            self.view = View::default();
            // The figures go with the facts they were worked out from.
            self.summary = None;
        }
        let plan = &self.plans[&id];
        self.draft = plan.clone();
        self.audio.follow(id, entity.stamp);
        self.audio.replan(Source::of(entity), plan);
        self.free = room::free_bytes(ObjectClass::Piano, device);
        self.summarize();
        let standing = self.standing(entity);

        let (Some(facts), Some(summary)) = (self.facts(), self.summary.as_ref()) else {
            return Extras::default();
        };
        extras(facts, summary.kept, self.free, standing)
    }

    /// Keep the plan of `entity` against what it edits. A save of a lay-out makes the drops
    /// permanent: the rows show the body as it now is, and the plan is folded away, to be
    /// taken up again where it edits what the document holds again, as after a refused
    /// save. Otherwise the plan is `held`, the one the workspace holds of a library resting
    /// in its file, or none.
    pub fn follow(&mut self, entity: &LocalEntity, held: Option<&Plan>) {
        let id = entity.id;
        let back = self.returns(entity);
        let baseline = self.baseline(entity);
        let stands = self.plan(entity).is_some();
        if stands && !back {
            return;
        }
        let left = self.plans.remove(&id).map(|plan| Folded {
            plan,
            laid: self.laid.remove(&id),
        });
        let back = back.then(|| self.folded.remove(&id)).flatten();
        if let Some(left) = left.filter(|left| !left.plan.is_empty()) {
            self.folded.insert(id, left);
        }
        let plan = match back {
            Some(Folded { plan, laid }) => {
                self.laid.extend(laid.map(|laid| (id, laid)));
                plan
            }
            None => Plan {
                against: baseline,
                ..held.cloned().unwrap_or_default()
            },
        };
        self.plans.insert(id, plan);
    }

    /// Whether the plan folded away from `entity` edits what it holds again, where no
    /// plan of its own does.
    fn returns(&self, entity: &LocalEntity) -> bool {
        self.plan(entity).is_none_or(Plan::is_empty)
            && (self.folded.get(&entity.id)).is_some_and(|folded| folded.stands(entity))
    }

    /// The documents [`State::follow`] would change: each whose plan edits something else
    /// than it holds, and each whose folded plan [`State::returns`]. One that is gone is
    /// among them, for [`State::unplan`].
    pub fn moved(&self, workspace: &Workspace) -> Vec<u64> {
        let stale = |id: &u64| {
            workspace
                .get(*id)
                .is_none_or(|entity| self.plan(entity).is_none() || self.returns(entity))
        };
        let mut ids: Vec<u64> = (self.plans.keys().chain(self.folded.keys()))
            .copied()
            .filter(stale)
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// Whether an act waits for the plan of `id` to be laid out.
    #[cfg(test)]
    pub fn holds_for(&self, id: u64) -> bool {
        self.held.iter().any(|(held, _)| *held == id)
    }

    /// Recompute the figures where the plan or the free space it must fit in has
    /// changed. A frame that changed neither reuses what the last one computed.
    fn summarize(&mut self) {
        let State {
            open,
            draft,
            free,
            summary,
            ..
        } = self;
        let Some(facts) = open.as_ref().and_then(|open| open.facts.as_ref().ok()) else {
            *summary = None;
            return;
        };
        if summary
            .as_ref()
            .is_none_or(|held| held.of != *draft || held.free != *free)
        {
            *summary = Some(Summary::of(facts, draft, *free));
        }
    }

    /// Where this document's plan stands.
    fn standing(&self, entity: &LocalEntity) -> Standing {
        match &self.job {
            Some(job) if job.id == entity.id => Standing::Applying,
            _ => match self.pending(entity) {
                true => Standing::Pending,
                false => Standing::Laid,
            },
        }
    }

    /// What this document's plan edits: the file the library rests in, or the body in
    /// memory the plan was begun on. That body stays the plan's while the working bytes
    /// are it or the plan's lay-out of it, until that lay-out is saved with the plan
    /// unchanged since.
    fn baseline(&self, entity: &LocalEntity) -> Mark {
        edits(
            entity,
            self.plans.get(&entity.id),
            self.laid.get(&entity.id),
        )
    }

    /// This document's plan, while it edits what the document holds.
    fn plan(&self, entity: &LocalEntity) -> Option<&Plan> {
        self.plans
            .get(&entity.id)
            .filter(|plan| plan.against == self.baseline(entity))
    }

    /// The lay-out the working bytes hold, while they hold it.
    fn laid(&self, entity: &LocalEntity) -> Option<&Laid> {
        self.laid
            .get(&entity.id)
            .filter(|laid| laid.made == entity.stamp)
    }

    /// The body this document's plan edits: the working bytes, or what its lay-out was
    /// laid over while they hold that lay-out.
    fn body<'a>(&'a self, entity: &'a LocalEntity) -> &'a Bytes {
        self.laid(entity).map_or(&entity.bytes, |laid| &laid.over)
    }

    /// The bytes this document's plan edits.
    fn base<'a>(&'a self, entity: &'a LocalEntity) -> Source<'a> {
        Source::from(entity.rests().map(|file| &**file), self.body(entity))
    }

    /// Whether the library this document's plan edits takes `plan`, checked as
    /// [`planned`] checks it. No audio is read, so a library resting in its file is
    /// checked through its index alone.
    pub fn check(&self, entity: &LocalEntity, plan: &Plan) -> Result<(), String> {
        self.base(entity)
            .with(|library| replanned(library.clone(), plan).map(|_| ()))?
    }

    /// Whether this document's plan has yet to reach its working bytes.
    pub fn pending(&self, entity: &LocalEntity) -> bool {
        let Some(plan) = self.plan(entity) else {
            return false;
        };
        match self.laid(entity) {
            Some(laid) => *plan != laid.plan,
            None => !plan.is_empty(),
        }
    }

    fn facts(&self) -> Option<&Facts> {
        self.open.as_ref()?.facts.as_ref().ok()
    }

    /// Take `plan` up as the plan of `entity`, or none, as an undo or a revert leaves it.
    /// An apply in flight for another plan is dropped when it answers, and so is every act
    /// waiting for one that carries the document: it was asked of content the document no
    /// longer holds. Any other act runs once nothing holds it.
    pub fn adopt(&mut self, entity: &LocalEntity, plan: Option<&Plan>) {
        let id = entity.id;
        self.held.retain(|(_, act)| waits_on(act) != Some(id));
        match plan.filter(|plan| !plan.is_empty()) {
            Some(plan) => {
                let against = edits(entity, None, None);
                self.plans.insert(
                    id,
                    Plan {
                        against,
                        ..plan.clone()
                    },
                );
            }
            None => self.unplan(id),
        }
    }

    /// Take one of the header's `path = value` sets into the plan.
    pub fn take(&mut self, sets: &Sets) -> Result<(), String> {
        let State { open, draft, .. } = self;
        let facts = open.as_ref().and_then(|open| open.facts.as_ref().ok());
        for (path, value) in sets {
            match path.as_str() {
                "name" => draft.name = renamed(value, facts.map(|facts| facts.name.as_str())),
                "variant" => {
                    draft.variant = renamed(value, facts.map(|facts| facts.variant.as_str()));
                }
                _ => return Err(format!("unknown field {path:?}")),
            }
        }
        Ok(())
    }

    /// The name and variant this document's plan will save, where it renames them. The
    /// header's box holds what a save writes, not what the bytes still say, so typing
    /// the stored name back clears the rename.
    ///
    /// ⚠️ Nothing for a plan against another baseline: a save discards that plan, and
    /// [`State::begin`] starts a new one.
    pub fn renaming(&self, entity: &LocalEntity) -> (Option<String>, Option<String>) {
        let plan = self.plan(entity);
        (
            plan.and_then(|plan| plan.name.clone()),
            plan.and_then(|plan| plan.variant.clone()),
        )
    }

    /// The plan this frame's controls left, where it differs from the one in hand.
    pub fn drafted(&self) -> Option<Plan> {
        let held = self
            .open
            .as_ref()
            .and_then(|open| self.plans.get(&open.id))?;
        (*held != self.draft).then(|| self.draft.clone())
    }

    /// Keep a plan the library accepted. An empty plan needs no lay-out: where one has
    /// reached the working bytes, this returns the body the plan edits for them to hold
    /// again.
    #[must_use]
    pub fn commit(&mut self, entity: &LocalEntity, plan: Plan) -> Option<Bytes> {
        let id = self.open.as_ref()?.id;
        let over = match plan.is_empty() {
            true => self
                .laid
                .remove(&id)
                .filter(|laid| laid.made == entity.stamp)
                .map(|laid| laid.over),
            false => None,
        };
        self.plans.insert(id, plan);
        over
    }

    /// The plan the open library shows, as this frame's controls drafted it.
    #[cfg(test)]
    pub fn shown(&self) -> &Plan {
        &self.draft
    }

    /// Leave `plan` as this frame's controls' draft of the open library's plan.
    #[cfg(test)]
    pub fn redraft(&mut self, plan: Plan) {
        self.draft = Plan {
            against: self.draft.against,
            ..plan
        };
    }

    /// Put back the plan in hand, because the library refused the drafted one.
    pub fn discard(&mut self) {
        if let Some(plan) = self.open.as_ref().and_then(|open| self.plans.get(&open.id)) {
            self.draft = plan.clone();
        }
    }

    /// Let go of the plans of a document that is gone. An act waiting on its lay-out is
    /// freed as [`State::freed`] finds it gone.
    pub fn unplan(&mut self, id: u64) {
        self.plans.remove(&id);
        self.laid.remove(&id);
        self.folded.remove(&id);
    }

    /// Forget this document's plan, and every act waiting for its lay-out that carries
    /// it. Any other act waiting for that lay-out runs once it answers.
    ///
    /// ⚠️ Only the document being drawn loses its draft and its facts: forgetting
    /// another document's plan must not close the open one.
    pub fn forget(&mut self, id: u64) {
        self.unplan(id);
        self.held
            .retain(|(held, act)| *held != id || waits_on(act) != Some(id));
        let awaited = self.held.iter().any(|(held, _)| *held == id);
        if !awaited && self.job.as_ref().is_some_and(|job| job.id == id) {
            self.job = None;
        }
        if self.open.as_ref().is_some_and(|open| open.id == id) {
            self.draft = Plan::default();
            self.summary = None;
            self.open = None;
        }
    }

    /// Let go of each body a lay-out kept once the working bytes no longer hold that
    /// lay-out or its plan has ended, whether or not the document is drawn again, and of
    /// each folded plan once no save that could be refused can bring it back.
    pub fn let_go(&mut self, workspace: &Workspace) {
        let spent: Vec<u64> = (self.laid.keys().copied())
            .filter(|id| {
                workspace
                    .get(*id)
                    .is_none_or(|entity| self.laid(entity).is_none() || self.plan(entity).is_none())
            })
            .collect();
        for id in spent {
            self.laid.remove(&id);
        }
        self.folded.retain(|id, folded| {
            workspace
                .get(*id)
                .is_some_and(|entity| workspace.saves_asked(*id) || folded.stands(entity))
        });
    }

    /// Nothing is open anymore: the selection, the open rows, the key table, and the
    /// audition go. The plans stay, and so does an apply in flight.
    pub fn leave(&mut self) {
        self.view = View::default();
        self.summary = None;
        self.open = None;
    }

    /// Whether a plan is being laid out, the only work here that outlives a frame.
    pub fn applying(&self) -> bool {
        self.job.is_some()
    }

    /// Hold an act that must not run until the plan in hand has reached the bytes, and
    /// start or join the apply that puts it there. Returns the act where it is free to
    /// run now.
    ///
    /// ⚠️ A plan over a file the library rests in is never laid out here: it is saved
    /// through that file instead (see [`super::Document::settle`]), and opening another
    /// library asks before it lets one go.
    pub fn hold(&mut self, ctx: &egui::Context, act: Act, workspace: &Workspace) -> Option<Act> {
        let laid = |id: &u64| {
            workspace
                .get(*id)
                .is_some_and(|entity| entity.rests().is_none() && self.pending(entity))
        };
        let waits = match &act {
            // Every asset on this computer leaves with its library, so each plan over one
            // is laid out first, one at a time.
            Act::OpenLibrary(_) => self
                .plans
                .keys()
                .copied()
                .filter(laid)
                .filter(|id| workspace.get(*id).is_some_and(|entity| entity.kept))
                .min(),
            _ => waits_on(&act).filter(laid),
        };
        let Some(id) = waits else {
            return Some(act);
        };
        self.held.push((id, act));
        self.start(ctx, id, workspace);
        None
    }

    /// Lay one document's plan out, unless something else is already being laid.
    pub fn start(&mut self, ctx: &egui::Context, id: u64, workspace: &Workspace) {
        let Some(entity) = workspace.get(id) else {
            return;
        };
        if self.job.is_some() || entity.rests().is_some() || !self.pending(entity) {
            return;
        }
        let Some(plan) = self.plans.get(&id).cloned() else {
            return;
        };
        let over = self.body(entity).clone();
        let (laying, held) = (plan.clone(), over.clone());
        let job = work::run(ctx, move |progress| {
            let library = planned(&held, &laying)?;
            progress.say(format!("laying out {} strokes", library.strokes().len()));
            materialize(&library)
        });
        self.job = Some(Laying {
            id,
            plan,
            over,
            job,
        });
    }

    /// The apply that has answered, where one has, with the bytes it made put under its
    /// document.
    ///
    /// ⚠️ An answer over a plan or a body that has since changed, or over a document the
    /// workspace no longer holds, is dropped, not written. Whatever waited on that document then
    /// waits on the apply of the plan in hand, unless nothing is left to wait for.
    pub fn answered(
        &mut self,
        ctx: &egui::Context,
        workspace: &mut Workspace,
        log: &mut Log,
    ) -> Option<Applied> {
        let answer = self.job.as_ref()?.job.poll();
        self.finished(answer, ctx, workspace, log)
    }

    /// [`Self::answered`], waiting for the apply in flight instead of polling it.
    #[cfg(test)]
    pub fn awaited(
        &mut self,
        ctx: &egui::Context,
        workspace: &mut Workspace,
        log: &mut Log,
    ) -> Option<Applied> {
        let answer = self.job.as_ref()?.job.wait();
        self.finished(answer, ctx, workspace, log)
    }

    fn finished(
        &mut self,
        answer: work::Answer<Result<Vec<u8>, String>>,
        ctx: &egui::Context,
        workspace: &mut Workspace,
        log: &mut Log,
    ) -> Option<Applied> {
        let made = match answer {
            work::Answer::Running => return None,
            work::Answer::Answered(made) => made,
            work::Answer::Died => {
                Err("laying out the library stopped without an answer".to_string())
            }
        };
        let Laying { id, plan, over, .. } = self.job.take()?;
        let fresh = workspace.get(id).is_some_and(|entity| {
            self.plan(entity) == Some(&plan) && self.body(entity).shares(&over)
        });
        let made = match (fresh, made) {
            (true, Ok(bytes)) => {
                workspace.lay_out(id, bytes, log);
                if let Some(entity) = workspace.get(id) {
                    let made = entity.stamp;
                    self.laid.insert(id, Laid { plan, over, made });
                }
                Some(Ok(()))
            }
            // A refusal is the end of the wait: nothing can carry bytes the format
            // would not make, and asking again would only produce it a second time.
            (true, Err(why)) => {
                self.held.retain(|(held, _)| *held != id);
                Some(Err(why))
            }
            (false, _) => None,
        };
        let applied = Applied {
            id,
            made,
            acts: self.freed(workspace),
        };
        self.next(ctx, workspace);
        Some(applied)
    }

    /// The held acts with nothing left to wait for: their document's bytes hold its
    /// plan, or there is no such document anymore.
    fn freed(&mut self, workspace: &Workspace) -> Vec<Act> {
        let (free, waiting): (Vec<Held>, Vec<Held>) = std::mem::take(&mut self.held)
            .into_iter()
            .partition(|(id, _)| !workspace.get(*id).is_some_and(|e| self.pending(e)));
        self.held = waiting;
        free.into_iter().map(|(_, act)| act).collect()
    }

    /// Start the next apply something is waiting on.
    fn next(&mut self, ctx: &egui::Context, workspace: &Workspace) {
        let Some((id, _)) = self.held.first() else {
            return;
        };
        self.start(ctx, *id, workspace);
    }

    /// Decode one root's loudest kept attack stroke, once, returning the codec's own
    /// error where it fails.
    pub fn decode(&mut self, entity: &LocalEntity, root: u8) -> Result<(), Unheard> {
        let held = self.plans.get(&entity.id);
        self.audio
            .decode(Source::of(entity), held.unwrap_or(&Plan::default()), root)
    }

    /// Whether an open row asking for `root` has already spent a frame showing that it
    /// is reading (see [`Cache::due`]).
    pub fn due(&mut self, root: u8) -> bool {
        self.audio.due(root)
    }

    /// What the newest decode of this root holds.
    pub fn sound(&self, root: u8) -> Option<Sound<'_>> {
        let facts = self.facts()?;
        let ((root, bank, layer), played) = self.audio.newest(root)?;
        Some(Sound {
            samples: &played.samples,
            channels: played.channels,
            rate: npno::codec::RATE,
            name: crate::workspace::stroke_wav_name(&facts.name, root, bank, layer),
        })
    }
}

/// A typed half of the name field as the plan holds it: `None` where it matches what
/// the baseline states, so a plan that renames nothing is no edit.
fn renamed(typed: &str, stored: Option<&str>) -> Option<String> {
    (stored != Some(typed)).then(|| typed.to_string())
}

/// The document an act must wait for, where the act would carry that document's bytes
/// out of this app or copy them into a new file.
pub(super) fn waits_on(act: &Act) -> Option<u64> {
    match act {
        Act::SaveDoc(id)
        | Act::WriteBack(id)
        | Act::Export(id)
        | Act::Send { id, .. }
        | Act::KeepBoth(id)
        | Act::DuplicateLocal(id) => Some(*id),
        _ => None,
    }
}

/// What the header shows for a piano library: how much of it the plan keeps, the word
/// for a trimmed library, and a refusal to queue one that will not fit.
fn extras(facts: &Facts, kept: u64, free: Option<u64>, standing: Standing) -> Extras {
    let over = free
        .and_then(|free| kept.checked_sub(free))
        .filter(|over| *over > 0);
    let trimmed = kept < facts.total;
    let claim = claim(trimmed, standing);
    Extras {
        size: trimmed.then(|| SizeLine {
            text: room::measure_out_of(kept, facts.total),
            warn: over.is_some(),
            hint: match free {
                Some(free) => format!("{} free on the instrument", room::measure(free)),
                None => "the instrument has not reported its free piano memory".to_string(),
            },
        }),
        edited: claim,
        loud: match standing {
            Standing::Applying => Some(Loud {
                label: "Applying…".to_string(),
                short: "Applying".to_string(),
                glyph: Glyph::Clock,
                tone: Tone::Blocked,
                hint: "wait for the apply".to_string(),
                click: Click::Nothing,
            }),
            Standing::Laid | Standing::Pending => over.map(|over| Loud {
                label: format!("No room · {} over", room::measure(over)),
                short: format!("{} over", room::measure(over)),
                glyph: Glyph::CircleAlert,
                tone: Tone::Blocked,
                hint: format!("trim {} before this can be queued", room::measure(over)),
                click: Click::Nothing,
            }),
        },
        ..Extras::default()
    }
}

/// The state the header shows for a plan: what it does to the library, or that it is
/// being laid out.
fn claim(trimmed: bool, standing: Standing) -> Option<StateLine> {
    let words = match trimmed {
        true => "trimmed",
        false => "edited",
    };
    match standing {
        Standing::Applying => Some(StateLine {
            words: "applying…".to_string(),
            ink: Ink::Quiet,
            hint: "laying the plan out over the library".to_string(),
        }),
        Standing::Pending => Some(StateLine {
            words: words.to_string(),
            ink: Ink::Warn,
            hint: "applied when this is saved, sent or exported".to_string(),
        }),
        Standing::Laid => trimmed.then(|| StateLine {
            words: words.to_string(),
            ink: Ink::Warn,
            hint: "the plan drops strokes the saved file holds".to_string(),
        }),
    }
}

/// The corner radius of every rectangle here, the page's margin, and the gap between
/// parts of a row.
const RADIUS: f32 = 2.0;
const PAD: f32 = 12.0;
const GAP: f32 = 10.0;

/// A switch row and a root's row are one height; a lane of segments is shorter.
const ROW: f32 = 26.0;
const LANE: f32 = 20.0;

/// Text sizes: a row's name, the note beside it, the mono figures, a caps label.
const NAME: f32 = 11.5;
const NOTE: f32 = 10.5;
const MONO: f32 = 10.5;
const MICRO: f32 = 9.5;

/// The gain slider's height: egui draws a slider's thumb at 0.8 of it, a 14 px thumb.
const SLIDER_H: f32 = 17.5;

/// A lamp's box, which a cell must leave room for.
const LAMP: egui::Vec2 = egui::vec2(30.0, 20.0);

/// A figure ending at `right`, struck through where it is a former size. Returns its
/// left edge.
fn figure(
    painter: &egui::Painter,
    right: f32,
    middle: f32,
    text: &str,
    font: egui::FontId,
    ink: egui::Color32,
    struck: bool,
) -> f32 {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        text,
        0.0,
        egui::TextFormat {
            font_id: font,
            color: ink,
            strikethrough: match struck {
                true => egui::Stroke::new(1.0_f32, ink),
                false => egui::Stroke::NONE,
            },
            ..Default::default()
        },
    );
    let galley = painter.layout_job(job);
    let left = right - galley.size().x;
    painter.galley(
        egui::pos2(left, middle - galley.size().y / 2.0),
        galley,
        ink,
    );
    left
}

fn hairline(ui: &egui::Ui, rect: egui::Rect) {
    ui.painter().hline(
        rect.x_range(),
        rect.bottom() - 0.5,
        egui::Stroke::new(1.0_f32, ui.visuals().widgets.noninteractive.bg_stroke.color),
    );
}

/// A lamp inside `box_`, salted so two of them in one frame are two controls.
fn lamp(ui: &mut egui::Ui, box_: egui::Rect, on: bool, salt: impl std::hash::Hash) -> Option<bool> {
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(salt)
            .max_rect(box_)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    led::ui(&mut child, on, "")
}

/// A read-only fact of an open row: the caps label, and the value under an eye.
fn read_only(ui: &mut egui::Ui, label: &str, value: &str, hint: &str) {
    let response = ui
        .vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.label(crate::panel::caps(label).color(app::caption(ui.visuals())));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                icon(ui, Glyph::Eye, 11.0, app::caption(ui.visuals()));
                ui.label(
                    egui::RichText::new(value)
                        .font(egui::FontId::monospace(NAME))
                        .color(ui.visuals().weak_text_color()),
                );
            });
        })
        .response;
    if !hint.is_empty() {
        response.on_hover_text(hint);
    }
}

/// The keys the plan leaves answering something, given what each root keeps.
fn covered(facts: &Facts, plan: &Plan, roots: &[RootLine]) -> Vec<u8> {
    (0..npno::NOTES as u8)
        .filter(|key| {
            plan.range.as_ref().is_none_or(|range| range.contains(key))
                && plan
                    .answers(facts, *key)
                    .is_some_and(|root| roots[root].kept > 0)
        })
        .collect()
}

/// The stretches of [`SPAN`] the covered keys leave out, low to high.
fn gaps(covered: &[u8]) -> Vec<(u8, u8)> {
    let uncovered: Vec<u8> = (SPAN.low..=SPAN.high)
        .filter(|key| !covered.contains(key))
        .collect();
    runs(&uncovered)
}

/// What every section of a frame reads off the plan.
///
/// ⚠️ Recomputed when the plan or the instrument's free memory changes, never per
/// frame: the walks here cover every key, every cell, and, while the library does not
/// fit, every subset of the switches still on.
struct Summary {
    /// The plan and the free memory these figures were computed from, which
    /// [`State::summarize`] checks before recomputing them.
    of: Plan,
    free: Option<u64>,
    /// Bytes the plan keeps of the file.
    kept: u64,
    /// The keys it leaves answering something, and the stretches it leaves silent.
    covered: Vec<u8>,
    silent: Vec<(u8, u8)>,
    /// The cheapest cut left, where what is kept does not fit.
    cut: Option<Cut>,
    roots: Vec<RootLine>,
    /// One cell per stretch of keys a root answers, and the root each belongs to.
    cells: Vec<SizeCell>,
    of_root: Vec<usize>,
}

/// What one root's cell on the map and its row in the list read.
struct RootLine {
    note: u8,
    /// The stretches of keys the plan routes to it.
    runs: Vec<(u8, u8)>,
    /// What it keeps, against what the file holds for it.
    kept: u64,
    held: u64,
    in_range: bool,
    /// Those stretches as its row prints them.
    answers: String,
}

impl Summary {
    fn of(facts: &Facts, plan: &Plan, free: Option<u64>) -> Summary {
        let roots: Vec<RootLine> = facts
            .roots
            .iter()
            .enumerate()
            .map(|(index, root)| {
                let runs = runs(&plan.keys_of(facts, index));
                RootLine {
                    note: root.note,
                    answers: answered(&runs),
                    runs,
                    kept: cell_bytes(facts, Some(plan), |cell| cell.root == index),
                    held: cell_bytes(facts, None, |cell| cell.root == index),
                    in_range: plan.in_range(facts, index),
                }
            })
            .collect();
        let mut cells: Vec<SizeCell> = Vec::new();
        let mut of_root: Vec<usize> = Vec::new();
        for (index, line) in roots.iter().enumerate() {
            for (low, top) in &line.runs {
                of_root.push(index);
                cells.push(SizeCell {
                    low: *low,
                    top: *top,
                    name: note::name(line.note),
                    kept: mb(line.kept),
                    original: mb(line.held),
                    in_range: line.in_range,
                    hint: format!(
                        "root {} answers {}–{} · {} of {}",
                        note::name(line.note),
                        note::name(*low),
                        note::name(*top),
                        room::measure(line.kept),
                        room::measure(line.held),
                    ),
                });
            }
        }
        let covered = covered(facts, plan, &roots);
        let kept = kept_bytes(facts, plan);
        Summary {
            of: plan.clone(),
            free,
            kept,
            silent: gaps(&covered),
            covered,
            cut: free
                .and_then(|free| kept.checked_sub(free))
                .filter(|over| *over > 0)
                .and_then(|over| cheapest_cut(facts, plan, over)),
            roots,
            cells,
            of_root,
        }
    }
}

/// The stretches of keys a root answers, as its row prints them.
fn answered(runs: &[(u8, u8)]) -> String {
    match runs {
        [(low, top)] => format!("{} – {}", note::name(*low), note::name(*top)),
        runs => runs
            .iter()
            .map(|(low, top)| format!("{}–{}", note::name(*low), note::name(*top)))
            .collect::<Vec<_>>()
            .join(", "),
    }
}

/// A column `width` wide, laid out top down, claiming only the height its contents
/// take.
///
/// ⚠️ Not `allocate_ui` with a zero height: inside a horizontal layout, that gives the
/// child one row of height, every row after the first overflows it, and egui handles an
/// overflowing horizontal layout by widening the page.
fn column(ui: &mut egui::Ui, width: f32, body: impl FnOnce(&mut egui::Ui)) {
    let height = ui.available_height();
    ui.allocate_ui_with_layout(
        egui::vec2(width, height),
        egui::Layout::top_down(egui::Align::Min),
        body,
    );
}

/// Megabytes as the lanes print them.
fn mb(bytes: u64) -> f32 {
    bytes as f32 / (1024.0 * 1024.0)
}

/// What the keyboard last played, as the line under it reads: whether it sounded, and
/// the sentence.
///
/// A strike sounds the loudest kept attack layer however hard the key was played, so
/// the line names no velocity.
fn status(facts: &Facts, plan: &Plan, key: u8) -> (bool, String) {
    let silent = |why: &str| (false, format!("{} — {why}", note::name(key)));
    let answers = plan
        .answers(facts, key)
        .filter(|index| plan.in_range(facts, *index))
        .filter(|_| plan.range.as_ref().is_none_or(|range| range.contains(&key)));
    let Some(index) = answers else {
        return silent("no root answers this key; silence.");
    };
    let root = &facts.roots[index];
    let mut attack: Vec<u8> = facts
        .cells
        .iter()
        .filter(|cell| cell.root == index && cell.bank == Some(Bank::Attack))
        .map(|cell| cell.layer)
        .collect();
    attack.sort_unstable();
    let kept: Vec<u8> = attack
        .iter()
        .copied()
        .filter(|layer| plan.keeps_layer(root.note, *layer))
        .collect();
    let said = format!(
        "{} → root {} · {}",
        note::name(key),
        note::name(root.note),
        keys::shifted(key, root.note),
    );
    match (attack.first(), kept.first()) {
        (_, None) => silent("every layer of this root is dropped; silence."),
        (Some(loudest), Some(playing)) if playing != loudest => (
            true,
            format!("{said} — the loudest layer is dropped, so the next kept layer plays"),
        ),
        _ => (true, said),
    }
}

/// The damper limit over the keyboard: a marker at the boundary above the highest
/// damped key, and the keys past it, which ring on at note-off, drawn dimmer. Nothing
/// is drawn where every key is damped.
fn damper_mark(ui: &egui::Ui, rect: egui::Rect, top: u8) {
    if top >= ALL_KEYS_DAMPED || top >= SPAN.high {
        return;
    }
    let at = SPAN.x_after(rect, top);
    let visuals = ui.visuals().clone();
    let painter = ui.painter();
    painter.rect_filled(
        egui::Rect::from_min_max(
            egui::pos2(at, rect.top() + 1.0),
            rect.max - egui::vec2(0.0, 1.0),
        ),
        0.0,
        visuals.window_fill.gamma_multiply(0.45),
    );
    painter.vline(
        at,
        rect.y_range(),
        egui::Stroke::new(1.0_f32, app::caption(&visuals)),
    );
    painter.text(
        egui::pos2(at + 3.0, rect.top() + 1.0),
        egui::Align2::LEFT_TOP,
        "damper stops here",
        egui::FontId::proportional(MICRO),
        app::caption(&visuals),
    );
}

/// Take a dragged lane of root boundaries into the plan's key map: each key the drag
/// moved plays the root whose cell now covers it, or nothing where no cell does.
fn reroute(facts: &Facts, plan: &mut Plan, of_root: &[usize], was: &[(u8, u8)], now: &[(u8, u8)]) {
    let holder = |bounds: &[(u8, u8)], key: u8| {
        bounds
            .iter()
            .position(|(low, top)| (*low..=*top).contains(&key))
    };
    for key in 0..npno::NOTES as u8 {
        let after = holder(now, key);
        if holder(was, key) == after {
            continue;
        }
        plan.route(facts, key, after.map(|cell| of_root[cell]));
    }
}

impl State {
    /// The key map, pinned above the body: one cell per root over a clickable keyboard,
    /// and a line saying what the last key played.
    ///
    /// A key `played` on a controller is answered the same as a click on it.
    pub fn map(&mut self, ui: &mut egui::Ui, played: &midi::Played) -> Vec<Ask> {
        self.summarize();
        let State {
            open,
            draft,
            view,
            summary,
            ..
        } = self;
        let Some(open) = open else {
            return Vec::new();
        };
        let facts = match &open.facts {
            Ok(facts) => facts,
            Err(why) => {
                ui.label(egui::RichText::new(why).color(app::bad(ui.visuals())));
                return Vec::new();
            }
        };
        let Some(summary) = summary else {
            return Vec::new();
        };
        let now = ui.input(|input| input.time);
        if view
            .audition
            .as_ref()
            .is_some_and(|held| !held.live(now, &played.down))
        {
            view.audition = None;
        }
        let mut asks: Vec<Ask> = played
            .struck
            .iter()
            .filter(|struck| SPAN.contains(struck.note))
            .filter_map(|struck| {
                let finger = Finger::Key(struck.note);
                strike(facts, draft, view, *struck, finger, now)
            })
            .collect();

        let ink = match summary.silent.is_empty() {
            true => app::good(ui.visuals()),
            false => app::warn(ui.visuals()),
        };
        let reading = format!(
            "{}  {}–{}",
            keys::coverage(summary.silent.len()),
            note::name(SPAN.low),
            note::name(SPAN.high)
        );
        controls::heading(
            ui,
            "Key map",
            "click a key to hear which root answers it",
            Some((&reading, ink)),
        );

        let last = view.audition.as_ref().map(|held| held.struck);
        let answering = last.and_then(|struck| draft.answers(facts, struck.note));
        let of_root = &summary.of_root;
        let marks: Vec<keys::Mark> = facts
            .roots
            .iter()
            .map(|root| keys::Mark {
                note: root.note,
                label: None,
            })
            .collect();

        let mut inner = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(
                    ui.available_rect_before_wrap()
                        .shrink2(egui::vec2(PAD, 0.0)),
                )
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        let picked = view
            .rows
            .selected
            .and_then(|root| of_root.iter().position(|held| *held == root));
        let cell_lit = answering.and_then(|root| of_root.iter().position(|held| *held == root));
        let acted = keys::size_cells(&mut inner, SPAN, &summary.cells, picked, cell_lit);
        let keyboard = egui::Rect::from_min_size(
            inner.next_widget_position(),
            egui::vec2(inner.available_width().max(1.0), keys::KEYBOARD_H),
        );
        // The chip names no velocity, for the same reason the line under it names none.
        let chip = last.map(|struck| (struck.note, note::name(struck.note)));
        let clicked = keys::keyboard(
            &mut inner,
            SPAN,
            &keys::lit(view.audition.as_ref(), &played.down),
            chip.as_ref().map(|(note, said)| (*note, said.as_str())),
            &marks,
        );
        damper_mark(
            &inner,
            keyboard,
            draft.damper_top.unwrap_or(facts.damper_top),
        );
        let said = last.map(|struck| status(facts, draft, struck.note));
        keys::line(
            &mut inner,
            said.as_ref().map(|(good, said)| (*good, said.as_str())),
        );
        let drawn = inner.min_rect();
        ui.advance_cursor_after_rect(drawn);
        hairline(ui, drawn.expand2(egui::vec2(0.0, 4.0)));

        match acted {
            Some(keys::BandAct::Pick(index)) => {
                let root = of_root[index];
                view.rows.pick(root, true);
            }
            Some(keys::BandAct::Drag { bounds }) => {
                let was: Vec<(u8, u8)> = summary
                    .cells
                    .iter()
                    .map(|cell| (cell.low, cell.top))
                    .collect();
                reroute(facts, draft, of_root, &was, &bounds);
            }
            None => {}
        }
        if let Some(struck) = clicked {
            asks.extend(strike(facts, draft, view, struck, Finger::Pointer, now));
        }
        if let Some(left) = view.audition.as_ref().and_then(|held| held.left(now)) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs_f64(left));
        }
        asks
    }
}

/// Answer a struck key: describe it, and sound the root that answers it where one does.
///
/// Only a key that sounds makes an ask. A root with nothing left to play would only get
/// the codec's refusal, and the line under the keyboard explains the silence.
fn strike(
    facts: &Facts,
    plan: &Plan,
    view: &mut View,
    struck: Struck,
    finger: Finger,
    now: f64,
) -> Option<Ask> {
    view.audition = Some(Audition::new(struck, finger, now));
    let (sounds, _) = status(facts, plan, struck.note);
    let root = plan.answers(facts, struck.note).filter(|_| sounds)?;
    let root = facts.roots[root].note;
    Some(Ask::Strike {
        root,
        semitones: i16::from(struck.note) - i16::from(root),
        finger,
    })
}

/// What throwing one switch row of the trim section does. The range is a separate
/// switch because no cut the constraint sentence names includes it.
#[derive(Clone, Copy)]
enum Throw {
    Layer(u8),
    Bank(Bank),
    Range,
}

/// One switch of the trim section as its row draws it.
struct Switch {
    on: bool,
    name: String,
    note: String,
    /// Whether the note is a warning.
    loud: bool,
    size: String,
    /// What the size was, where the plan has changed it.
    was: Option<String>,
    hint: String,
    throws: Throw,
}

/// The switch rows of the trim section: what the plan keeps, against what it holds.
fn switches(ui: &mut egui::Ui, facts: &Facts, plan: &mut Plan, summary: &Summary) {
    let layers = facts.layers.len();
    let whole = spans(&every_layer(facts.version, &facts.layers));
    let mut rows: Vec<Switch> = Vec::new();
    for (rank, layer) in facts.shown_layers() {
        let holding: Vec<(usize, &Root)> = facts
            .roots
            .iter()
            .enumerate()
            .filter(|(index, _)| {
                facts
                    .cells
                    .iter()
                    .any(|cell| cell.root == *index && cell.layer == layer)
            })
            .collect();
        let holds = holding.len();
        let on_roots = holding
            .iter()
            .filter(|(index, root)| {
                plan.in_range(facts, *index) && plan.keeps_layer(root.note, layer)
            })
            .count();
        let kept = cell_bytes(facts, Some(plan), |cell| cell.layer == layer);
        let held = cell_bytes(facts, None, |cell| cell.layer == layer);
        let partial = on_roots > 0 && on_roots < holds;
        rows.push(Switch {
            on: on_roots > 0,
            name: format!("{} layer", layer_name(rank, layers)),
            note: match (partial, rank) {
                (true, _) => format!("on {on_roots} of {holds} roots"),
                (false, 0) => "the loudest strokes".to_string(),
                (false, rank) if rank + 1 == layers => {
                    "the quietest layer, the first thing a trim loses".to_string()
                }
                (false, _) => String::new(),
            },
            loud: partial,
            size: room::measure(kept),
            was: (kept != held).then(|| room::measure(held)),
            hint: format!(
                "layer index {layer} in the file, where 0 is the loudest; a root \
                 holding every layer sounds it at {} on an Electro 5 at KBD Touch {KBD_TOUCH}",
                span_text(&whole[rank].1)
            ),
            throws: Throw::Layer(layer),
        });
    }
    for bank in &facts.banks {
        if *bank == Bank::Attack {
            continue;
        }
        let kept = cell_bytes(facts, Some(plan), |cell| cell.bank == Some(*bank));
        let held = cell_bytes(facts, None, |cell| cell.bank == Some(*bank));
        rows.push(Switch {
            on: plan.keeps_bank(Some(*bank)),
            name: bank_name(*bank).to_string(),
            note: bank_note(*bank).to_string(),
            loud: false,
            size: room::measure(kept),
            was: (kept != held).then(|| room::measure(held)),
            hint: format!("bank {} in the file", bank.code()),
            throws: Throw::Bank(*bank),
        });
    }
    rows.push(range_switch(facts, plan, summary.covered.len()));

    let mut thrown = None;
    for (index, row) in rows.iter().enumerate() {
        if let Some(keep) = switch_row(ui, index, row) {
            thrown = Some((row.throws, keep));
        }
    }
    match thrown {
        Some((Throw::Layer(layer), keep)) => plan.switch_layer(layer, keep),
        Some((Throw::Bank(bank), keep)) => plan.switch_bank(bank, keep),
        Some((Throw::Range, keep)) => plan.range = (!keep).then(|| default_range(facts)),
        None => {}
    }
}

/// The Keys row: the whole range, or the middle of it. `kept` is how many keys the plan
/// leaves answering something.
fn range_switch(facts: &Facts, plan: &Plan, kept: usize) -> Switch {
    let (low, high) = (
        facts.covered.first().copied().unwrap_or(SPAN.low),
        facts.covered.last().copied().unwrap_or(SPAN.high),
    );
    let held = facts.covered.len();
    Switch {
        on: plan.range.is_none(),
        name: format!("Keys {} – {}", note::name(low), note::name(high)),
        note: match &plan.range {
            None => "the library's whole range".to_string(),
            Some(range) => {
                let dropped = (0..facts.roots.len())
                    .filter(|index| !plan.in_range(facts, *index))
                    .count();
                format!(
                    "trimmed to {} – {} · {dropped} roots dropped",
                    note::name(*range.start()),
                    note::name(*range.end())
                )
            }
        },
        loud: plan.range.is_some(),
        size: format!("{kept} keys"),
        was: (kept != held).then(|| format!("{held} keys")),
        hint: "switch it off to keep the middle of the keyboard".to_string(),
        throws: Throw::Range,
    }
}

/// A lamp, a name, a note and a size, with a hairline under them.
fn switch_row(ui: &mut egui::Ui, index: usize, row: &Switch) -> Option<bool> {
    const SIZE_W: f32 = 92.0;
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), egui::Sense::hover());
    hairline(ui, rect);
    // ⚠️ Before the lamp: egui gives a click to the last widget registered over it, and
    // a row-wide target added afterward would swallow every click on the switch.
    ui.interact(
        rect,
        ui.id().with(("trim_row", index)),
        egui::Sense::hover(),
    )
    .on_hover_text(&row.hint);
    let visuals = ui.visuals().clone();
    let ink = match row.on {
        true => visuals.weak_text_color(),
        false => app::caption(&visuals),
    };
    let rest = (rect.width() - LAMP.x - SIZE_W - GAP * 3.0).max(0.0);
    let name_w = rest / 2.2;
    let middle = rect.center().y;

    let thrown = lamp(
        ui,
        egui::Rect::from_min_size(egui::pos2(rect.left(), middle - LAMP.y / 2.0), LAMP),
        row.on,
        ("trim", index),
    );
    let painter = ui.painter().clone();
    let left = rect.left() + LAMP.x + GAP;
    cut(
        &painter,
        left,
        middle,
        name_w,
        &row.name,
        egui::TextFormat::simple(egui::FontId::proportional(NAME), ink),
    );
    let note_ink = match row.loud {
        true => app::warn(&visuals),
        false => app::caption(&visuals),
    };
    cut(
        &painter,
        left + name_w + GAP,
        middle,
        rest - name_w,
        &row.note,
        egui::TextFormat::simple(egui::FontId::proportional(NOTE), note_ink),
    );
    let mono = egui::FontId::monospace(MONO);
    let back = figure(
        &painter,
        rect.right(),
        middle,
        &row.size,
        mono.clone(),
        ink,
        false,
    );
    if let Some(was) = &row.was {
        figure(
            &painter,
            back - 5.0,
            middle,
            was,
            mono,
            app::caption(&visuals),
            true,
        );
    }
    thrown
}

/// The meter: what the file holds, what the plan keeps, what the instrument has free,
/// and the sentence that names the cheapest cut left.
fn meter(ui: &mut egui::Ui, facts: &Facts, plan: &Plan, summary: &Summary) {
    const TROUGH: f32 = 8.0;
    const LABEL: f32 = 14.0;

    let free = summary.free;
    let kept = summary.kept;
    let visuals = ui.visuals().clone();
    let width = ui.available_width();
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(format!("{} in the file", room::measure(facts.total)))
                .size(11.0)
                .color(visuals.weak_text_color()),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                egui::RichText::new(format!("{} kept", room::measure(kept)))
                    .font(egui::FontId::monospace(NAME))
                    .color(visuals.text_color()),
            );
        });
    });
    ui.add_space(7.0);

    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, TROUGH + LABEL), egui::Sense::hover());
    let trough = egui::Rect::from_min_size(rect.min, egui::vec2(width, TROUGH));
    let painter = ui.painter().clone();
    painter.rect_filled(trough, RADIUS, visuals.extreme_bg_color);
    let share = |bytes: u64| match facts.total {
        0 => 0.0,
        total => (bytes as f32 / total as f32).clamp(0.0, 1.0) * width,
    };
    let fits = free.is_none_or(|free| kept <= free);
    let filled = share(kept);
    if filled > 0.0 {
        painter.rect_filled(
            egui::Rect::from_min_size(trough.min, egui::vec2(filled, TROUGH)),
            RADIUS,
            match fits {
                true => app::good(&visuals),
                false => app::bad(&visuals),
            },
        );
    }
    let ghost =
        egui::Rect::from_min_max(egui::pos2(trough.left() + filled, trough.top()), trough.max);
    if ghost.width() > 0.0 {
        keys::hatch(&painter, ghost, app::unlit(&visuals), 1.0);
        ui.interact(ghost, ui.id().with("piano_dropped"), egui::Sense::hover())
            .on_hover_text(format!(
                "{} dropped",
                room::measure(facts.total.saturating_sub(kept))
            ));
    }
    if let Some(free) = free {
        let at = trough.left() + share(free);
        painter.rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(at, trough.top() - 3.0),
                egui::pos2(at + 2.0, trough.bottom() + 3.0),
            ),
            0.0,
            visuals.text_color(),
        );
        painter.text(
            egui::pos2(at, trough.bottom() + 4.0),
            egui::Align2::CENTER_TOP,
            format!("{} free", room::measure(free)),
            egui::FontId::monospace(MICRO),
            visuals.weak_text_color(),
        );
    }

    ui.add_space(10.0);
    let (said, loud) = constraint(plan, summary);
    ui.label(egui::RichText::new(said).size(11.0).color(match loud {
        true => app::warn(&visuals),
        false => app::caption(&visuals),
    }));
}

/// The sentence under the meter: whether it fits, and what to switch off if it does
/// not.
fn constraint(plan: &Plan, summary: &Summary) -> (String, bool) {
    let kept = summary.kept;
    let Some(free) = summary.free else {
        return (
            "The instrument has not reported its free piano memory, so there is no way \
             to tell whether this fits."
                .to_string(),
            false,
        );
    };
    let Some(over) = kept.checked_sub(free).filter(|over| *over > 0) else {
        return (
            format!(
                "At {} it fits with {} to spare.",
                room::measure(kept),
                room::measure(free - kept)
            ),
            false,
        );
    };
    let head = format!(
        "At {} it is {} over.",
        room::measure(kept),
        room::measure(over)
    );
    let rest = match &summary.cut {
        Some(cut) => format!(
            "Dropping {} sheds {}, the cheapest cut left that fits.",
            strings::listed(&cut.picked),
            room::measure(cut.shed)
        ),
        None if plan.range.is_some() => {
            "Everything droppable is off and it still does not fit; this library cannot go \
             on this instrument."
                .to_string()
        }
        None => {
            "Everything droppable is off; narrowing the key range is the only cut left.".to_string()
        }
    };
    (format!("{head} {rest}"), true)
}

/// A control of the playback section: the caps label, and the control under it.
fn field(ui: &mut egui::Ui, label: &str, hint: &str, body: impl FnOnce(&mut egui::Ui)) {
    let response = ui
        .vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.label(crate::panel::caps(label).color(app::caption(ui.visuals())));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                body(ui);
            });
        })
        .response;
    response.on_hover_text(hint);
}

/// What the instrument applies over every stroke: a gain over the whole library, the
/// key above which notes ring on, and the kind of instrument the library is filed under.
fn playback(ui: &mut egui::Ui, facts: &Facts, plan: &mut Plan) {
    ui.spacing_mut().item_spacing = egui::vec2(24.0, 10.0);
    ui.horizontal_wrapped(|ui| {
        field(ui, "Instrument gain", "0x40c, tenths of a decibel", |ui| {
            let mut decibels = f64::from(plan.gain.unwrap_or(facts.gain)) / 10.0;
            ui.spacing_mut().interact_size.y = SLIDER_H;
            let moved = ui.add(
                egui::Slider::new(&mut decibels, -12.7..=12.7)
                    .step_by(0.1)
                    .custom_formatter(|value, _| format!("{value:+.1} dB")),
            );
            if moved.changed() {
                let tenths = (decibels * 10.0).round() as i8;
                plan.gain = (tenths != facts.gain).then_some(tenths);
            }
        });
        let held = plan.damper_top.unwrap_or(facts.damper_top);
        let from_kind = plan
            .kind
            .is_some_and(|kind| plan.damper_top == Some(kind.damper_top()));
        let hint = match from_kind {
            true => "0x40d, set by the kind just picked: the highest key the damper reaches",
            false => "0x40d: the highest key the damper reaches; `none` damps every key",
        };
        field(ui, "Keys ring on above", hint, |ui| {
            if let Some(key) = damper_picker(ui, held) {
                plan.damper_top = (key != facts.damper_top).then_some(key);
            }
        });
        field(
            ui,
            "Kind",
            "0x18: the instrument files the library under it. It does not change the \
             sound; picking one only sets the default damper limit",
            |ui| {
                let held = plan.kind.map_or(facts.kind, |kind| kind.code());
                let mut picked = Kind::from_code(held);
                egui::ComboBox::from_id_salt("piano_kind")
                    .selected_text(kind_name(held))
                    .show_ui(ui, |ui| {
                        for kind in Kind::ALL {
                            ui.selectable_value(&mut picked, Some(kind), kind_name(kind.code()));
                        }
                    });
                let Some(kind) = picked.filter(|kind| kind.code() != held) else {
                    return;
                };
                if plan.damper_top.is_none() {
                    let top = kind.damper_top();
                    plan.damper_top = (top != facts.damper_top).then_some(top);
                }
                plan.kind = (kind.code() != facts.kind).then_some(kind);
            },
        );
    });
}

/// The damper limit as one control: a key, or `none` for a limit past the last key,
/// which damps every key.
fn damper_picker(ui: &mut egui::Ui, top: u8) -> Option<u8> {
    let mut value = f64::from(top.min(ALL_KEYS_DAMPED));
    let response = ui.push_id("piano_damper", |ui| {
        ui.add(
            egui::DragValue::new(&mut value)
                .range(0.0..=f64::from(ALL_KEYS_DAMPED))
                .speed(0.2)
                .custom_formatter(|n, _| match n as u8 > SPAN.high {
                    true => "none".to_string(),
                    false => note::name(n as u8),
                })
                .custom_parser(|text| match text.trim() {
                    "none" | "every" | "-" => Some(f64::from(ALL_KEYS_DAMPED)),
                    text => note::parse(text).ok().map(f64::from),
                }),
        )
    });
    let picked = value.round() as u8;
    (response.inner.changed() && picked != top).then_some(picked)
}

/// One lane per layer: the switch that applies to every root, and one segment per root
/// so a per-root exception shows where it is.
fn lanes(ui: &mut egui::Ui, facts: &Facts, plan: &mut Plan, picked: Option<usize>) {
    const LEFT: f32 = 88.0;
    const RIGHT: f32 = 150.0;
    const SEG_H: f32 = 16.0;
    /// How wide a segment must be before its velocities are worth printing in it.
    const SPAN_W: f32 = 48.0;

    let layers = facts.layers.len();
    // A root missing a layer the file holds answers over the gap it leaves, so the
    // spans are the ones that root's own values give.
    let held: Vec<Vec<(u8, RangeInclusive<u8>)>> = (0..facts.roots.len())
        .map(|index| spans(&root_thresholds(facts, index)))
        .collect();
    let mut thrown: Option<(u8, bool)> = None;
    let mut excepted: Option<(u8, u8, bool)> = None;
    for (rank, layer) in facts.shown_layers() {
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), LANE), egui::Sense::hover());
        let visuals = ui.visuals().clone();
        let on: Vec<bool> = facts
            .roots
            .iter()
            .enumerate()
            .map(|(index, root)| plan.in_range(facts, index) && plan.keeps_layer(root.note, layer))
            .collect();
        let kept_roots = on.iter().filter(|kept| **kept).count();
        let all = kept_roots == facts.roots.len();
        let word = match (kept_roots, all) {
            (0, _) => "drop",
            (_, true) => "keep",
            _ => "partial",
        };
        let ink = match all || kept_roots == 0 {
            true => visuals.weak_text_color(),
            false => app::warn(&visuals),
        };
        if let Some(keep) = lamp(
            ui,
            egui::Rect::from_min_size(
                egui::pos2(rect.left(), rect.center().y - LAMP.y / 2.0),
                LAMP,
            ),
            kept_roots > 0,
            ("lane", layer),
        ) {
            thrown = Some((layer, keep));
        }
        let painter = ui.painter().clone();
        cut(
            &painter,
            rect.left() + LAMP.x + GAP,
            rect.center().y,
            LEFT - LAMP.x - GAP,
            word,
            egui::TextFormat::simple(egui::FontId::proportional(NOTE), ink),
        );

        let lane = egui::Rect::from_min_max(
            egui::pos2(rect.left() + LEFT, rect.center().y - SEG_H / 2.0),
            egui::pos2(rect.right() - RIGHT, rect.center().y + SEG_H / 2.0),
        );
        let step = lane.width() / facts.roots.len().max(1) as f32;
        let pointer = ui.input(|input| input.pointer.interact_pos());
        for (index, root) in facts.roots.iter().enumerate() {
            let seg = egui::Rect::from_min_size(
                egui::pos2(lane.left() + step * index as f32, lane.top()),
                egui::vec2((step - 1.0).max(1.0), SEG_H),
            );
            let kept = on[index];
            match kept {
                true => {
                    painter.rect_filled(
                        seg,
                        RADIUS,
                        match picked == Some(index) {
                            true => visuals.selection.bg_fill,
                            false => visuals.faint_bg_color,
                        },
                    );
                    painter.rect_stroke(
                        seg,
                        RADIUS,
                        egui::Stroke::new(
                            1.0_f32,
                            match picked == Some(index) {
                                true => app::accent(&visuals),
                                false => visuals.widgets.noninteractive.bg_stroke.color,
                            },
                        ),
                        egui::StrokeKind::Inside,
                    );
                }
                false => crate::panel::dashed_rect(
                    &painter,
                    seg,
                    egui::Stroke::new(1.0_f32, app::unlit(&visuals)),
                ),
            }
            let span = held[index]
                .iter()
                .find(|(value, _)| *value == layer)
                .map(|(_, span)| span_text(span))
                .unwrap_or_default();
            if seg.width() >= SPAN_W && !span.is_empty() {
                cut(
                    &painter,
                    seg.left() + 4.0,
                    seg.center().y,
                    seg.width() - 8.0,
                    &span,
                    egui::TextFormat::simple(
                        egui::FontId::monospace(MICRO),
                        match kept {
                            true => visuals.weak_text_color(),
                            false => app::unlit(&visuals),
                        },
                    ),
                );
            }
            if !pointer.is_some_and(|at| seg.contains(at)) {
                continue;
            }
            let mut said = format!(
                "{} on {} — {} · {}",
                layer_name(rank, layers),
                note::name(root.note),
                match kept {
                    true => "kept · click to drop",
                    false => "dropped · click to keep",
                },
                room::measure(cell_bytes(facts, None, |cell| cell.root == index
                    && cell.layer == layer)),
            );
            if !span.is_empty() {
                said.push_str(&format!(" · {span}"));
            }
            if let Some(units) = segment_trim(facts, plan, index, layer) {
                said.push_str(&format!(" · trim {}", trim_text(facts.version, units)));
            }
            let response = ui
                .interact(
                    seg,
                    ui.id().with(("segment", layer, root.note)),
                    egui::Sense::click(),
                )
                .on_hover_text(said);
            if response.clicked() {
                excepted = Some((root.note, layer, !kept));
            }
        }

        let kept = cell_bytes(facts, Some(plan), |cell| cell.layer == layer);
        let held = cell_bytes(facts, None, |cell| cell.layer == layer);
        figure(
            &painter,
            rect.right(),
            rect.center().y,
            &match kept == held {
                true => format!("{} · {}", layer_name(rank, layers), room::measure(held)),
                false => format!(
                    "{} · {} of {}",
                    layer_name(rank, layers),
                    room::measure(kept),
                    room::measure(held)
                ),
            },
            egui::FontId::monospace(10.0),
            match kept == held {
                true => app::caption(&visuals),
                false => app::warn(&visuals),
            },
            false,
        );
        ui.add_space(3.0);
    }
    if let Some((layer, keep)) = thrown {
        plan.switch_layer(layer, keep);
    }
    if let Some((root, layer, keep)) = excepted {
        plan.except(root, layer, keep);
    }
}

/// The layer values one root holds, ascending.
fn root_layers(facts: &Facts, root: usize) -> Vec<u8> {
    let mut values: Vec<u8> = facts
        .cells
        .iter()
        .filter(|cell| cell.root == root)
        .map(|cell| cell.layer)
        .collect();
    values.sort_unstable();
    values.dedup();
    values
}

/// Each of one root's layer values with the threshold a key selects it at, loudest
/// first. A 6.x key reads the threshold of the root's stroke at that layer in the lowest
/// bank, the one a key sounds; a 5.x key splits between the root's own values.
fn root_thresholds(facts: &Facts, root: usize) -> Vec<(u8, u16)> {
    let layers = root_layers(facts, root);
    match facts.version {
        npno::Version::V5 => every_layer(facts.version, &layers),
        npno::Version::V6 => layers
            .into_iter()
            .map(|layer| {
                let stated = facts
                    .strikes
                    .iter()
                    .filter(|strike| strike.root == root && strike.layer == layer)
                    .min_by_key(|strike| strike.bank)
                    .map_or(0, |strike| strike.threshold);
                (layer, u16::from(stated))
            })
            .collect(),
    }
}

/// Drop every layer one root still keeps: the ones it records whose switch is on. A
/// layer the root has no stroke of has nothing to drop, and one its switch has already
/// dropped needs no exception of its own.
fn drop_root(facts: &Facts, plan: &mut Plan, index: usize) {
    let note = facts.roots[index].note;
    for layer in root_layers(facts, index) {
        plan.except(note, layer, false);
    }
}

/// The trim a stroke is attenuated by under this plan.
fn trim_of(facts: &Facts, plan: &Plan, strike: &Strike) -> i16 {
    let key = (facts.roots[strike.root].note, strike.bank, strike.layer);
    plan.trims.get(&key).copied().unwrap_or(strike.trim)
}

/// The trim a lane's segment reads: one segment covers a root's layer in every bank
/// that records it, and the attack stroke is the one a key sounds.
fn segment_trim(facts: &Facts, plan: &Plan, root: usize, layer: u8) -> Option<i16> {
    facts
        .strikes
        .iter()
        .filter(|strike| strike.root == root && strike.layer == layer)
        .min_by_key(|strike| strike.bank)
        .map(|strike| trim_of(facts, plan, strike))
}

/// The ink for every cell of a row.
///
/// ⚠️ A selected row is one color throughout, warn text included: a row lit by the
/// selection fill and carrying a warning in warn ink reads as two rows.
struct RowInk {
    text: egui::Color32,
    loud: egui::Color32,
    quiet: egui::Color32,
}

fn row_ink(visuals: &egui::Visuals, picked: bool, in_range: bool) -> RowInk {
    match (picked, in_range) {
        (true, _) => RowInk {
            text: visuals.selection.stroke.color,
            loud: visuals.selection.stroke.color,
            quiet: visuals.selection.stroke.color,
        },
        (false, true) => RowInk {
            text: visuals.weak_text_color(),
            loud: app::warn(visuals),
            quiet: app::caption(visuals),
        },
        (false, false) => RowInk {
            text: app::caption(visuals),
            loud: app::caption(visuals),
            quiet: app::caption(visuals),
        },
    }
}

/// How many lamps a root's row carries before the layers are better read in the lanes
/// above it.
const ROW_LAMPS: usize = 6;

/// How far the trim control attenuates, in decibels. A stored trim past it, or below
/// what the format plays, still shows the value the file states.
const TRIM_REACH: f64 = 48.0;

/// The decibels the trim control reaches in a `version` library under `gain` tenths of
/// library gain: from the most a trim boosts, which in 5.x is none, to [`TRIM_REACH`].
fn trim_range(version: npno::Version, gain: i8) -> RangeInclusive<f64> {
    let boost = match version {
        npno::Version::V5 => 0,
        npno::Version::V6 => (npno::V6_MOST_BOOST - i16::from(gain)).max(0),
    };
    -f64::from(boost) / 10.0..=TRIM_REACH
}

/// What a trim of `units` is in a `version` library, as the editor prints it.
fn trim_text(version: npno::Version, units: i16) -> String {
    let decibels = f64::from(units) * version.trim_step();
    match version {
        npno::Version::V5 => format!("{decibels:.0} dB"),
        npno::Version::V6 => format!("{decibels:.1} dB"),
    }
}

/// What a trim unit is worth in a `version` library.
fn trim_unit(version: npno::Version) -> String {
    match version {
        npno::Version::V5 => "+0x34 in the stroke record: 1 dB a unit, and a negative trim \
                              silences the stroke"
            .to_string(),
        npno::Version::V6 => format!(
            "+0x34 in the stroke record: 0.1 dB a unit, and a negative trim boosts the \
             stroke until it and the library gain together reach {}",
            trim_text(version, npno::V6_MOST_BOOST)
        ),
    }
}

/// One row per root: what it answers, which of its layers it keeps, what it costs, and
/// the facts and actions under it when it is open.
fn roots(
    ui: &mut egui::Ui,
    facts: &Facts,
    plan: &mut Plan,
    summary: &Summary,
    view: &mut View,
    audio: &Cache,
    sounding: &[u8],
) -> Option<Ask> {
    table::heads(
        ui,
        table::GRID,
        ["Root", "Answers", "Layers", "Size", ""],
        &[3],
    );

    let mut ask = None;
    let mut clicked: Option<usize> = None;
    let mut excepted: Option<(u8, u8, bool)> = None;
    let mut dropped: Option<usize> = None;
    let layers = facts.shown_layers();
    for (index, root) in facts.roots.iter().enumerate() {
        let line = &summary.roots[index];
        let picked = view.rows.selected == Some(index);
        let open = view.rows.opened(index);
        let in_range = line.in_range;
        let (rect, _) =
            ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), egui::Sense::hover());
        // ⚠️ Before the lamps drawn over it, for the reason [`switch_row`] states.
        let response = ui
            .interact(
                rect,
                ui.id().with(("root_row", root.note)),
                egui::Sense::click(),
            )
            .on_hover_text("one root, its own strokes; the layer index is the file's");
        let visuals = ui.visuals().clone();
        let ink = row_ink(&visuals, picked, in_range);
        let painter = ui.painter().clone();
        if picked {
            painter.rect_filled(rect, 0.0, visuals.selection.bg_fill);
        }
        hairline(ui, rect);
        let middle = rect.center().y;
        let cells = table::columns(rect, table::GRID);
        let left = cells[0].0;
        painter.circle_filled(
            egui::pos2(left + 3.0, middle),
            3.0,
            match in_range {
                true => app::accent(&visuals),
                false => app::unlit(&visuals),
            },
        );
        cut(
            &painter,
            left + 12.0,
            middle,
            cells[0].1 - 12.0,
            &note::name(root.note),
            egui::TextFormat::simple(egui::FontId::new(NAME, app::bold()), ink.text),
        );
        cut(
            &painter,
            cells[1].0,
            middle,
            cells[1].1,
            &line.answers,
            egui::TextFormat::simple(egui::FontId::monospace(11.0), ink.text),
        );

        let mut at = cells[2].0;
        let lamps = layers.len() <= ROW_LAMPS;
        if lamps {
            for (rank, layer) in &layers {
                let kept = in_range && plan.keeps_layer(root.note, *layer);
                if let Some(keep) = lamp(
                    ui,
                    egui::Rect::from_min_size(egui::pos2(at, middle - LAMP.y / 2.0), LAMP),
                    kept,
                    ("root_lamp", root.note, layer),
                ) {
                    excepted = Some((root.note, *layer, keep));
                }
                at += LAMP.x + 2.0;
                at += cut(
                    &painter,
                    at,
                    middle,
                    12.0,
                    &layer_short(*rank, facts.layers.len()),
                    egui::TextFormat::simple(egui::FontId::proportional(MICRO), ink.text),
                )
                .x + GAP;
            }
        }
        let on = layers
            .iter()
            .filter(|(_, layer)| plan.keeps_layer(root.note, *layer))
            .count();
        let said = match (in_range, on == layers.len()) {
            (false, _) => "outside the trimmed range".to_string(),
            (true, false) => format!("{on} of {}", layers.len()),
            (true, true) => String::new(),
        };
        cut(
            &painter,
            at,
            middle,
            cells[2].0 + cells[2].1 - at,
            &said,
            egui::TextFormat::simple(
                egui::FontId::proportional(11.0),
                match in_range {
                    true => ink.loud,
                    false => ink.quiet,
                },
            ),
        );

        let (kept, held) = (line.kept, line.held);
        let right = cells[3].0 + cells[3].1;
        let mono = egui::FontId::monospace(MONO);
        let back = figure(
            &painter,
            right,
            middle,
            &room::measure(kept),
            mono.clone(),
            ink.text,
            false,
        );
        if kept != held {
            figure(
                &painter,
                back - 5.0,
                middle,
                &room::measure(held),
                mono,
                ink.quiet,
                true,
            );
        }
        painted(
            ui,
            match open {
                true => Glyph::ChevronDown,
                false => Glyph::ChevronRight,
            },
            egui::Rect::from_center_size(
                egui::pos2(cells[4].0 + cells[4].1 / 2.0, middle),
                egui::Vec2::splat(12.0),
            ),
            ink.quiet,
        );
        if response.clicked() {
            clicked = Some(index);
        }
        if view.rows.reveal == Some(index) {
            ui.scroll_to_rect(rect, Some(egui::Align::TOP));
        }

        if open {
            if let Some(asked) = open_row(ui, facts, plan, index, &line.runs, audio, sounding) {
                match asked {
                    Opened::Audio(asked) => ask = Some(asked),
                    Opened::Drop => dropped = Some(index),
                }
            }
        }
    }
    view.rows.reveal = None;
    if let Some(index) = clicked {
        view.rows.pick(index, false);
    }
    if let Some((root, layer, keep)) = excepted {
        plan.except(root, layer, keep);
    }
    if let Some(index) = dropped {
        drop_root(facts, plan, index);
    }
    ask
}

/// What an open root's row asked for.
enum Opened {
    Audio(Ask),
    Drop,
}

/// The facts, the waveform and the actions under an open root: what the file says about
/// it, what its loudest kept stroke looks like, and the three things that can be done to
/// it.
fn open_row(
    ui: &mut egui::Ui,
    facts: &Facts,
    plan: &mut Plan,
    index: usize,
    runs: &[(u8, u8)],
    audio: &Cache,
    sounding: &[u8],
) -> Option<Opened> {
    let mut asked = None;
    let root = &facts.roots[index];
    let (low, top) = (
        runs.first().map_or(root.note, |(low, _)| *low),
        runs.last().map_or(root.note, |(_, top)| *top),
    );
    let cents = f32::from(plan.tune(facts, root.note)) * FINE_TUNE_CENTS_PER_UNIT;
    egui::Frame::new()
        .fill(ui.visuals().window_fill)
        .inner_margin(egui::Margin {
            left: table::INDENT as i8,
            right: table::PAD as i8,
            top: 10,
            bottom: 12,
        })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = egui::vec2(20.0, 10.0);
            ui.horizontal_wrapped(|ui| {
                read_only(ui, "Root key", &note::name(root.note), "the recorded note");
                let dragged = "drag the root's boundary on the key map to move it";
                read_only(ui, "Answers from", &note::name(low), dragged);
                read_only(ui, "up to", &note::name(top), dragged);
                read_only(
                    ui,
                    "Channels",
                    facts.channel_word(),
                    "per file, not per stroke",
                );
                read_only(
                    ui,
                    "Fine tune",
                    &format!("{cents:+.1} c"),
                    "edit it with the per-key lane below",
                );
            });
            ui.spacing_mut().item_spacing = egui::vec2(10.0, 6.0);
            let mut strikes: Vec<&Strike> = facts
                .strikes
                .iter()
                .filter(|strike| strike.root == index)
                .collect();
            strikes.sort_by_key(|strike| (strike.bank, strike.layer));
            for strike in strikes {
                let rank = facts
                    .layers
                    .iter()
                    .position(|value| *value == strike.layer)
                    .unwrap_or(0);
                ui.horizontal(|ui| {
                    ui.add_sized(
                        egui::vec2(170.0, LANE),
                        egui::Label::new(
                            egui::RichText::new(format!(
                                "{} · {}",
                                bank_word(strike.bank),
                                layer_name(rank, facts.layers.len())
                            ))
                            .size(NAME)
                            .color(ui.visuals().weak_text_color()),
                        )
                        .halign(egui::Align::LEFT),
                    );
                    let held = trim_of(facts, plan, strike);
                    let step = facts.version.trim_step();
                    let reach = trim_range(facts.version, plan.gain.unwrap_or(facts.gain));
                    let mut decibels = f64::from(held) * step;
                    // ⚠️ `clamp_existing_to_range`: egui otherwise pulls a stored trim
                    // past the bound back to it and reports the change, which would
                    // plan a retrim of a stroke nobody touched.
                    let set = ui.add(
                        egui::DragValue::new(&mut decibels)
                            .range(reach.clone())
                            .clamp_existing_to_range(false)
                            .speed(step.min(0.1))
                            .fixed_decimals(usize::from(step < 1.0))
                            .suffix(" dB"),
                    );
                    let unit = trim_unit(facts.version);
                    let set = match reach.contains(&decibels) {
                        true => set.on_hover_text(unit),
                        false => set.on_hover_text(format!(
                            "{unit}. It holds {held}, outside the {} to {TRIM_REACH} dB this \
                             control sets",
                            reach.start()
                        )),
                    };
                    if set.changed() {
                        let key = (root.note, strike.bank, strike.layer);
                        let picked = (decibels / step).round() as i16;
                        match picked == strike.trim {
                            true => plan.trims.remove(&key),
                            false => plan.trims.insert(key, picked),
                        };
                    }
                    ui.label(
                        egui::RichText::new(match strike.decay {
                            Some(rate) => format!("decay {rate:.1} dB/s"),
                            None => "decay none".to_string(),
                        })
                        .font(egui::FontId::monospace(MONO))
                        .color(app::caption(ui.visuals())),
                    )
                    .on_hover_text("the fourteen coefficients at +0x36, carried as read");
                });
            }
            ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
            ui.horizontal_wrapped(|ui| {
                let playing = sounding.contains(&root.note);
                let (glyph, label) = match playing {
                    true => (Glyph::X, "Stop"),
                    false => (Glyph::AudioLines, "Audition"),
                };
                if sample::action(ui, label, glyph, app::accent(ui.visuals())) {
                    asked = Some(Opened::Audio(Ask::Play(root.note)));
                }
                if sample::action(ui, "Save WAV…", Glyph::Waves, app::caption(ui.visuals())) {
                    asked = Some(Opened::Audio(Ask::Save(root.note)));
                }
                if sample::action(ui, "Drop this root", Glyph::X, app::warn(ui.visuals())) {
                    asked = Some(Opened::Drop);
                }
            });
            let shown = wave(ui, audio, root.note, sounding.contains(&root.note));
            asked = asked.take().or(shown.map(Opened::Audio));
        });
    asked
}

/// The waveform of an open root's loudest kept stroke. An open row shows one, so opening
/// it asks for the decode, and because the cache remembers a refusal it asks once per
/// stroke.
fn wave(ui: &mut egui::Ui, audio: &Cache, root: u8, playing: bool) -> Option<Ask> {
    match audio.shape(root) {
        Some(Ok(envelope)) => {
            sample::waveform(ui, envelope, playing);
            None
        }
        Some(Err(why)) => {
            ui.label(
                egui::RichText::new(format!("not decoded: {why}"))
                    .size(NAME)
                    .color(app::bad(ui.visuals())),
            );
            None
        }
        None => {
            // The decode lands after this frame, and nothing else would request the frame
            // that draws it.
            ui.ctx().request_repaint();
            sample::reading(ui, "reading the stroke…");
            Some(Ask::Show(root))
        }
    }
}

/// The tune, in cents, that the lane draws at full deflection.
const TUNE_CENTS: i32 = 25;

/// A tune in file units as a fraction of the lane's reach, and back.
///
/// The file stores units and the lane shows cents, so these two conversions are the
/// only place that knows which is which.
fn reach(units: i8) -> f32 {
    f32::from(units) * FINE_TUNE_CENTS_PER_UNIT / TUNE_CENTS as f32
}

fn units(reach: f32) -> i8 {
    let units = (reach * TUNE_CENTS as f32 / FINE_TUNE_CENTS_PER_UNIT).round();
    units.clamp(f32::from(i8::MIN), f32::from(i8::MAX)) as i8
}

/// The fine tune lane: one bar per key, drawn over by a drag across it.
fn per_key(ui: &mut egui::Ui, facts: &Facts, plan: &mut Plan, view: &mut View) {
    let values: Vec<f32> = (SPAN.low..=SPAN.high)
        .map(|key| reach(plan.tune(facts, key)))
        .collect();
    let edited: Vec<bool> = (SPAN.low..=SPAN.high)
        .map(|key| plan.tune(facts, key) != facts.tune(key))
        .collect();
    let painted_keys = sample::lane_row(
        ui,
        "Fine tune",
        "fine_tune",
        SPAN,
        &values,
        &edited,
        Scale::Cents(TUNE_CENTS),
    );
    for (key, reach) in painted_keys {
        let units = units(reach);
        match units == facts.tune(key) {
            true => plan.fine_tune.remove(&key),
            false => plan.fine_tune.insert(key, units),
        };
    }

    ui.add_space(8.0);
    if !sample::fold(ui, &mut view.key_table, "Show the 128-key fine tune table") {
        return;
    }
    egui::Frame::new()
        .fill(ui.visuals().window_fill)
        .stroke(egui::Stroke::new(
            1.0_f32,
            ui.visuals().widgets.noninteractive.bg_stroke.color,
        ))
        .corner_radius(RADIUS)
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            egui::Grid::new("piano_key_table")
                .num_columns(8)
                .spacing(egui::vec2(18.0, 0.0))
                .show(ui, |ui| {
                    for key in 0..npno::NOTES as u8 {
                        let units = plan.tune(facts, key);
                        let cents = f32::from(units) * FINE_TUNE_CENTS_PER_UNIT;
                        ui.label(
                            egui::RichText::new(note::name(key))
                                .font(egui::FontId::monospace(MONO))
                                .color(ui.visuals().weak_text_color()),
                        );
                        ui.label(
                            egui::RichText::new(format!("{cents:+.1} c"))
                                .font(egui::FontId::monospace(MONO))
                                .color(match units == 0 {
                                    true => app::caption(ui.visuals()),
                                    false => ui.visuals().text_color(),
                                }),
                        );
                        if key % 4 == 3 {
                            ui.end_row();
                        }
                    }
                });
        });
}

impl State {
    /// The Basic face under the key map: what is kept, which layers, which roots, and
    /// the per-key tune.
    pub fn ui(&mut self, ui: &mut egui::Ui, sounding: &[u8]) -> Option<Ask> {
        self.summarize();
        let id = self.open.as_ref()?.id;
        let saying =
            self.job
                .as_ref()
                .filter(|job| job.id == id)
                .map(|job| match job.job.progress() {
                    said if said.is_empty() => "applying…".to_string(),
                    said => said,
                });
        let State {
            open,
            draft,
            summary,
            view,
            audio,
            free,
            ..
        } = self;
        let facts = match &open.as_ref()?.facts {
            Ok(facts) => facts,
            Err(why) => {
                ui.label(egui::RichText::new(why).color(app::bad(ui.visuals())));
                return None;
            }
        };
        let summary = summary.as_ref()?;
        let free = *free;

        let kept = summary.kept;
        let (badge, ink) = match (&saying, free) {
            (Some(saying), _) => (saying.clone(), app::caption(ui.visuals())),
            (None, Some(free)) if kept > free => (
                format!("{} over", room::measure(kept - free)),
                app::warn(ui.visuals()),
            ),
            (None, Some(free)) => (
                format!("fits · {} to spare", room::measure(free - kept)),
                app::good(ui.visuals()),
            ),
            (None, None) => (
                "no free piano memory reported".to_string(),
                app::caption(ui.visuals()),
            ),
        };
        controls::heading(
            ui,
            "Trim to fit",
            "what is kept, against what the instrument has free",
            Some((&badge, ink)),
        );
        let width = ui.available_width();
        let wide = width >= 640.0;
        let wide_column = match wide {
            true => (width - PAD * 2.0 - 24.0) / 2.0,
            false => width - PAD * 2.0,
        };
        match wide {
            true => {
                ui.horizontal_top(|ui| {
                    ui.add_space(PAD);
                    column(ui, wide_column, |ui| switches(ui, facts, draft, summary));
                    ui.add_space(24.0);
                    column(ui, wide_column, |ui| meter(ui, facts, draft, summary));
                });
            }
            false => {
                ui.horizontal_top(|ui| {
                    ui.add_space(PAD);
                    column(ui, wide_column, |ui| {
                        switches(ui, facts, draft, summary);
                        ui.add_space(10.0);
                        meter(ui, facts, draft, summary);
                    });
                });
            }
        }
        ui.add_space(12.0);

        controls::heading(
            ui,
            "Playback",
            "what the instrument applies over every stroke",
            None,
        );
        ui.horizontal_top(|ui| {
            ui.add_space(PAD);
            column(ui, width - PAD * 2.0, |ui| playback(ui, facts, draft));
        });
        ui.add_space(12.0);

        controls::heading(
            ui,
            "Velocity layers",
            &format!(
                "the switch applies to every root; a segment is one root, and clicking it \
                 drops that layer for that root only. Velocities are an Electro 5's at KBD \
                 Touch {KBD_TOUCH}; a program set higher reaches each layer with a softer note"
            ),
            None,
        );
        ui.horizontal_top(|ui| {
            ui.add_space(PAD);
            column(ui, width - PAD * 2.0, |ui| {
                lanes(ui, facts, draft, view.rows.selected)
            });
        });
        ui.add_space(12.0);

        controls::heading(
            ui,
            "Roots",
            "each root keeps or drops its own layers",
            Some((
                &format!("{} roots", facts.roots.len()),
                app::caption(ui.visuals()),
            )),
        );
        let ask = roots(ui, facts, draft, summary, view, audio, sounding);
        ui.add_space(12.0);

        controls::heading(
            ui,
            "Per key",
            "drag across a lane to draw values; the table below edits one key at a time",
            None,
        );
        ui.horizontal_top(|ui| {
            ui.add_space(PAD);
            column(ui, width - PAD * 2.0, |ui| per_key(ui, facts, draft, view));
        });
        ui.add_space(12.0);
        ask
    }

    /// What the file says about itself, above the container record every document has.
    pub fn meta(&mut self, ui: &mut egui::Ui) {
        let Some(facts) = self.facts() else {
            return;
        };
        let fact = |key, value, note| Fact { key, value, note };
        capability::about(
            ui,
            &[
                fact(
                    "Format",
                    format!("npno {}", facts.version),
                    "a piano library, in piano format 5.x or 6.x",
                ),
                fact(
                    "Stream version",
                    format!("{:#05x}", facts.stream),
                    "which decides the capability struct",
                ),
                fact("Size", room::measure(facts.total), "before any trim"),
                fact(
                    "Name",
                    format!("{}#{}", facts.name, facts.variant),
                    "Name#Variant at 0x1c",
                ),
                fact("Channels", facts.channel_word().to_string(), "per file"),
                fact(
                    "Strokes",
                    format!("{} in {} roots", facts.strokes, facts.roots.len()),
                    "one recorded note each",
                ),
                fact(
                    "Keys answered",
                    format!("{} of 128", facts.covered.len()),
                    "the key map at 0x8c",
                ),
                fact("Kind", kind_name(facts.kind), "0x18"),
                fact(
                    "Gain",
                    format!("{:+.1} dB", f32::from(facts.gain) / 10.0),
                    "0x40c, tenths of a decibel",
                ),
            ],
        );
        ui.add_space(10.0);
        ui.horizontal_top(|ui| {
            ui.add_space(PAD);
            ui.spacing_mut().item_spacing.x = 7.0;
            icon(ui, Glyph::CircleCheck, 12.0, app::good(ui.visuals()));
            ui.label(
                egui::RichText::new(
                    "Byte-exact: the stroke directory and audio are written back \
                     unchanged. A trim re-lays the directory and every audio offset, and \
                     the container recomputes its checksum.",
                )
                .size(11.0)
                .color(ui.visuals().weak_text_color()),
            );
        });
        ui.add_space(10.0);
    }

    /// The Advanced face: what this format holds, and where the edited fields land.
    pub fn advanced(&mut self, ui: &mut egui::Ui) {
        if self.facts().is_none() {
            return;
        }
        capability::table(ui, &CAPABILITIES);
        capability::offsets(ui, &offsets());
    }
}

/// What a piano library holds, and how far this editor can change each part.
const CAPABILITIES: Stands = [
    (Cap::Editable, "Name#Variant at 0x1c"),
    (Cap::Absent, "no category in a piano library"),
    (
        Cap::Editable,
        "a root per key at 0x8c; the boundaries are dragged on the key map",
    ),
    (Cap::Editable, "per root; the index is the file's"),
    (
        Cap::Editable,
        "signed trim per stroke at +0x34; fine tune per key at 0x18c",
    ),
    (Cap::Editable, "128 × fine tune at 0x18c"),
    (Cap::Editable, "0x40c, signed tenths of a dB"),
    (
        Cap::ReadOnly,
        "start and length at +0x1c, carried unchanged; a WAV's loop sets them in a build",
    ),
    (
        Cap::ReadOnly,
        "the fade at +0x2e and the ladder at +0x36, carried as read",
    ),
    (Cap::Editable, "bank 2: drop or keep"),
    (Cap::Editable, "bank 1: what the Small library leaves out"),
    (Cap::Absent, "panel-side: acoustics, touch"),
    (Cap::ReadOnly, "per file"),
    (
        Cap::Editable,
        "File › New › Piano library (.npno)… builds one from WAVs; a template is optional",
    ),
    (Cap::Editable, "strokes are self-contained"),
    (Cap::Editable, "one stroke at a time, on request"),
    (Cap::Editable, "banks, layers, range"),
    (Cap::Editable, "into the instrument's piano library"),
    (
        Cap::Verified,
        "directory and audio re-laid, checksum recomputed",
    ),
];

/// Where the fields this editor writes land in the body.
fn offsets() -> Vec<Offset> {
    vec![
        Offset {
            at: "body 0x04".to_string(),
            holds: "u16".to_string(),
            note: "stream version — the offsets below are pinned to it",
        },
        Offset {
            at: "body 0x1c".to_string(),
            holds: "Name#Variant".to_string(),
            note: "32 bytes, NUL-padded; patched on rename",
        },
        Offset {
            at: "body 0x8c".to_string(),
            holds: "128 entries".to_string(),
            note: "the root that plays each key; 0xFF where the library covers nothing",
        },
        Offset {
            at: "body 0x18c".to_string(),
            holds: "128 × i8".to_string(),
            note: "fine tune, 0.7 cents a unit",
        },
        Offset {
            at: "body 0x18".to_string(),
            holds: "u8".to_string(),
            note: "the kind of instrument the library is filed under",
        },
        Offset {
            at: "body 0x40c".to_string(),
            holds: "i8".to_string(),
            note: "a gain over the whole library, in tenths of a decibel",
        },
        Offset {
            at: "body 0x40d".to_string(),
            holds: "u8".to_string(),
            note: "the highest key damped at note-off; keys above it ring on",
        },
        Offset {
            at: "record +0x34".to_string(),
            holds: "i16".to_string(),
            note: "trim per stroke in the directory at 0x732, 118 bytes a record",
        },
    ]
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use nord_format::formats::npno::synthetic::{take, Build};
    use nord_usb::wire::Status;

    use super::*;
    use crate::device::{pretend_allocation_unit, Device};
    use crate::log::Log;
    use crate::testing;
    use crate::workspace::{Fresh, Origin, Workspace};

    /// The roots the test library records, and the layer values it spreads them over.
    const ROOTS: [u8; 3] = [48, 60, 72];
    const LAYERS: [u8; 3] = [0, 30, 60];

    /// A library shaped like a small vendor one: three roots of three attack layers,
    /// one of them also carrying a pedal-resonance and a release stroke, and a map that
    /// answers every key from A0 to C8.
    ///
    /// Each stroke has a different block count, so a figure read from the wrong stroke
    /// comes out wrong.
    fn built() -> Build {
        let mut takes = Vec::new();
        for (index, root) in ROOTS.into_iter().enumerate() {
            for (rank, layer) in LAYERS.into_iter().enumerate() {
                let louder = rank.checked_sub(1).map(|louder| LAYERS[louder]);
                takes.push(
                    take(root, Bank::Attack, layer, (8 - rank * 2 + index) as u16)
                        .threshold(npno::Version::V6.threshold(louder, layer) as u8),
                );
            }
            if root == 60 {
                takes.push(take(root, Bank::Resonance, 0, 5));
                takes.push(take(root, Bank::Release, 0, 3));
            }
        }
        let map = (SPAN.low..=SPAN.high)
            .map(|key| {
                let root = ROOTS
                    .into_iter()
                    .min_by_key(|root| root.abs_diff(key))
                    .expect("three roots");
                (key, root)
            })
            .collect();
        Build {
            version: 0x464,
            channels: 1,
            takes,
            map,
        }
    }

    fn bytes() -> Vec<u8> {
        built().bytes().expect("the builder lays out a library")
    }

    fn facts() -> Facts {
        Facts::of(&bytes()).expect("it reads")
    }

    /// The test library with every switch still on.
    fn plan() -> Plan {
        Plan::default()
    }

    #[test]
    fn a_plan_that_drops_nothing_rebuilds_the_bytes_it_was_saved_as() {
        let saved = bytes();
        assert_eq!(rebuild(&saved, &plan()).unwrap(), saved);
    }

    /// The release bank is its own set of strokes: dropping it removes only those and
    /// leaves every key answering the root it did.
    #[test]
    fn dropping_the_release_bank_takes_its_strokes_and_uncovers_no_key() {
        let saved = bytes();
        let facts = facts();
        let mut plan = plan();
        plan.switch_bank(Bank::Release, false);

        let made = rebuild(&saved, &plan).unwrap();
        let entity = nord_format::from_stream(&mut Cursor::new(&made)).unwrap();
        let library = piano(&entity).unwrap().library().unwrap();
        assert_eq!(library.strokes().len(), facts.strokes - 1);
        assert!(
            library
                .strokes()
                .iter()
                .all(|stroke| stroke.bank() != Some(Bank::Release)),
            "a release stroke survived the drop"
        );
        let was = nord_format::from_stream(&mut Cursor::new(&saved)).unwrap();
        assert_eq!(
            library.key_map(),
            piano(&was).unwrap().library().unwrap().key_map(),
            "the release bank answers no key of its own"
        );
        assert_eq!(
            kept_bytes(&facts, &plan),
            facts.total - cell_bytes(&facts, None, |cell| cell.bank == Some(Bank::Release))
        );
    }

    /// A per-root exception, which no named transform expresses, takes one layer off one
    /// root and leaves every other stroke where it was.
    #[test]
    fn a_per_root_layer_drop_leaves_every_other_stroke_where_it_was() {
        let saved = bytes();
        let before = nord_format::from_stream(&mut Cursor::new(&saved)).unwrap();
        let before = piano(&before).unwrap().library().unwrap();

        let mut plan = plan();
        plan.roots.insert((60, LAYERS[1]), false);
        let made = rebuild(&saved, &plan).unwrap();
        let after = nord_format::from_stream(&mut Cursor::new(&made)).unwrap();
        let after = piano(&after).unwrap().library().unwrap();

        assert_eq!(after.strokes().len(), before.strokes().len() - 1);
        let kept: Vec<(u8, u8, u8)> = before
            .strokes()
            .iter()
            .filter(|stroke| !(stroke.root == 60 && stroke.layer() == LAYERS[1]))
            .map(|stroke| (stroke.root, stroke.bank_code(), stroke.layer()))
            .collect();
        let left: Vec<(u8, u8, u8)> = after
            .strokes()
            .iter()
            .map(|stroke| (stroke.root, stroke.bank_code(), stroke.layer()))
            .collect();
        assert_eq!(left, kept);
        for (was, is) in before
            .strokes()
            .iter()
            .filter(|stroke| !(stroke.root == 60 && stroke.layer() == LAYERS[1]))
            .zip(after.strokes())
        {
            assert_eq!(
                was.audio(),
                is.audio(),
                "a span moved with its bytes changed"
            );
        }
        assert_eq!(
            after.key_root(60).unwrap(),
            Some(60),
            "root 60 still has layers, so its keys still answer"
        );
    }

    /// The name is a field in the prefix: writing it moves the bytes it owns and the
    /// container's checksum, and nothing else.
    #[test]
    fn renaming_a_library_changes_the_name_bytes_and_nothing_else() {
        let saved = bytes();
        let mut plan = plan();
        plan.name = Some("Wurly 200A".to_string());
        let made = rebuild(&saved, &plan).unwrap();

        assert_eq!(made.len(), saved.len(), "a rename moves no audio");
        let moved: Vec<usize> = (0..saved.len())
            .filter(|at| saved[*at] != made[*at])
            .collect();
        assert!(!moved.is_empty(), "the name did not land");
        let entity = nord_format::from_stream(&mut Cursor::new(&made)).unwrap();
        let library = piano(&entity).unwrap().library().unwrap();
        assert_eq!(library.name(), ("Wurly 200A".into(), "Variant".into()));

        let body_at = saved
            .windows(4)
            .position(|word| word == b"CNSP")
            .expect("a CNSP body");
        let body_len = library.body_len().unwrap();
        for at in &moved {
            // `Name#Variant` at body 0x1c, and on this stream the long name at 0x3c.
            // Anything outside the body is the container's own checksum.
            let inside = at.checked_sub(body_at).filter(|at| *at < body_len);
            if let Some(at) = inside {
                assert!(
                    (0x1c..0x5c).contains(&at),
                    "body byte {at:#x} is outside the name fields",
                );
            }
        }
    }

    /// A master switch applies to every root, so throwing it clears that layer's
    /// per-root exceptions.
    #[test]
    fn a_master_switch_clears_the_per_root_exceptions_of_its_layer() {
        let mut plan = plan();
        plan.roots.insert((60, LAYERS[0]), false);
        plan.roots.insert((60, LAYERS[1]), false);
        assert!(!plan.keeps_layer(60, LAYERS[0]));

        plan.switch_layer(LAYERS[0], false);
        assert!(
            !plan.keeps_layer(48, LAYERS[0]),
            "the switch applies to every root"
        );
        plan.switch_layer(LAYERS[0], true);
        assert!(
            plan.keeps_layer(60, LAYERS[0]),
            "turning it back on does not restore the cleared exception"
        );
        assert!(
            !plan.keeps_layer(60, LAYERS[1]),
            "another layer's exception is untouched"
        );
    }

    /// A segment clicked off and back on is no edit: an exception that agrees with its
    /// switch is dropped, so nothing is left for a save to lay the library out for.
    #[test]
    fn a_per_root_exception_put_back_leaves_the_plan_empty() {
        let mut plan = plan();
        plan.except(ROOTS[1], LAYERS[0], false);
        assert!(!plan.keeps_layer(ROOTS[1], LAYERS[0]));
        assert!(!plan.is_empty());

        plan.except(ROOTS[1], LAYERS[0], true);
        assert!(plan.is_empty(), "{plan:?}");

        // Under a switch that is off it is the other way around: keeping the layer is
        // the exception, and dropping it again only repeats the switch.
        plan.switch_layer(LAYERS[0], false);
        plan.except(ROOTS[1], LAYERS[0], false);
        assert!(plan.roots.is_empty(), "the switch already drops it");
        plan.except(ROOTS[1], LAYERS[0], true);
        assert_eq!(plan.roots.get(&(ROOTS[1], LAYERS[0])), Some(&true));
    }

    /// Dropping a root takes the layers it records whose switch is still on, and the
    /// master switches override every exception it left.
    #[test]
    fn dropping_a_root_excepts_only_the_layers_its_switch_still_keeps() {
        let facts = facts();
        let mut plan = plan();
        plan.switch_layer(LAYERS[0], false);
        drop_root(&facts, &mut plan, 1);

        let excepted: Vec<(u8, u8)> = plan.roots.keys().copied().collect();
        assert_eq!(
            excepted,
            [(ROOTS[1], LAYERS[1]), (ROOTS[1], LAYERS[2])],
            "the layer its switch already dropped needs no exception",
        );
        assert!(
            plan.keeps_layer(ROOTS[0], LAYERS[1]),
            "and no other root moved"
        );

        for layer in LAYERS {
            plan.switch_layer(layer, false);
        }
        for layer in LAYERS {
            plan.switch_layer(layer, true);
        }
        assert!(plan.is_empty(), "{plan:?}");
    }

    /// A plan that would leave the library with nothing to play is refused, and the
    /// rebuild says so rather than writing an empty directory.
    #[test]
    fn a_plan_that_would_leave_no_strokes_at_all_is_refused() {
        let saved = bytes();
        let mut plan = plan();
        for layer in LAYERS {
            plan.switch_layer(layer, false);
        }
        let refused = rebuild(&saved, &plan).unwrap_err();
        assert!(refused.contains("no strokes at all"), "{refused}");
    }

    #[test]
    fn a_body_that_is_no_piano_library_is_refused_before_anything_is_written() {
        let mut plan = plan();
        plan.name = Some("Wurly 200A".to_string());
        let refused = rebuild(&Fresh::SetList.bytes().unwrap(), &plan);
        assert!(refused.is_err(), "a set list is not a piano library");
    }

    // Where the piano document writes, as the Advanced face states the offsets.
    const KIND_AT: usize = 0x18;
    const KEY_MAP_AT: usize = 0x8c;
    const GAIN_AT: usize = 0x40c;
    const DAMPER_TOP_AT: usize = 0x40d;
    const DIRECTORY_AT: usize = 0x732;
    const REC_TRIM: usize = 0x34;

    /// How long the file a plan makes comes out, and the body offsets it moves. Anything
    /// outside the body is the container's own checksum, which every write moves.
    fn moved(saved: &[u8], plan: &Plan) -> (usize, Vec<usize>) {
        let base = rebuild(saved, &Plan::default()).unwrap();
        let made = rebuild(saved, plan).unwrap();
        let body_at = saved
            .windows(4)
            .position(|word| word == b"CNSP")
            .expect("a CNSP body");
        let entity = nord_format::from_stream(&mut Cursor::new(&base)).unwrap();
        let body_len = piano(&entity)
            .unwrap()
            .library()
            .unwrap()
            .body_len()
            .unwrap();
        let offsets = (0..base.len())
            .filter(|at| base[*at] != made[*at])
            .filter_map(|at| at.checked_sub(body_at).filter(|at| *at < body_len))
            .collect();
        (made.len(), offsets)
    }

    /// Each of these is one field of the prefix or of a stroke's record: it writes the
    /// bytes it names, and it re-lays no audio.
    #[test]
    fn each_playback_field_writes_only_the_byte_it_names() {
        let saved = bytes();
        let whole = saved.len();

        let mut gained = plan();
        gained.gain = Some(-20);
        assert_eq!(moved(&saved, &gained), (whole, vec![GAIN_AT]));

        let mut damped = plan();
        damped.damper_top = Some(90);
        assert_eq!(moved(&saved, &damped), (whole, vec![DAMPER_TOP_AT]));

        let mut filed = plan();
        filed.kind = Some(Kind::Wurlitzer);
        assert_eq!(moved(&saved, &filed), (whole, vec![KIND_AT]));

        let mut routed = plan();
        routed.key_roots.insert(60, Some(ROOTS[0]));
        assert_eq!(moved(&saved, &routed), (whole, vec![KEY_MAP_AT + 60]));

        // The trim is two bytes in the record of the stroke it names: the first record,
        // which is the lowest root's loudest attack.
        let mut trimmed = plan();
        trimmed
            .trims
            .insert((ROOTS[0], Bank::Attack.code(), LAYERS[0]), 6);
        assert_eq!(
            moved(&saved, &trimmed),
            (whole, vec![DIRECTORY_AT + REC_TRIM + 1])
        );
    }

    /// A trim names the stroke it belongs to, not the place in the directory that
    /// stroke sat at: dropping a layer moves every record after it, and the trim has to
    /// move with its own.
    #[test]
    fn a_trim_lands_on_its_own_stroke_after_another_layer_is_dropped() {
        let saved = bytes();
        let mut plan = plan();
        let wanted = (ROOTS[1], Bank::Attack.code(), LAYERS[2]);
        plan.trims.insert(wanted, 9);
        plan.switch_layer(LAYERS[0], false);

        let made = rebuild(&saved, &plan).unwrap();
        let entity = nord_format::from_stream(&mut Cursor::new(&made)).unwrap();
        let library = piano(&entity).unwrap().library().unwrap();
        for stroke in library.strokes() {
            let held = (stroke.root, stroke.bank_code(), stroke.layer());
            assert_eq!(
                stroke.trim(),
                match held == wanted {
                    true => 9,
                    false => 0,
                },
                "{stroke:?}"
            );
        }
    }

    /// The map is written before anything is dropped, so a route the library cannot
    /// play is the format's own refusal rather than a silently uncovered key.
    #[test]
    fn a_route_to_a_root_the_directory_does_not_record_is_refused_in_the_formats_words() {
        let saved = bytes();
        let mut plan = plan();
        plan.key_roots.insert(60, Some(100));
        let refused = rebuild(&saved, &plan).unwrap_err();
        assert!(refused.contains("root 100"), "{refused}");

        // A route to a root a later drop takes away is not refused: the drop uncovers
        // the key, as dropping a root does.
        let mut dropped = plan.clone();
        dropped.key_roots.insert(60, Some(ROOTS[0]));
        for layer in LAYERS {
            dropped.roots.insert((ROOTS[0], layer), false);
        }
        let made = rebuild(&saved, &dropped).unwrap();
        let entity = nord_format::from_stream(&mut Cursor::new(&made)).unwrap();
        let library = piano(&entity).unwrap().library().unwrap();
        assert_eq!(library.key_root(60).unwrap(), None);
    }

    /// Dragging the boundary between two roots moves the keys across it, and the map,
    /// the coverage and what a struck key sounds all read the plan rather than the file.
    #[test]
    fn a_dragged_root_boundary_moves_the_keys_across_it() {
        let facts = facts();
        let spread = |plan: &Plan| -> Vec<(u8, u8)> {
            (0..facts.roots.len())
                .flat_map(|index| runs(&plan.keys_of(&facts, index)))
                .collect()
        };
        let was = spread(&plan());
        assert_eq!(was, [(SPAN.low, 54), (55, 66), (67, SPAN.high)]);

        let mut moved = plan();
        let now = keys::boundary(&was, SPAN, 0, keys::Edge::Top, 57);
        reroute(&facts, &mut moved, &[0, 1, 2], &was, &now);
        assert_eq!(spread(&moved), [(SPAN.low, 57), (58, 66), (67, SPAN.high)]);
        assert!(
            status(&facts, &moved, 56).1.contains("root C3"),
            "the keys moved with the boundary"
        );
        assert!(
            Summary::of(&facts, &moved, None).silent.is_empty(),
            "and none fell silent"
        );
        assert_eq!(
            rebuild(&bytes(), &moved).unwrap().len(),
            bytes().len(),
            "a remap moves no audio"
        );

        // The outer end has no root to share with, so it uncovers keys instead.
        let mut cut = plan();
        let now = keys::boundary(&was, SPAN, 2, keys::Edge::Top, 100);
        reroute(&facts, &mut cut, &[0, 1, 2], &was, &now);
        assert_eq!(Summary::of(&facts, &cut, None).silent, [(101, SPAN.high)]);
        assert!(!status(&facts, &cut, 105).0);
    }

    /// A 6.x key sounds the softest layer whose threshold its velocity reaches, and
    /// layers stating one threshold leave only the softest of them sounding.
    #[test]
    fn a_6_x_layer_answers_the_velocities_its_threshold_reaches() {
        let v6 = npno::Version::V6;
        assert_eq!(
            spans(&every_layer(v6, &[0, 68, 135])),
            [(0, 97..=127), (68, 57..=96), (135, 1..=56)]
        );
        let flat = spans(&[(0, 0), (30, 0)]);
        assert!(flat[0].1.is_empty(), "{flat:?}");
        assert_eq!(flat[1], (30, 1..=127));
    }

    /// A 5.x key splits a root's layers midway between their values, on a scale five
    /// times coarser than 6.x's, so each value answers from that split down to the next.
    #[test]
    fn a_5_x_layer_value_answers_from_halfway_to_the_louder_one() {
        let v5 = |values: &[u8]| spans(&every_layer(npno::Version::V5, values));
        assert_eq!(v5(&[0]), [(0, 1..=127)]);
        assert_eq!(
            v5(&[0, 6, 12]),
            [(0, 107..=127), (6, 90..=106), (12, 1..=89)]
        );

        // 82 is past the reach of every velocity a key can send, so nothing reaches it.
        let reach = v5(&[0, 82]);
        assert_eq!(reach[0], (0, 1..=127));
        assert!(reach[1].1.is_empty(), "{:?}", reach[1]);
        assert_eq!(span_text(&reach[1].1), "no velocity");
        assert_eq!(span_text(&reach[0].1), "v 1–127");
    }

    /// The stroke's line reads the ladder as the rate it decays at on its own root,
    /// which plays entry 1. Unity applies nothing at all.
    #[test]
    fn an_applied_decay_reads_as_the_rate_its_ladder_states_on_the_root() {
        let unity = [npno::LADDER_UNITY; npno::DECAYS];
        assert_eq!(decay_rate(&unity), None);

        let mut ladder = unity;
        ladder[0] = npno::LADDER_UNITY - 1059;
        ladder[1] = npno::LADDER_UNITY - 1000;
        let rate = decay_rate(&ladder).expect("an entry below unity applies something");
        // 1000 × 0.024 = 24.0 dB a second.
        assert!((rate - 24.0).abs() < 0.01, "{rate}");
    }

    /// Every figure the trim section prints comes off the strokes' own byte lengths,
    /// and the file is the scale: a plan that drops nothing keeps all of it.
    #[test]
    fn kept_bytes_is_the_file_less_the_audio_the_plan_drops() {
        let facts = facts();
        let mut plan = plan();
        assert_eq!(kept_bytes(&facts, &plan), facts.total);

        let softest = *LAYERS.last().unwrap();
        let layer = cell_bytes(&facts, None, |cell| cell.layer == softest);
        assert!(layer > 0);
        plan.switch_layer(softest, false);
        assert_eq!(kept_bytes(&facts, &plan), facts.total - layer);

        // And the rebuilt file is no larger than what the arithmetic promised: the
        // directory loses a record per stroke as well.
        let made = rebuild(&bytes(), &plan).unwrap();
        assert!(
            made.len() as u64 <= kept_bytes(&facts, &plan),
            "{} against {}",
            made.len(),
            kept_bytes(&facts, &plan)
        );
    }

    /// A range cut drops whole roots, and a root keeping one key keeps every stroke it
    /// has.
    #[test]
    fn a_range_cut_costs_the_roots_it_leaves_no_key_to_answer() {
        let facts = facts();
        let mut plan = plan();
        plan.range = Some(55..=108);
        assert!(!plan.in_range(&facts, 0), "root 48 answers nothing now");
        assert!(plan.in_range(&facts, 1));
        assert_eq!(
            kept_bytes(&facts, &plan),
            facts.total - cell_bytes(&facts, None, |cell| cell.root == 0)
        );
        assert!(Summary::of(&facts, &plan, None)
            .covered
            .iter()
            .all(|key| *key >= 55));
    }

    /// The sentence names the smallest set of switches still on that clears the
    /// overage, and never one that is already off.
    #[test]
    fn the_cheapest_cut_is_the_smallest_set_of_switches_that_clears_the_overage() {
        let facts = facts();
        let plan = plan();
        let release = cell_bytes(&facts, None, |cell| cell.bank == Some(Bank::Release));
        let resonance = cell_bytes(&facts, None, |cell| cell.bank == Some(Bank::Resonance));
        assert!(release < resonance, "the release bank is the cheaper cut");

        // An overage the release bank alone covers is the release bank alone.
        let cut = cheapest_cut(&facts, &plan, release - 1).expect("something fits");
        assert_eq!(cut.picked, ["release samples"]);
        assert_eq!(cut.shed, release);

        // One it does not: the next cheapest single switch, not the release plus a
        // layer.
        let cut = cheapest_cut(&facts, &plan, release + 1).expect("something fits");
        assert_eq!(cut.picked.len(), 1, "{:?}", cut.picked);
        assert!(cut.shed > release);

        // Nothing left to throw once every switch is off.
        let mut spent = plan.clone();
        for layer in LAYERS {
            spent.switch_layer(layer, false);
        }
        for bank in [Bank::Resonance, Bank::Release] {
            spent.switch_bank(bank, false);
        }
        assert!(cheapest_cut(&facts, &spent, 1).is_none());

        // And a cut that would leave nothing at all to play is not a cut.
        let audio: u64 = facts.cells.iter().map(|cell| cell.bytes).sum();
        assert!(cheapest_cut(&facts, &plan, audio).is_none());
    }

    /// Three layers are the panel's own three words; any other count is named by its
    /// place, loudest first.
    #[test]
    fn a_layer_is_named_by_its_place_among_the_layers_the_file_holds() {
        let three: Vec<String> = (0..3).map(|rank| layer_name(rank, 3)).collect();
        assert_eq!(three, ["Hard", "Medium", "Soft"]);
        let five: Vec<String> = (0..5).map(|rank| layer_name(rank, 5)).collect();
        assert_eq!(
            five,
            ["Loudest", "Layer 2", "Layer 3", "Layer 4", "Softest"]
        );
        assert_eq!(layer_name(0, 1), "Loudest");
        // The rows and the lamps read softest first, which is the order a trim spends
        // them in.
        let facts = facts();
        assert_eq!(
            facts.shown_layers(),
            [(2, LAYERS[2]), (1, LAYERS[1]), (0, LAYERS[0])]
        );
        assert_eq!(layer_short(2, 3), "S");
    }

    /// The file stores units and the lane shows cents, so the conversion has to come
    /// back to the unit it started at, including at the ends of an `i8`.
    #[test]
    fn a_fine_tune_reads_in_cents_and_writes_back_the_unit_it_came_from() {
        for held in [0i8, 1, -1, 27, -27, 35, -35] {
            assert_eq!(units(reach(held)), held, "{held} units");
        }
        // The lane reaches ±25 cents, which is ±35 units at 0.7 cents each; a value
        // drawn past that lands on the unit the lane's own end is worth.
        assert_eq!(units(1.0), 36);
        assert_eq!(units(-1.0), -36);
        // And nothing wraps: an `i8` is what the byte holds.
        assert_eq!(units(100.0), i8::MAX);
        assert_eq!(units(-100.0), i8::MIN);
    }

    #[test]
    fn a_retuned_key_lands_on_the_key_it_was_drawn_on() {
        let saved = bytes();
        let facts = facts();
        let mut plan = plan();
        plan.fine_tune.insert(60, -4);
        assert_eq!(plan.tune(&facts, 60), -4);
        assert_eq!(plan.tune(&facts, 61), 0, "and no neighbor moved");

        let made = rebuild(&saved, &plan).unwrap();
        let entity = nord_format::from_stream(&mut Cursor::new(&made)).unwrap();
        let library = piano(&entity).unwrap().library().unwrap();
        assert_eq!(library.fine_tune(60).unwrap(), -4);
        assert_eq!(library.fine_tune(61).unwrap(), 0);
    }

    /// A partition with about `free` bytes left for pianos, and nothing else attached.
    ///
    /// The pretend allocation unit is small, so a test can name a free size the
    /// partition's own counters can express.
    fn attached(free: u64) -> Device {
        const UNIT: u32 = 1024;
        let mut device = Device::new(egui::Context::default());
        device.pretend_partitions(&[(ObjectClass::Piano, "Piano", UNIT)]);
        let unit = pretend_allocation_unit(UNIT);
        device.state.inventory.push(Status {
            class: ObjectClass::Piano,
            count: 1,
            free: u32::try_from(free / u64::from(unit.get())).expect("a small pretend"),
            used: 0,
            dirty: 0,
            spare: 0,
        });
        device
    }

    /// The header reads what is kept of what is held, says `trimmed` rather than
    /// `edited`, and refuses to queue a library the instrument has no room for.
    #[test]
    fn the_header_reads_what_is_kept_and_says_when_it_will_not_fit() {
        let facts = facts();
        let plenty = attached(facts.total * 2);
        let untouched = extras(
            &facts,
            kept_bytes(&facts, &plan()),
            room::free_bytes(ObjectClass::Piano, &plenty.state),
            Standing::Laid,
        );
        assert!(
            untouched.size.is_none(),
            "nothing is trimmed, so nothing is said"
        );
        assert!(untouched.edited.is_none());
        assert!(untouched.loud.is_none(), "the header's own rule runs");

        let mut plan = plan();
        plan.switch_bank(Bank::Release, false);
        let kept = kept_bytes(&facts, &plan);
        let trimmed = extras(
            &facts,
            kept,
            room::free_bytes(ObjectClass::Piano, &plenty.state),
            Standing::Laid,
        );
        assert_eq!(
            trimmed.size.as_ref().map(|size| size.text.clone()),
            Some(room::measure_out_of(kept, facts.total))
        );
        assert_eq!(
            trimmed.edited.as_ref().map(|line| line.words.as_str()),
            Some("trimmed")
        );
        assert!(!trimmed.size.unwrap().warn, "it fits");
        assert!(trimmed.loud.is_none());

        // A partition with room for half of it: the loud action carries the overage.
        let cramped = attached(kept / 2);
        let free = room::free_bytes(ObjectClass::Piano, &cramped.state).expect("a unit arrived");
        let held = extras(&facts, kept, Some(free), Standing::Laid);
        let loud = held.loud.expect("it will not fit");
        assert_eq!(loud.tone, Tone::Blocked);
        assert_eq!(
            loud.click,
            Click::Nothing,
            "a blocked action queues nothing"
        );
        assert_eq!(
            loud.label,
            format!("No room · {} over", room::measure(kept - free))
        );
        assert!(held.size.expect("a size line").warn);

        // And with no instrument attached there is no verdict to give.
        let alone = Device::new(egui::Context::default());
        let quiet = extras(
            &facts,
            kept,
            room::free_bytes(ObjectClass::Piano, &alone.state),
            Standing::Laid,
        );
        assert!(quiet.loud.is_none(), "nothing has reported its free memory");
        assert!(quiet
            .size
            .expect("it is still trimmed")
            .hint
            .contains("not reported"));
    }

    /// A plan that has not reached the bytes yet is still an edit, and the header marks
    /// it in the editor's own word. While the library is being laid out, the header says
    /// so.
    #[test]
    fn the_header_claims_a_plan_the_bytes_do_not_hold_yet() {
        let facts = facts();
        let free = room::free_bytes(ObjectClass::Piano, &attached(facts.total * 2).state);

        let renamed = Plan {
            name: Some("Wurly 200A".to_string()),
            ..plan()
        };
        let pending = extras(
            &facts,
            kept_bytes(&facts, &renamed),
            free,
            Standing::Pending,
        );
        let claim = pending.edited.expect("a plan is an edit");
        assert_eq!(claim.words, "edited");
        assert_eq!(claim.ink, Ink::Warn);

        let mut dropped = plan();
        dropped.switch_bank(Bank::Release, false);
        let dropping = kept_bytes(&facts, &dropped);
        let trimming = extras(&facts, dropping, free, Standing::Pending);
        assert_eq!(
            trimming.edited.map(|line| line.words),
            Some("trimmed".to_string()),
            "a plan that drops strokes keeps its own word",
        );

        let applying = extras(&facts, dropping, free, Standing::Applying);
        assert_eq!(
            applying.edited.as_ref().map(|line| line.words.as_str()),
            Some("applying…")
        );
        assert_eq!(applying.edited.map(|line| line.ink), Some(Ink::Quiet));
        let loud = applying.loud.expect("the write waits for the apply");
        assert_eq!(loud.tone, Tone::Blocked);
        assert_eq!(loud.hint, "wait for the apply");
        assert_eq!(loud.click, Click::Nothing);
    }

    /// The sentence under the meter says whether it fits, what to switch off when it
    /// does not, and nothing it cannot know.
    #[test]
    fn the_constraint_sentence_names_the_cut_or_says_it_cannot_tell() {
        let facts = facts();
        let plan = plan();
        let (said, loud) = constraint(&plan, &Summary::of(&facts, &plan, Some(facts.total * 2)));
        assert!(
            said.starts_with("At ") && said.contains("to spare"),
            "{said}"
        );
        assert!(!loud);

        let (said, loud) = constraint(&plan, &Summary::of(&facts, &plan, Some(facts.total / 2)));
        assert!(said.contains("over."), "{said}");
        assert!(said.contains("the cheapest cut left that fits"), "{said}");
        assert!(loud);

        let (said, _) = constraint(&plan, &Summary::of(&facts, &plan, None));
        assert!(said.contains("has not reported"), "{said}");
    }

    /// What a struck key says: which root answered it, how far it was shifted, and why
    /// it was silent where it was.
    #[test]
    fn a_struck_key_says_which_root_answered_it() {
        let facts = facts();
        let mut plan = plan();
        let (good, said) = status(&facts, &plan, 61);
        assert!(good);
        assert_eq!(said, "C#4 → root C4 · shifted +1 st");

        // With the loudest layer of that root dropped, the next kept one plays.
        plan.roots.insert((60, LAYERS[0]), false);
        let (good, said) = status(&facts, &plan, 60);
        assert!(good, "{said}");
        assert!(said.ends_with("the loudest layer is dropped, so the next kept layer plays"));

        // With every layer of it dropped, nothing does.
        for layer in LAYERS {
            plan.roots.insert((60, layer), false);
        }
        let (good, said) = status(&facts, &plan, 60);
        assert!(!good);
        assert!(
            said.contains("every layer of this root is dropped"),
            "{said}"
        );

        // A key the trim has cut away answers nothing at all.
        let mut cut = plan.clone();
        cut.range = Some(21..=53);
        let (good, said) = status(&facts, &cut, 72);
        assert!(!good);
        assert!(said.contains("no root answers this key"), "{said}");
    }

    #[test]
    fn the_coverage_reading_counts_the_silent_stretches() {
        let facts = facts();
        let mut plan = plan();
        assert!(Summary::of(&facts, &plan, None).silent.is_empty());
        assert_eq!(
            keys::coverage(Summary::of(&facts, &plan, None).silent.len()),
            "every key answered"
        );

        plan.range = Some(36..=96);
        let gaps = Summary::of(&facts, &plan, None).silent;
        assert_eq!(gaps, [(21, 35), (97, 108)]);
        assert_eq!(keys::coverage(gaps.len()), "2 silent ranges");
        assert_eq!(keys::coverage(1), "1 silent range");
    }

    /// A map that splits a root's keys gets one cell per run.
    #[test]
    fn a_roots_keys_read_as_the_stretches_they_run_in() {
        assert_eq!(runs(&[58, 59, 60, 61]), [(58, 61)]);
        assert_eq!(runs(&[58, 59, 70, 71]), [(58, 59), (70, 71)]);
        assert!(runs(&[]).is_empty());
    }

    /// Every capability the Advanced face calls editable is something this editor
    /// does: a plan change that lands in the rebuilt bytes, a stroke it decodes
    /// when asked, or the send its header offers.
    #[test]
    fn every_editable_capability_is_something_the_editor_does() {
        let saved = bytes();
        let facts = facts();
        for row in capability::rows(&CAPABILITIES).filter(|row| row.state == Cap::Editable) {
            let Some(edit) = plan_for(row.name) else {
                match row.name {
                    "decode / audition" => {}
                    "replace / add a stroke" => assert!(crate::newproject::Making::FROM_WAVS
                        .contains(&crate::newproject::Making::Piano)),
                    "write to the instrument" => {
                        assert!(!crate::device::read_only(ObjectClass::Piano))
                    }
                    other => panic!("{other} claims editable with no plan behind it"),
                }
                continue;
            };
            let mut plan = plan();
            edit(&mut plan, &facts);
            assert_ne!(
                rebuild(&saved, &plan).unwrap(),
                saved,
                "{} changed nothing",
                row.name
            );
        }
    }

    /// The plan change one capability names, where it names one.
    fn plan_for(name: &str) -> Option<fn(&mut Plan, &Facts)> {
        match name {
            "name" => Some(|plan, _| plan.name = Some("Wurly 200A".to_string())),
            "key zones: root / top / low" => Some(|plan, facts| {
                plan.route(facts, facts.roots[1].keys[0], Some(0));
            }),
            "per-zone gain / detune" => Some(|plan, facts| {
                plan.trims.insert(
                    (facts.roots[0].note, Bank::Attack.code(), facts.layers[0]),
                    6,
                );
            }),
            "instrument gain" => Some(|plan, facts| plan.gain = Some(facts.gain - 20)),
            "velocity layers" => Some(|plan, facts| plan.switch_layer(facts.layers[2], false)),
            "per-key table" => Some(|plan, _| {
                plan.fine_tune.insert(60, -4);
            }),
            "release samples" => Some(|plan, _| plan.switch_bank(Bank::Release, false)),
            "pedal resonance samples" => Some(|plan, _| plan.switch_bank(Bank::Resonance, false)),
            "cut / move / drop strokes" => Some(|plan, facts| {
                plan.roots
                    .insert((facts.roots[0].note, facts.layers[0]), false);
            }),
            "size trim" => Some(|plan, facts| plan.range = Some(default_range(facts))),
            _ => None,
        }
    }

    /// The piano editor over the test library, in a headless window.
    struct Editor {
        ctx: egui::Context,
        workspace: Workspace,
        device: Device,
        log: Log,
        state: State,
        id: u64,
        /// What a MIDI controller plays in each frame from here on.
        played: midi::Played,
    }

    /// What one frame put on screen, and what it asked for.
    struct Painted {
        words: Vec<String>,
        /// Where each of `words` was painted.
        rects: Vec<egui::Rect>,
        /// The white keys of the keyboard, in ascending order.
        whites: Vec<egui::Rect>,
        /// Every lamp, in the order they were drawn: the trim switches, then one per
        /// lane, then the ones on each root's row.
        lamps: Vec<egui::Rect>,
        asked: Vec<Ask>,
    }

    impl Painted {
        /// Where `word` was first painted.
        fn at(&self, word: &str) -> egui::Rect {
            let found = self.words.iter().position(|said| said == word);
            let found =
                found.unwrap_or_else(|| panic!("{word} was never painted: {:?}", self.words));
            self.rects[found]
        }

        fn said(&self, wanted: &str) -> bool {
            self.words.iter().any(|word| word.contains(wanted))
        }

        /// The white key `note` is painted at.
        fn white(&self, note: u8) -> egui::Pos2 {
            let index = (SPAN.low..note).filter(|key| !keys::is_black(*key)).count();
            self.whites[index].center()
        }
    }

    impl Editor {
        fn new(free: u64) -> Editor {
            Editor::of(bytes(), free)
        }

        fn of(saved: Vec<u8>, free: u64) -> Editor {
            let ctx = testing::context();
            let mut workspace = Workspace::new(ctx.clone());
            let mut log = Log::default();
            let id = workspace.ingest(
                "Test Piano.npno".into(),
                Origin::File("Test Piano.npno".into()),
                saved,
                &mut log,
            );
            Editor {
                device: attached(free),
                ctx,
                workspace,
                log,
                state: State::default(),
                id,
                played: midi::Played::default(),
            }
        }

        fn frame(&mut self, events: Vec<egui::Event>) -> Painted {
            self.driven(events, |_| {})
        }

        /// What a settled name box does: the set into the plan, and the plan kept where
        /// the library takes it.
        fn typed(&mut self, path: &str, value: &str) {
            self.state
                .take(&vec![(path.to_string(), value.to_string())])
                .expect("the piano knows the field");
            if let Some(plan) = self.state.drafted() {
                self.commit(plan);
            }
        }

        /// What [`super::super::Document::replan`] does with a plan the library takes.
        fn commit(&mut self, plan: Plan) {
            let entity = self.workspace.get(self.id).expect("it is open");
            if let Some(body) = self.state.commit(entity, plan) {
                self.workspace.lay_out(self.id, body, &mut self.log);
            }
        }

        /// What the header's box holds over this document.
        fn boxes(&self) -> (Option<String>, Option<String>) {
            self.state
                .renaming(self.workspace.get(self.id).expect("it is open"))
        }

        fn awaited(&mut self) -> Applied {
            self.state
                .awaited(&self.ctx, &mut self.workspace, &mut self.log)
                .expect("an apply is in flight")
        }

        /// Lay the plan in hand out and put the bytes under the document, which is what
        /// the app does once something has to carry them.
        fn apply(&mut self) -> Applied {
            self.state.start(&self.ctx, self.id, &self.workspace);
            let applied = self.awaited();
            applied
                .made
                .clone()
                .expect("the plan stood")
                .expect("the library lays out");
            applied
        }

        /// One frame, with `edit` throwing whatever switch a click on its lamp would.
        fn driven(&mut self, events: Vec<egui::Event>, edit: impl FnOnce(&mut Plan)) -> Painted {
            let input = testing::screen(egui::vec2(1100.0, 900.0), events);
            let mut asked = Vec::new();
            let mut edit = Some(edit);
            let output = testing::run(&self.ctx, input, |ctx| {
                egui::CentralPanel::default().show(ctx, |ui| {
                    let entity = self.workspace.get(self.id).expect("it is open");
                    self.state.begin(self.id, entity, &self.device.state, None);
                    if let Some(edit) = edit.take() {
                        edit(&mut self.state.draft);
                    }
                    asked = self.state.map(ui, &self.played);
                    asked.extend(self.state.ui(ui, &[]));
                });
            });
            // What [`Document::replan`] does with the plan a frame left behind: try it
            // over the baseline, and keep it where the library takes it.
            if let Some(plan) = self.state.drafted() {
                match self
                    .state
                    .check(self.workspace.get(self.id).unwrap(), &plan)
                {
                    Ok(()) => self.commit(plan),
                    Err(_) => self.state.discard(),
                }
            }
            let mut painted = Painted {
                words: Vec::new(),
                rects: Vec::new(),
                whites: Vec::new(),
                lamps: Vec::new(),
                asked,
            };
            for (shape, _) in testing::shapes(&output) {
                match shape {
                    egui::Shape::Text(text) => {
                        painted.words.push(text.galley.text().to_string());
                        painted
                            .rects
                            .push(egui::Rect::from_min_size(text.pos, text.galley.size()));
                    }
                    egui::Shape::Rect(drawn) if drawn.rect.height() == keys::KEYBOARD_H => {
                        painted.whites.push(drawn.rect)
                    }
                    // A lamp is the only shape drawn at this fixed width. It is painted
                    // filled and then stroked, so the pair is deduplicated after the walk.
                    egui::Shape::Rect(drawn) if drawn.rect.width() == LAMP.x => {
                        painted.lamps.push(drawn.rect)
                    }
                    _ => {}
                }
            }
            painted.lamps.dedup();
            painted
        }
    }

    /// Every section paints, and the map names its roots and the keys they answer.
    #[test]
    fn the_editor_paints_its_sections_and_names_what_it_holds() {
        let mut editor = Editor::new(facts().total * 2);
        editor.frame(Vec::new());
        let painted = editor.frame(Vec::new());
        for heading in [
            "Key map",
            "Trim to fit",
            "Playback",
            "Velocity layers",
            "Roots",
            "Per key",
        ] {
            assert!(painted.said(heading), "{heading}: {:?}", painted.words);
        }
        assert!(painted.said("every key answered"));
        assert!(painted.said("3 roots"));
        assert!(painted.said("Soft layer"), "{:?}", painted.words);
        assert!(painted.said("Release samples"));
        assert!(painted.said("fits ·"));
        assert!(painted.said("INSTRUMENT GAIN"), "{:?}", painted.words);
        assert!(
            painted.said("v 90–106"),
            "a layer lane names its velocities"
        );
        assert_eq!(painted.whites.len(), 52, "a full piano's white keys");
    }

    /// Clicking a key auditions it: the root that answers it is asked for, and the line
    /// under the keyboard says what played.
    #[test]
    fn a_key_click_asks_for_the_root_that_answers_it_and_says_so() {
        let mut editor = Editor::new(facts().total * 2);
        let laid = editor.frame(Vec::new());
        let at = laid.white(62);

        let struck = editor.frame(testing::click(at));
        assert_eq!(
            struck.asked,
            [Ask::Strike {
                root: 60,
                semitones: 2,
                finger: Finger::Pointer,
            }],
            "root C4 answers D4, two semitones up"
        );

        let after = editor.frame(Vec::new());
        assert!(
            after.said("D4 → root C4 · shifted +2 st"),
            "{:?}",
            after.words
        );
    }

    #[test]
    fn a_played_chord_asks_for_the_roots_clicks_on_it_would() {
        let mut editor = Editor::new(facts().total * 2);
        editor.frame(Vec::new());

        let struck = |note, velocity| Struck { note, velocity };
        editor.played = midi::Played {
            struck: vec![struck(60, 118), struck(62, 20)],
            released: Vec::new(),
            down: vec![60, 62],
        };
        let chord = editor.frame(Vec::new());
        assert_eq!(
            chord.asked,
            [
                Ask::Strike {
                    root: 60,
                    semitones: 0,
                    finger: Finger::Key(60),
                },
                Ask::Strike {
                    root: 60,
                    semitones: 2,
                    finger: Finger::Key(62),
                },
            ]
        );

        editor.played.struck.clear();
        let held = editor.frame(Vec::new());
        assert!(held.asked.is_empty(), "a held key strikes once");
        assert!(
            held.said("D4 → root C4 · shifted +2 st"),
            "the line describes the last key struck: {:?}",
            held.words
        );
        assert!(
            !held.words.iter().any(|word| word.contains("vel")),
            "a piano strike plays its loudest kept layer whatever the velocity: {:?}",
            held.words
        );

        editor.played.down = vec![60];
        let let_go = editor.frame(Vec::new());
        assert!(
            !let_go.said("D4 → root C4 · shifted +2 st"),
            "a key let go is no longer described: {:?}",
            let_go.words
        );
    }

    /// Clicking a root's cell in the map opens that root's row, with its facts and
    /// actions.
    #[test]
    fn a_size_cell_click_opens_that_roots_row() {
        let mut editor = Editor::new(facts().total * 2);
        let laid = editor.frame(Vec::new());
        assert!(!laid.said("ANSWERS FROM"), "no row is open yet");

        // The size lane sits directly above the keyboard, inside its own rect.
        let keyboard = laid.whites[0];
        let at = egui::pos2(laid.white(72).x, keyboard.top() - 10.0);
        editor.frame(testing::click(at));
        let opened = editor.frame(Vec::new());
        assert!(opened.said("ANSWERS FROM"), "{:?}", opened.words);
        assert!(opened.said("Audition") && opened.said("Drop this root"));
        assert_eq!(
            editor.state.view.rows.selected,
            Some(2),
            "root C5 is the third"
        );
    }

    /// A lamp on a root's row takes that layer off that root alone, and leaves the row
    /// under it closed: the row-wide click target must not swallow the switch.
    #[test]
    fn a_lamp_on_a_roots_row_drops_that_layer_there_alone() {
        let mut editor = Editor::new(facts().total * 2);
        let laid = editor.frame(Vec::new());
        // Six trim switches, then one per lane, then three on each root's row.
        assert_eq!(laid.lamps.len(), 6 + 3 + 3 * 3, "every switch has a lamp");
        let softest_on_the_lowest_root = laid.lamps[9];

        editor.frame(testing::click(softest_on_the_lowest_root.center()));
        let plan = &editor.state.plans[&editor.id];
        assert_eq!(plan.roots.get(&(ROOTS[0], LAYERS[2])), Some(&false));
        assert!(plan.layers.is_empty(), "every other root keeps it");
        assert!(
            !editor.state.view.rows.open,
            "the row under the lamp did not open"
        );
    }

    /// The damper is one control, worded from the player's side: the key notes ring on
    /// above, or `none` where every key is damped.
    #[test]
    fn the_damper_limit_reads_as_a_key_or_none() {
        let mut editor = Editor::new(facts().total * 2);
        let every = editor.driven(Vec::new(), |plan| {
            plan.damper_top = Some(ALL_KEYS_DAMPED);
        });
        assert!(every.said("KEYS RING ON ABOVE"), "{:?}", every.words);
        assert!(every.said("none"), "{:?}", every.words);
        assert!(
            !every.words.iter().any(|word| word == "every key"),
            "{:?}",
            every.words
        );

        let some = editor.driven(Vec::new(), |plan| plan.damper_top = Some(90));
        assert!(some.said("F#6"), "{:?}", some.words);
        assert!(!some.said("none"), "{:?}", some.words);
    }

    /// The keyboard says where the damper stops reaching, and says nothing at all
    /// where it reaches every key.
    #[test]
    fn the_key_map_marks_the_damper_limit_only_where_a_key_rings_on() {
        let mut editor = Editor::new(facts().total * 2);
        let every = editor.driven(Vec::new(), |plan| {
            plan.damper_top = Some(ALL_KEYS_DAMPED);
        });
        assert!(!every.said("damper"), "{:?}", every.words);

        let some = editor.driven(Vec::new(), |plan| plan.damper_top = Some(90));
        assert!(some.said("damper"), "{:?}", some.words);
    }

    /// Throwing a switch copies nothing: the working bytes stay as saved until something
    /// has to carry them. The plan is the whole edit, and the header shows it.
    #[test]
    fn a_switch_thrown_leaves_the_bytes_alone_and_the_header_says_so() {
        let mut editor = Editor::new(facts().total * 2);
        let saved = editor
            .workspace
            .get(editor.id)
            .unwrap()
            .saved
            .bytes()
            .to_vec();

        editor.driven(Vec::new(), |plan| plan.switch_bank(Bank::Release, false));
        let held = editor.workspace.get(editor.id).unwrap();
        assert_eq!(held.bytes, saved, "no body was copied for a switch");
        assert!(editor
            .state
            .pending(editor.workspace.get(editor.id).unwrap()));

        let said = editor
            .state
            .begin(editor.id, held, &editor.device.state, None)
            .edited
            .expect("the header claims the plan");
        assert_eq!(said.words, "trimmed");
        assert_eq!(said.hint, "applied when this is saved, sent or exported");

        // And throwing it back is no edit at all.
        editor.driven(Vec::new(), |plan| plan.switch_bank(Bank::Release, true));
        assert!(!editor
            .state
            .pending(editor.workspace.get(editor.id).unwrap()));
    }

    /// The name box holds what a save will write, so typing the stored name back into
    /// it clears the rename.
    #[test]
    fn a_name_typed_back_to_the_stored_one_clears_the_rename() {
        let mut editor = Editor::new(facts().total * 2);
        editor.frame(Vec::new());
        let stored = facts().name;

        editor.typed("name", "Wurly 200A");
        assert_eq!(
            editor.boxes(),
            (Some("Wurly 200A".to_string()), None),
            "the box shows what a save would write",
        );
        assert!(editor
            .state
            .pending(editor.workspace.get(editor.id).unwrap()));

        editor.typed("name", &stored);
        assert_eq!(editor.boxes(), (None, None), "the box is back on the bytes");
        assert!(
            editor.state.plans[&editor.id].is_empty(),
            "and the plan edits nothing at all: {:?}",
            editor.state.plans[&editor.id],
        );
        assert!(
            !editor
                .state
                .pending(editor.workspace.get(editor.id).unwrap()),
            "so nothing is left to apply"
        );
    }

    /// A stored trim past what this editor's control reaches is shown as the file holds
    /// it. Pulling it back to the bound would retrim a stroke nobody touched.
    #[test]
    fn a_stored_trim_above_the_controls_reach_is_shown_and_not_replanned() {
        let mut held = plan();
        let stroke = (ROOTS[2], Bank::Attack.code(), LAYERS[0]);
        let past = (TRIM_REACH + 12.0) / npno::Version::V6.trim_step();
        held.trims.insert(stroke, past.round() as i16);
        let saved = rebuild(&bytes(), &held).expect("the library takes the trim");

        let mut editor = Editor::of(saved, facts().total * 2);
        editor.frame(Vec::new());
        editor.state.view.rows.pick(2, false);
        let opened = editor.frame(Vec::new());

        assert!(opened.said("ANSWERS FROM"), "the row is open");
        assert!(
            opened
                .words
                .iter()
                .any(|word| word.starts_with("60") && word.ends_with(" dB")),
            "{:?}",
            opened.words,
        );
        assert!(
            editor.state.plans[&editor.id].trims.is_empty(),
            "opening the row planned a retrim: {:?}",
            editor.state.plans[&editor.id].trims,
        );
    }

    #[test]
    fn a_stored_negative_trim_is_shown_negative_and_kept_through_another_edit() {
        let mut build = built();
        let held = build
            .takes
            .iter_mut()
            .find(|take| take.root == ROOTS[2] && take.layer == LAYERS[0])
            .expect("the highest root's loudest attack");
        *held = held.trim(-24);
        let saved = build.bytes().expect("the builder lays out a library");

        let mut editor = Editor::of(saved.clone(), facts().total * 2);
        editor.frame(Vec::new());
        editor.state.view.rows.pick(2, false);
        let opened = editor.driven(Vec::new(), |plan| plan.gain = Some(-20));

        assert!(opened.said("ANSWERS FROM"), "the row is open");
        assert!(opened.said("-2.4 dB"), "{:?}", opened.words);
        let plan = &editor.state.plans[&editor.id];
        assert!(
            plan.trims.is_empty(),
            "a retrim was planned: {:?}",
            plan.trims
        );

        let made = rebuild(&saved, plan).unwrap();
        let entity = nord_format::from_stream(&mut Cursor::new(&made)).unwrap();
        let library = piano(&entity).unwrap().library().unwrap();
        assert_eq!(library.gain(), -20, "the other edit landed");
        let trims: Vec<i16> = library
            .strokes()
            .iter()
            .filter(|stroke| stroke.trim() != 0)
            .map(|stroke| stroke.trim())
            .collect();
        assert_eq!(trims, [-24]);
    }

    /// A save lays the plan out first: the act waits, the bytes it makes are the ones a
    /// rebuild from the baseline makes, and only then is the document saved.
    #[test]
    fn a_save_waits_for_the_plan_to_be_laid_over_the_library() {
        let mut editor = Editor::new(facts().total * 2);
        let saved = editor
            .workspace
            .get(editor.id)
            .unwrap()
            .saved
            .bytes()
            .to_vec();
        editor.driven(Vec::new(), |plan| plan.switch_bank(Bank::Release, false));

        let held = editor
            .state
            .hold(&editor.ctx, Act::SaveDoc(editor.id), &editor.workspace);
        assert!(held.is_none(), "the save is held back");

        let applied = editor.awaited();
        assert_eq!(applied.id, editor.id);
        assert_eq!(applied.made, Some(Ok(())), "the plan stood and laid out");
        assert_eq!(
            editor.workspace.get(editor.id).unwrap().bytes,
            rebuild(&saved, &editor.state.plans[&editor.id]).unwrap(),
            "what the apply made is what a rebuild from the baseline makes",
        );
        assert!(
            matches!(applied.acts.as_slice(), [Act::SaveDoc(id)] if *id == editor.id),
            "and the save is let go once the plan is laid out",
        );
        assert!(
            !editor
                .state
                .pending(editor.workspace.get(editor.id).unwrap()),
            "the bytes hold the plan now",
        );
    }

    /// The assets of a library leave the window when another opens, so the switch waits
    /// until every plan over one of them has reached its bytes.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn opening_another_library_waits_for_the_plan_to_be_laid_out() {
        let mut editor = Editor::new(facts().total * 2);
        editor.driven(Vec::new(), |plan| plan.switch_bank(Bank::Release, false));
        let elsewhere = std::path::PathBuf::from("/elsewhere");

        let held = editor.state.hold(
            &editor.ctx,
            Act::OpenLibrary(elsewhere.clone()),
            &editor.workspace,
        );
        assert!(held.is_none(), "the switch is held back");
        let applied = editor.awaited();
        assert!(
            matches!(applied.acts.as_slice(), [Act::OpenLibrary(at)] if *at == elsewhere),
            "and let go once the plan is laid out"
        );
    }

    /// One apply at a time: a second save while one runs waits on the same job and is
    /// let go with the first.
    #[test]
    fn two_saves_during_one_apply_are_one_apply() {
        let mut editor = Editor::new(facts().total * 2);
        editor.driven(Vec::new(), |plan| plan.switch_bank(Bank::Release, false));

        for _ in 0..2 {
            assert!(editor
                .state
                .hold(&editor.ctx, Act::SaveDoc(editor.id), &editor.workspace)
                .is_none());
        }
        assert_eq!(editor.state.held.len(), 2, "both are waiting");

        let applied = editor.awaited();
        assert_eq!(applied.acts.len(), 2, "on the one apply between them");
        assert!(editor.state.job.is_none(), "and nothing is left running");
    }

    /// An answer over a plan that has since changed is dropped, and the apply starts
    /// again from the plan in hand.
    #[test]
    fn a_plan_changed_during_an_apply_starts_it_again() {
        let mut editor = Editor::new(facts().total * 2);
        let saved = editor
            .workspace
            .get(editor.id)
            .unwrap()
            .saved
            .bytes()
            .to_vec();
        editor.driven(Vec::new(), |plan| plan.switch_bank(Bank::Release, false));
        assert!(editor
            .state
            .hold(&editor.ctx, Act::SaveDoc(editor.id), &editor.workspace)
            .is_none());

        editor.driven(Vec::new(), |plan| plan.switch_bank(Bank::Resonance, false));
        let wanted = editor.state.plans[&editor.id].clone();
        assert!(wanted.banks.contains(&Bank::Resonance));

        let dropped = editor.awaited();
        assert!(
            dropped.made.is_none(),
            "the first answer is of another plan"
        );
        assert!(dropped.acts.is_empty(), "so the save is still waiting");

        let applied = editor.awaited();
        assert_eq!(applied.made, Some(Ok(())), "the second apply lays out");
        assert_eq!(
            editor.workspace.get(editor.id).unwrap().bytes,
            rebuild(&saved, &wanted).unwrap(),
            "the bytes are of the plan in hand, not the one the job started on",
        );
        assert_eq!(applied.acts.len(), 1, "the save waited through both");
    }

    /// ⚠️ An edit undone while its apply ran leaves nothing to wait for. The save that
    /// was waiting still has to happen: held for a plan that no longer exists, it would
    /// never run at all.
    #[test]
    fn a_save_waiting_on_a_plan_that_was_undone_is_let_go() {
        let mut editor = Editor::new(facts().total * 2);
        editor.driven(Vec::new(), |plan| plan.switch_bank(Bank::Release, false));
        assert!(editor
            .state
            .hold(&editor.ctx, Act::SaveDoc(editor.id), &editor.workspace)
            .is_none());

        editor.driven(Vec::new(), |plan| plan.switch_bank(Bank::Release, true));
        assert!(
            !editor
                .state
                .pending(editor.workspace.get(editor.id).unwrap()),
            "the edit is undone"
        );

        let applied = editor.awaited();
        assert!(applied.made.is_none(), "the bytes it made are discarded");
        assert_eq!(applied.acts.len(), 1, "and the save is let go regardless");
        assert!(editor.state.job.is_none(), "with nothing left to lay out");
    }

    /// ⚠️ The figures the sections read belong to the library they were computed from.
    /// Two documents can share a plan (the empty one), and the second must not be drawn
    /// from the first's figures.
    #[test]
    fn opening_another_document_reads_the_figures_of_its_own_library() {
        let mut editor = Editor::new(facts().total * 2);
        editor.frame(Vec::new());
        assert_eq!(
            editor.state.summary.as_ref().map(|held| held.kept),
            Some(facts().total)
        );

        let mut dropped = plan();
        dropped.switch_bank(Bank::Release, false);
        let smaller = rebuild(&bytes(), &dropped).expect("the library lays out");
        let other = editor.workspace.ingest(
            "Other Piano.npno".into(),
            Origin::File("Other Piano.npno".into()),
            smaller.clone(),
            &mut editor.log,
        );
        editor.state.begin(
            other,
            editor.workspace.get(other).expect("it is open"),
            &editor.device.state,
            None,
        );
        assert_eq!(
            editor.state.summary.as_ref().map(|held| held.kept),
            Some(smaller.len() as u64),
            "the second document's figures are its own",
        );
    }

    /// A document that is removed takes its plan with it: nothing is left pending over
    /// bytes the workspace no longer holds, nothing is waiting on them, and no apply is
    /// still laying them out.
    #[test]
    fn a_removed_document_takes_its_plan_and_its_apply_with_it() {
        let mut editor = Editor::new(facts().total * 2);
        editor.driven(Vec::new(), |plan| plan.switch_bank(Bank::Release, false));
        assert!(editor
            .state
            .hold(&editor.ctx, Act::SaveDoc(editor.id), &editor.workspace)
            .is_none());
        assert!(editor.state.applying());

        let another = editor.workspace.ingest(
            "Other Piano.npno".into(),
            Origin::File("Other Piano.npno".into()),
            bytes(),
            &mut editor.log,
        );
        editor.state.forget(another);
        assert!(
            editor.state.open.is_some(),
            "another document's removal closed the open one",
        );

        editor.state.forget(editor.id);
        assert!(!editor.state.applying(), "nothing is still being laid out");
        assert!(
            !editor
                .state
                .pending(editor.workspace.get(editor.id).unwrap()),
            "no plan is left standing"
        );
        assert!(editor.state.held.is_empty(), "nor anything waiting on one");
    }

    /// ⚠️ An apply that answers over a document the workspace no longer holds made the
    /// bytes of a library nothing can carry. They are dropped rather than written back.
    #[test]
    fn an_apply_that_answers_for_a_removed_document_is_dropped() {
        let mut editor = Editor::new(facts().total * 2);
        editor.driven(Vec::new(), |plan| plan.switch_bank(Bank::Release, false));
        editor
            .state
            .start(&editor.ctx, editor.id, &editor.workspace);
        editor.workspace.remove(editor.id, &mut editor.log);

        let applied = editor.awaited();
        assert!(applied.made.is_none(), "nothing holds the bytes it made");
        assert!(applied.acts.is_empty(), "and nothing was waiting on them");
    }

    /// A save is the end of the plan: what was dropped is gone, and the rows show the
    /// file as it now is.
    #[test]
    fn a_save_starts_the_plan_again_from_the_bytes_that_were_saved() {
        let mut editor = Editor::new(facts().total * 2);
        editor.driven(Vec::new(), |plan| plan.switch_bank(Bank::Release, false));
        assert!(editor.state.plans[&editor.id]
            .banks
            .contains(&Bank::Release));

        editor.apply();
        let trimmed = editor.workspace.get(editor.id).unwrap();
        assert!(trimmed.bytes.len() < trimmed.saved.bytes().len());
        assert!(trimmed.is_unsaved(), "the apply is what makes it unsaved");

        editor.workspace.mark_saved(editor.id);
        editor.frame(Vec::new());
        assert_eq!(
            editor.state.plans[&editor.id],
            Plan {
                against: editor.state.plans[&editor.id].against,
                ..Plan::default()
            },
            "the plan starts again from what is now saved",
        );
        assert!(!editor.workspace.get(editor.id).unwrap().is_unsaved());
    }

    #[test]
    fn a_saved_lay_out_lets_go_of_the_body_it_was_laid_over_while_another_tab_shows() {
        let mut editor = Editor::new(facts().total * 2);
        editor.driven(Vec::new(), |plan| plan.switch_bank(Bank::Release, false));
        editor.apply();
        editor.state.leave();

        editor.state.let_go(&editor.workspace);
        assert_eq!(
            editor.state.laid.len(),
            1,
            "an unsaved lay-out can be taken back"
        );
        editor.workspace.mark_saved(editor.id);
        editor.state.let_go(&editor.workspace);
        assert_eq!(editor.state.laid.len(), 0, "a saved one cannot");
    }

    /// A library whose audio the codec can read: the same three roots of three attack
    /// layers, each a short tone.
    ///
    /// ⚠️ [`synthetic::Build`] fills its audio spans without coding them, and
    /// [`npno::codec::decode`] refuses that, so a test about hearing a stroke has to
    /// code its own.
    fn coded() -> Vec<u8> {
        use nord_format::formats::npno::encode::{self, Donor, Options, Recording, Rules};

        let recordings: Vec<Recording> = ROOTS
            .into_iter()
            .flat_map(|root| {
                LAYERS.into_iter().map(move |layer| Recording {
                    root,
                    bank: Bank::Attack,
                    layer,
                    channels: vec![(0..1024)
                        .map(|frame| {
                            let hz = f32::from(root) + f32::from(layer);
                            ((frame as f32 / hz).sin() * 8_000.0) as i16
                        })
                        .collect()],
                    sustain: None,
                    under_attack: None,
                })
            })
            .collect();
        let library = encode::build(
            &Donor::Rules(Rules::default()),
            &Options::new("Test Piano"),
            &recordings,
        )
        .expect("the encoder codes the takes");
        materialize(&library).expect("it lays out")
    }

    /// Every decode is one stroke: the loudest attack layer of that root the plan keeps,
    /// and the least recently heard goes once nine of them have been asked for.
    #[test]
    fn one_root_decodes_one_stroke_and_the_cache_keeps_the_last_eight() {
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx.clone());
        let mut log = Log::default();
        let id = workspace.ingest(
            "Test Piano.npno".into(),
            Origin::File("Test Piano.npno".into()),
            coded(),
            &mut log,
        );
        let entity = workspace.get(id).expect("it is open");
        let mut state = State::default();
        state.begin(id, entity, &Device::new(ctx).state, None);

        state.decode(entity, ROOTS[0]).expect("it decodes");
        assert_eq!(
            state.audio.strokes.len(),
            1,
            "one stroke, not one root's worth",
        );
        let loudest = state.audio.newest(ROOTS[0]).expect("it is held").0;
        assert_eq!(loudest, (ROOTS[0], Bank::Attack.code(), LAYERS[0]));
        assert_eq!(
            state.sound(ROOTS[0]).expect("it is ready").name,
            crate::workspace::stroke_wav_name(
                "Test Piano",
                ROOTS[0],
                Bank::Attack.code(),
                LAYERS[0]
            ),
        );

        state.decode(entity, ROOTS[1]).expect("it decodes");
        assert_eq!(
            state.audio.newest(ROOTS[0]).map(|held| held.0),
            Some(loudest),
            "another root's decode left this one where it was",
        );

        // Nine strokes: every root's three attack layers, reached by dropping the
        // louder ones on that root as it goes.
        let mut plan = state.plans[&id].clone();
        for root in ROOTS {
            for layer in LAYERS {
                state.plans.insert(id, plan.clone());
                let asked = state.decode(entity, root);
                assert!(asked.is_ok(), "{root} at layer {layer}: {asked:?}");
                assert_eq!(
                    state.audio.newest(root).expect("it is held").0,
                    (root, Bank::Attack.code(), layer),
                    "the loudest layer the plan keeps is what plays",
                );
                plan.roots.insert((root, layer), false);
            }
        }
        assert_eq!(state.audio.strokes.len(), KEPT_STROKES);
        assert!(
            !state.audio.strokes.iter().any(|(held, _)| *held == loudest),
            "the first stroke asked for is the first to go",
        );
    }

    /// Auditioning a library resting in its file reads that one stroke's range and
    /// nothing else, and hears what the whole file holds there. Drawing the document
    /// reads no audio at all.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_audition_of_a_resting_library_reads_exactly_its_strokes_range() {
        let dir = testing::Temp::new();
        let saved = coded();
        let file = testing::on_disk(&dir, "Test Piano.npno", &saved);
        let ctx = egui::Context::default();
        let mut workspace = Workspace::new(ctx.clone());
        let id = testing::rest(&mut workspace, "Test Piano.npno", file.clone());
        let entity = workspace.get(id).expect("it is open");
        assert!(entity.bytes.is_empty(), "the library is not held");

        let mut state = State::default();
        state.begin(id, entity, &Device::new(ctx).state, None);
        assert!(state.facts().is_some(), "the facts read from the index");
        assert_eq!(file.take_reads(), [], "drawing it read no audio");

        state.decode(entity, ROOTS[1]).expect("it decodes");
        let ondisk::Index::Piano(index) = &file.index else {
            panic!("a piano's index");
        };
        let at = loudest(index.library(), &Plan::default(), ROOTS[1]).expect("a stroke");
        assert_eq!(file.take_reads(), [index.audio_ranges()[at].clone()]);
        let whole = Source::Held(&saved).decode(at).expect("it decodes whole");
        assert_eq!(
            state.sound(ROOTS[1]).expect("it is ready").samples,
            whole.samples,
            "the range holds the stroke a whole read finds",
        );
    }

    /// A plan over a library resting in its file is checked through the index and never
    /// laid out in memory: its rewrite is the index's library under the plan, which
    /// writes the bytes a whole layout writes, and a save is not held here to lay it out.
    /// A revert leaves the library resting where it was.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_plan_over_a_resting_library_is_rewritten_from_its_index_and_reverts_to_it() {
        let dir = testing::Temp::new();
        let saved = bytes();
        let file = testing::on_disk(&dir, "Test Piano.npno", &saved);
        let mut editor = Editor::new(facts().total * 2);
        editor.id = testing::rest(&mut editor.workspace, "Test Piano.npno", file.clone());

        editor.driven(Vec::new(), |plan| plan.switch_bank(Bank::Release, false));
        let plan = editor.state.plans[&editor.id].clone();
        assert!(
            plan.banks.contains(&Bank::Release),
            "the index took the plan"
        );
        let ondisk::Index::Piano(index) = &file.index else {
            panic!("a piano library's index")
        };
        let edit = rewrite_over(index, &plan).unwrap().expect("a plan to save");
        let (out, _) = testing::streamed(&edit.pieces(&file).unwrap(), &saved);
        assert_eq!(out.unwrap(), rebuild(&saved, &plan).unwrap());
        let save = Act::SaveDoc(editor.id);
        let held = editor.state.hold(&editor.ctx, save, &editor.workspace);
        assert!(
            held.is_some() && !editor.state.applying(),
            "nothing lays it out"
        );
        assert!(rewrite_over(index, &Plan::default()).unwrap().is_none());

        editor.workspace.revert(editor.id, &mut editor.log);
        editor.state.forget(editor.id);
        let reverted = editor.workspace.get(editor.id).expect("it is open");
        assert!(reverted.rests().is_some(), "it rests in its file still");
        assert!(reverted.bytes.is_empty() && !reverted.is_unsaved());
    }

    /// An open row draws the waveform of the root's loudest kept stroke and asks for
    /// the decode itself, once. An edit that leaves the root that stroke keeps the
    /// waveform; one that removes the stroke asks for the next.
    #[test]
    fn an_open_root_asks_for_its_waveform_once_and_again_when_its_stroke_changes() {
        let mut editor = Editor::of(coded(), u64::from(u32::MAX));
        editor.frame(Vec::new());
        editor.state.view.rows.pick(0, false);
        assert_eq!(
            editor.frame(Vec::new()).asked,
            [Ask::Show(ROOTS[0])],
            "the open row asks for its own stroke",
        );

        let entity = editor.workspace.get(editor.id).expect("it is open");
        editor.state.decode(entity, ROOTS[0]).expect("it decodes");
        let drawn = editor
            .state
            .audio
            .shape(ROOTS[0])
            .expect("the decode drew it")
            .as_ref()
            .expect("the stroke decoded");
        assert_eq!(drawn.len(), sample::COLUMNS);
        assert!(
            editor.frame(Vec::new()).asked.is_empty(),
            "the waveform is drawn from the cache, not asked for again",
        );

        editor.driven(Vec::new(), |plan| {
            plan.name = Some("Renamed".to_string());
            plan.fine_tune.insert(ROOTS[0], 4);
            plan.trims
                .insert((ROOTS[0], Bank::Attack.code(), LAYERS[0]), 6);
        });
        let kept = editor.frame(Vec::new());
        assert!(
            kept.asked.is_empty() && !kept.said("reading the stroke…"),
            "a rename, a retune and a trim leave the stroke it was drawn from: {:?}",
            kept.asked,
        );

        editor.driven(Vec::new(), |plan| {
            plan.roots.insert((ROOTS[0], LAYERS[0]), false);
        });
        assert_eq!(
            editor.frame(Vec::new()).asked,
            [Ask::Show(ROOTS[0])],
            "the loudest layer it was drawn from is gone",
        );
    }

    /// A click on an open row's action wins over the row's pending request for its
    /// waveform.
    #[test]
    fn an_open_rows_action_goes_before_its_request_for_a_waveform() {
        let mut editor = Editor::of(coded(), u64::from(u32::MAX));
        editor.frame(Vec::new());
        editor.state.view.rows.pick(0, false);
        let waiting = editor.frame(Vec::new());
        assert!(waiting.said("reading the stroke…"), "{:?}", waiting.words);
        assert_eq!(waiting.asked, [Ask::Show(ROOTS[0])]);

        let clicked = editor.frame(testing::click(waiting.at("Audition").center()));
        assert_eq!(clicked.asked, [Ask::Play(ROOTS[0])]);
    }

    /// Checking a plan and laying it out are the same edit: the body the borrowed
    /// library says it would occupy is the body the bytes come out holding.
    #[test]
    fn a_planned_library_is_the_size_of_the_bytes_it_makes() {
        let saved = bytes();
        let around = saved.len()
            - planned(&saved, &plan())
                .expect("the baseline plans")
                .body_len()
                .expect("it lays out");

        let mut plan = plan();
        plan.switch_bank(Bank::Release, false);
        let body = planned(&saved, &plan)
            .expect("the library takes it")
            .body_len()
            .expect("it lays out");
        assert_eq!(rebuild(&saved, &plan).unwrap().len(), body + around);
        assert!(body + around < saved.len(), "the release bank is gone");
    }
}
