//! What drawbar keeps in a library's toshokan root: its keys, where the root is, and
//! the identity toshokan binds files by.

use std::collections::{BTreeMap, BTreeSet};

use drawbar_usb::{Location, ObjectClass};
use serde::{Deserialize, Serialize};
use toshokan::env::{Blake3, Digest};
use toshokan::io::Range;
use toshokan::{
    EntityId, Identify, Identity, Layout, Raw, Register, RelPath, Relates, Schema, Set,
};

use super::LibPath;
use crate::link::{Held, Keyboard, Link};
use crate::workspace::Origin;

/// The tags on an asset, by name.
pub const TAGS: Set<String> = Set::new("tags");

/// The slot an asset is linked to on each keyboard: each member a link as it was made.
/// What its file and slot agree on since is under [`AGREED`]. Of two members writers
/// left on one keyboard, the greater as stored is the file's link ([`members`]).
pub const LINKS: Set<Member> = Set::new("links");

/// Which link a [`Member`] is: text no other link made has.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub struct Mark(String);

/// The marks one running drawbar gives the links it makes: the 128 random bits it drew
/// when it started, and how many marks it gave before.
pub struct Marks {
    instance: u128,
    given: u64,
}

impl Marks {
    pub fn new(instance: u128) -> Marks {
        Marks { instance, given: 0 }
    }

    pub fn next(&mut self) -> Mark {
        let mark = Mark(format!("{:032x}-{}", self.instance, self.given));
        self.given += 1;
        mark
    }
}

/// A member of [`LINKS`]: a link as it was made.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub struct Member {
    pub keyboard: Keyboard,
    pub held: Option<Held>,
    /// None on a keep-off, which nothing stands for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mark: Option<Mark>,
}

/// The members of [`LINKS`] among `stored` that this build can read, each as stored and
/// as read, in the order of their text: the last on a keyboard is the file's link there.
pub fn members(stored: impl IntoIterator<Item = Raw>) -> Vec<(Raw, Member)> {
    let stored: BTreeSet<Raw> = stored.into_iter().collect();
    let read = stored.into_iter();
    let read = read.filter_map(|raw| Some((raw.clone(), raw.decode().ok()?)));
    read.collect()
}

/// What members of [`LINKS`] hold since their file and slot agreed again: a list of
/// [`Since`], each kept as it is stored ([`Agreed`]).
pub const AGREED: Register<Vec<Raw>> = Register::new("links agreed");

/// One entry under [`AGREED`]: what the member marked `of` holds. It is read with
/// `held` kept as stored, so one whose `held` this build cannot read still counts.
#[derive(Serialize, Deserialize)]
struct Since<H> {
    of: Mark,
    /// One more than the entry that stood for the member where this one was written.
    n: u32,
    held: H,
}

/// Why a file's links are left as they are where an entry's count is the highest there
/// is, which only a damaged library or another program leaves.
pub const SPENT: &str = "its link's count can go no higher";

/// The entries a file holds under [`AGREED`], across the values writers left apart: for
/// each mark the one that stands, which counts highest, or of those that count alike is
/// the greater as stored. No entry is let go because no member has its mark: the member
/// may not have arrived yet.
#[derive(Default)]
pub struct Agreed {
    stands: BTreeMap<Mark, (u32, Raw)>,
    /// The entries whose mark or count this build cannot read.
    unread: BTreeSet<Raw>,
}

impl Agreed {
    /// The entries of each of `values`, read on its own: one that is no list holds none.
    pub fn of(values: impl IntoIterator<Item = Raw>) -> Agreed {
        let mut agreed = Agreed::default();
        let lists = values.into_iter();
        let lists = lists.filter_map(|value| value.decode::<Vec<Raw>>().ok());
        for entry in lists.flatten() {
            match entry.decode::<Since<Raw>>() {
                Ok(since) => agreed.take(since.of, (since.n, entry)),
                Err(_) => {
                    agreed.unread.insert(entry);
                }
            }
        }
        agreed
    }

    fn take(&mut self, of: Mark, entry: (u32, Raw)) {
        let stands = self.stands.entry(of).or_insert_with(|| entry.clone());
        if entry > *stands {
            *stands = entry;
        }
    }

    /// What to store: every entry that stands and every one this build cannot read,
    /// ordered by their text, so every writer stores the same value.
    pub fn stored(&self) -> Vec<Raw> {
        let stands = self.stands.values().map(|(_, entry)| entry);
        let stored: BTreeSet<&Raw> = stands.chain(&self.unread).collect();
        stored.into_iter().cloned().collect()
    }

    /// Have the member marked `of` hold `held`, counted above the entry that stands
    /// for it. Refused where none counts higher ([`SPENT`]).
    pub fn agree(&mut self, of: &Mark, held: &Held) -> Result<(), String> {
        let before = self.stands.get(of).map_or(0, |(n, _)| *n);
        let n = before.checked_add(1).ok_or(SPENT)?;
        let since = Since {
            of: of.clone(),
            n,
            held,
        };
        let entry = Raw::of(&since).map_err(|e| e.to_string())?;
        self.take(since.of, (n, entry));
        Ok(())
    }

    /// The link `member` stands as: what the entry that stands for it holds, or as it
    /// was made where none does. Where this build cannot read what that entry holds, the
    /// file is kept off the keyboard, so nothing links it there unasked.
    pub fn link(&self, member: &Member) -> Link {
        let stands = member.mark.as_ref().and_then(|mark| self.stands.get(mark));
        let held = match stands {
            Some((_, entry)) => entry.decode::<Since<Held>>().ok().map(|since| since.held),
            None => member.held.clone(),
        };
        let keyboard = member.keyboard.clone();
        Link { keyboard, held }
    }
}

/// Every tag made, by name, worn or not: the library's list of tags. Writers that make
/// a list at once each keep one, and the tags are all their names together.
pub const TAG_NAMES: Set<String> = Set::new("tag names");

/// The lists of This computer that older drawbars kept in eframe's store, which the
/// library took in, by [`super::older::List::hash`]: each is taken in once.
pub const TAKEN_IN: Set<String> = Set::new("taken in");

/// Where an asset came from, where its file cannot say: made new in drawbar, copied off
/// a slot, or the occupant a write to a slot could not put back. A file opened from
/// anywhere else says nothing, and has no entity for it.
pub const ORIGIN: Register<Came> = Register::new("origin");

/// The WAVs a piano library was built from, each by its entity.
pub const BUILT_FROM: Set<Recording> = Set::new("built from");

/// A member of [`BUILT_FROM`]. `name` is the WAV's file name when the library was built,
/// to name it once it is gone; what the member names is `to` alone.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub struct Recording {
    pub to: EntityId,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
}

impl Relates for Recording {
    fn target(&self) -> EntityId {
        self.to
    }
}

/// The code the library keeps for each class an asset can come off. Part of the format:
/// the first six are the codes drawbar 0.10's index fixed, which were the Electro 5's
/// partition numbers then.
const CLASSES: [(ObjectClass, u32); 9] = [
    (ObjectClass::Piano, 1),
    (ObjectClass::Sample, 3),
    (ObjectClass::Program, 4),
    (ObjectClass::SetList, 5),
    (ObjectClass::Live, 6),
    (ObjectClass::Settings, 7),
    (ObjectClass::OrganPreset, 8),
    (ObjectClass::PianoPreset, 9),
    (ObjectClass::SynthPreset, 10),
];

/// The code the library keeps for `class`; none for a partition no class names.
pub fn class_code(class: ObjectClass) -> Option<u32> {
    let mut known = CLASSES.iter();
    known
        .find(|(held, _)| *held == class)
        .map(|&(_, code)| code)
}

/// The class `code` is the code of; a code a newer build gave reads as unknown.
pub fn class_of(code: u32) -> ObjectClass {
    let mut known = CLASSES.iter();
    known
        .find(|(_, held)| *held == code)
        .map_or(ObjectClass::Unknown(code), |&(class, _)| class)
}

/// An [`ORIGIN`], as the library keeps it. A slot is its class's code ([`class_code`])
/// and its bank and slot from zero, as the wire numbers them. A member a newer build
/// adds is ignored.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
#[serde(tag = "from", rename_all = "lowercase")]
pub enum Came {
    New,
    Slot { class: u32, bank: u32, slot: u32 },
    Rescued { bank: u32, slot: u32 },
}

impl Came {
    /// What the library keeps of `origin`, where it keeps anything.
    pub fn of(origin: &Origin) -> Option<Came> {
        match origin {
            Origin::File(_) => None,
            Origin::Fresh => Some(Came::New),
            Origin::Device { class, at } => Some(Came::Slot {
                class: class_code(*class)?,
                bank: at.bank,
                slot: at.slot,
            }),
            Origin::Rescued { at } => Some(Came::Rescued {
                bank: at.bank,
                slot: at.slot,
            }),
        }
    }

    /// The origin this says.
    pub fn origin(self) -> Origin {
        match self {
            Came::New => Origin::Fresh,
            Came::Slot { class, bank, slot } => Origin::Device {
                class: class_of(class),
                at: Location { bank, slot },
            },
            Came::Rescued { bank, slot } => Origin::Rescued {
                at: Location { bank, slot },
            },
        }
    }
}

/// How many bytes at the start of a Nord file its identity reads.
const HEAD: u64 = 64 << 10;
/// How many bytes at the end of a Nord file its identity reads.
const TAIL: u64 = 2;

/// A file's identity: BLAKE3 over its length and its bytes. A Nord file in its CBIN
/// container is read only at its first 64 KiB and its last two bytes, which hold its
/// checksum: a type-1 header holds the body's CRC-32 at `0x18`, and a type-0 file ends
/// with the CRC-16 of every byte before it. Every other file is read whole.
///
/// ⚠️ The two agree only while a Nord file's checksum is its contents', as every Nord
/// application and drawbar keep it: an edit that leaves the checksum stale keeps the
/// identity.
#[derive(Clone, Copy, Debug, Default)]
pub struct Contents;

/// The extensions of the files whose identity reads only their head and their checksum:
/// the CBIN formats drawbar-format read when the library's format was set.
///
/// ⚠️ Part of the library's format: an identity is how a file is known across renames and
/// computers, so a name added or removed here makes every tagged file of that extension
/// look changed outside drawbar. A CBIN format added since is read whole.
const CHECKSUMMED: [&str; 75] = [
    "nc2p", "nc2s", "ncpg", "ncsy", "nd2p", "nd3k", "ne4l", "ne4p", "ne4s", "ne5l", "ne5p", "ne5s",
    "ne5t", "ne6l", "ne6p", "ne6t", "ne7l", "ne7p", "ne7t", "neop", "nepg", "ng2l", "ng2p", "ng2t",
    "nl4p", "nl4s", "nl4t", "nlap", "nlas", "nlat", "no3p", "no3t", "np2l", "np2p", "np2s", "np3l",
    "np3p", "np3s", "np4l", "np4p", "np4t", "np5l", "np5p", "np5t", "npip", "npli", "npno", "nppg",
    "npsy", "ns2l", "ns2p", "ns2s", "ns2y", "ns3f", "ns3l", "ns3s", "ns3t", "ns3y", "ns4l", "ns4n",
    "ns4o", "ns4p", "ns4t", "ns4y", "nsmp", "nsmp3", "nsmp4", "nsp", "nspg", "nss", "nw2l", "nw2p",
    "nw2s", "nwp", "nwsy",
];

/// Whether the file at `path` is, by its name, a Nord file whose checksum covers it.
fn checksummed(path: &RelPath) -> bool {
    let extension = path.name().and_then(|name| name.rsplit_once('.'));
    extension.is_some_and(|(_, extension)| {
        CHECKSUMMED
            .iter()
            .any(|known| known.eq_ignore_ascii_case(extension))
    })
}

impl Identify for Contents {
    fn ranges(&self, path: &RelPath, len: u64) -> Vec<Range> {
        if !checksummed(path) {
            return vec![Range { offset: 0, len }];
        }
        vec![
            Range {
                offset: 0,
                len: len.min(HEAD),
            },
            Range {
                offset: len.saturating_sub(TAIL),
                len: len.min(TAIL),
            },
        ]
    }

    fn digest(&self, path: &RelPath, len: u64) -> Box<dyn Digest> {
        let mut hasher = blake3::Hasher::new();
        hasher.update(&[u8::from(checksummed(path))]);
        hasher.update(&len.to_le_bytes());
        Box::new(Blake3(hasher))
    }
}

/// The identity of `bytes` as the library file at `path`, or `None` for a path toshokan
/// does not take.
pub fn identity_of_bytes(path: &LibPath, bytes: &[u8]) -> Option<Identity> {
    let path = RelPath::new(path.as_str()).ok()?;
    Some(Contents.of_bytes(&path, bytes))
}

/// The directory at the library's root that holds what is drawbar's own.
pub const DIR: &str = ".drawbar";

/// The directory of [`DIR`] that holds each install's own state, in a browser's own
/// library, which no copy of the library takes.
pub const LOCAL: &str = "local";

pub fn schema() -> Schema {
    Schema::of(&[
        TAGS.key(),
        TAG_NAMES.key(),
        ORIGIN.key(),
        TAKEN_IN.key(),
        LINKS.key(),
        AGREED.key(),
        BUILT_FROM.key(),
    ])
    .expect("drawbar's keys are distinct")
}

/// Where toshokan keeps the library's facts, in [`DIR`], and what its scans leave out:
/// every name that starts with a dot, which drawbar never lists.
pub fn layout() -> Layout {
    Layout::within(DIR, "library")
        .expect("the root's names are single components")
        .hiding()
}

/// How the volume a library is on compares names: ignoring case where a look at
/// the volume says it does, and in one normalization form on macOS, whose volumes
/// take two spellings of an accent for one name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Volume {
    pub folds_case: bool,
    pub folds_form: bool,
}

/// `name` with each letter's case swapped.
pub fn swapped(name: &str) -> String {
    name.chars()
        .flat_map(|c| match c.is_uppercase() {
            true => c.to_lowercase().collect::<Vec<_>>(),
            false => c.to_uppercase().collect::<Vec<_>>(),
        })
        .collect()
}

impl toshokan::Names for Volume {
    fn key(&self, path: &str) -> String {
        use unicode_normalization::UnicodeNormalization as _;
        let name = |name: &str| {
            let name = match self.folds_case {
                true => name.to_lowercase(),
                false => name.to_string(),
            };
            match self.folds_form {
                true => name.nfc().collect(),
                false => name,
            }
        };
        let names: Vec<String> = path.split('/').map(name).collect();
        names.join("/")
    }
}

/// What only the desktop, which reads a volume's names itself, needs.
#[cfg(not(target_arch = "wasm32"))]
mod desktop {
    use toshokan::{Identify, Identity, RelPath};

    use super::{swapped, Contents, Volume};

    impl Volume {
        /// How the volume holding `folder` compares names, as a look at it, which
        /// writes nothing, finds: a name's other case reaching the same entry. Where
        /// nothing there has a name with a case to swap, as the system's volumes
        /// usually do: ignoring case on macOS and Windows.
        pub fn probe(folder: &std::path::Path) -> Volume {
            let usual = cfg!(any(target_vendor = "apple", windows));
            Volume {
                folds_case: folds_case(folder).unwrap_or(usual),
                folds_form: cfg!(target_vendor = "apple"),
            }
        }
    }

    /// Whether the volume holding `folder` takes a name in another case for the same
    /// entry, by the first name with a case to swap. `None` where no name has one.
    fn folds_case(folder: &std::path::Path) -> Option<bool> {
        let (dir, twin) = probed(folder)?;
        let reached = std::fs::symlink_metadata(dir.join(&twin)).is_ok();
        let listed = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| entry.file_name().to_str() == Some(twin.as_str()));
        Some(reached && !listed)
    }

    /// The directory and the name, case swapped, the volume of `folder` is probed by:
    /// of a name in it, else of the folder's own, which is on another volume where the
    /// folder is where one is mounted.
    pub(super) fn probed(folder: &std::path::Path) -> Option<(std::path::PathBuf, String)> {
        let own = folder
            .parent()
            .zip(folder.file_name().and_then(|name| name.to_str()))
            .map(|(dir, name)| (dir.to_path_buf(), name.to_string()));
        let inside = std::fs::read_dir(folder).into_iter().flatten().flatten();
        let inside = inside.filter_map(|entry| {
            Some((folder.to_path_buf(), entry.file_name().into_string().ok()?))
        });
        inside.take(64).chain(own).find_map(|(dir, name)| {
            let twin = swapped(&name);
            (twin != name).then_some((dir, twin))
        })
    }

    /// The identity of the library file at `path`, which `file` opens.
    pub fn identity_of(path: &RelPath, file: &mut std::fs::File) -> std::io::Result<Identity> {
        use std::io::{Read as _, Seek as _, SeekFrom};

        let len = file.metadata()?.len();
        let mut digest = Contents.digest(path, len);
        for range in Contents.ranges(path, len) {
            file.seek(SeekFrom::Start(range.offset))?;
            let mut part = Vec::new();
            file.by_ref().take(range.len).read_to_end(&mut part)?;
            digest.update(&part);
        }
        Ok(digest.finish())
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use desktop::*;

#[cfg(test)]
mod tests {
    use super::*;

    use crate::link::Print;

    const fn print(crc: u32) -> Print {
        Print { crc, len: 121 }
    }

    fn electro(serial: &str) -> Keyboard {
        Keyboard {
            model: "Nord Electro 5".into(),
            serial: Some(serial.into()),
        }
    }

    /// What a link to program slot `slot` holds, made at the checksum `made` and agreed
    /// since on each of `since` in turn.
    fn held(slot: u32, made: u32, since: &[u32]) -> Held {
        let at = drawbar_usb::Location { bank: 0, slot };
        let held = Held::new(ObjectClass::Program, at, "", print(made)).unwrap();
        let agreed = |held: Held, crc: &u32| held.agreed(print(*crc), "");
        since.iter().fold(held, agreed)
    }

    fn link(serial: &str, held: Held) -> Link {
        Link {
            keyboard: electro(serial),
            held: Some(held),
        }
    }

    /// The member marked `mark` that was made holding `held` on the Electro 5 `serial`.
    fn member(mark: &str, serial: &str, held: Held) -> Member {
        Member {
            keyboard: electro(serial),
            held: Some(held),
            mark: Some(Mark(mark.into())),
        }
    }

    fn off(serial: &str) -> Member {
        Member {
            keyboard: electro(serial),
            held: None,
            mark: None,
        }
    }

    /// The entry numbered `n` by which the member marked `of` holds `held`.
    fn since(of: &str, n: u32, held: &Held) -> Raw {
        let of = Mark(of.into());
        Raw::of(&Since { of, n, held }).unwrap()
    }

    /// The entries one value under [`AGREED`] holds.
    fn agreed(entries: &[Raw]) -> Agreed {
        Agreed::of([Raw::of(&entries).unwrap()])
    }

    #[test]
    fn a_member_and_an_entry_are_stored_as_the_library_keeps_them() {
        let made = member("a", "A1", held(6, 7, &[]));
        let slot = r#""class":4,"spot":{"at":{"bank":0,"slot":6}},"base""#;
        let keyboard = r#"{"model":"Nord Electro 5","serial":"A1"}"#;
        assert_eq!(
            Raw::of(&made).unwrap().as_str(),
            format!(
                r#"{{"keyboard":{keyboard},"held":{{{slot}:{{"crc":7,"len":121}}}},"mark":"a"}}"#
            )
        );
        assert_eq!(
            Raw::of(&off("A1")).unwrap().as_str(),
            format!(r#"{{"keyboard":{keyboard},"held":null}}"#)
        );
        let mut stored = Agreed::default();
        stored.agree(&Mark("a".into()), &held(6, 7, &[1])).unwrap();
        let [entry] = &stored.stored()[..] else {
            panic!("one entry")
        };
        assert_eq!(
            entry.as_str(),
            format!(r#"{{"of":"a","n":1,"held":{{{slot}:{{"crc":1,"len":121}},"past":[7]}}}}"#)
        );
    }

    #[test]
    fn the_marks_one_drawbar_gives_differ_from_each_other_and_from_another_drawbars() {
        let (mut here, mut there) = (Marks::new(1), Marks::new(2));
        let made = [here.next(), here.next(), there.next(), there.next()];
        let distinct: BTreeSet<&Mark> = made.iter().collect();
        assert_eq!(distinct.len(), 4, "{made:?}");
    }

    #[test]
    fn a_member_stands_as_the_entry_that_names_its_mark_and_as_it_was_made_where_none_does() {
        let (made, now) = (held(6, 7, &[]), held(6, 7, &[1, 2]));
        let other = held(9, 7, &[4, 5]);
        let a = member("a", "A1", made.clone());
        let b = member("b", "B2", other.clone());
        let links = |read: Agreed| [read.link(&a), read.link(&b)];
        let as_made = [link("A1", made.clone()), link("B2", other.clone())];
        assert_eq!(links(agreed(&[])), as_made);
        let entries = agreed(&[since("a", 1, &now)]);
        assert_eq!(links(entries), [link("A1", now), link("B2", other)]);
    }

    /// An entry left by a link since unlinked says nothing of a link made again at its
    /// slot, at the same base or another, or of a keep-off.
    #[test]
    fn an_entry_says_nothing_of_a_member_it_does_not_name() {
        let stale = agreed(&[since("a", 2, &held(6, 7, &[1, 2]))]);
        for again in [held(6, 7, &[]), held(6, 50, &[]), held(6, 1, &[])] {
            let made = member("b", "A1", again.clone());
            assert_eq!(stale.link(&made), link("A1", again));
        }
        let kept_off = Link {
            keyboard: electro("A1"),
            held: None,
        };
        assert_eq!(stale.link(&off("A1")), kept_off);
    }

    /// A write of a file's links carries every entry, so the copy of an earlier one can
    /// meet a later one. The one that counts higher stands, whichever of the two helds
    /// it is and wherever its text sorts.
    #[test]
    fn of_two_entries_for_one_member_the_one_that_counts_higher_stands() {
        let made = member("a", "A1", held(6, 7, &[]));
        let (x, y) = (held(6, 7, &[1, 7]), held(6, 7, &[1, 7, 1]));
        let mut sorted_first = BTreeSet::new();
        for (lower, higher) in [(2, 3), (9, 10)] {
            for (stands, other) in [(&x, &y), (&y, &x)] {
                let apart = [since("a", lower, other), since("a", higher, stands)];
                let read = agreed(&apart);
                assert_eq!(read.stored(), apart[1..], "{lower} and {higher}");
                assert_eq!(read.link(&made), link("A1", stands.clone()));
                sorted_first.insert(apart[1] < apart[0]);
            }
        }
        assert_eq!(sorted_first.len(), 2, "the higher sorted first and last");
    }

    /// Three drawbars each stored an entry for one member without the others', so the
    /// three count alike.
    #[test]
    fn of_entries_that_count_alike_the_greatest_as_stored_stands_in_whatever_order_they_are_read() {
        let helds = [held(6, 7, &[2, 3]), held(6, 7, &[1, 2]), held(6, 7, &[9])];
        let [a, b, c] = helds.map(|held| since("a", 4, &held));
        let greatest = [&a, &b, &c].into_iter().max().unwrap().clone();
        let orders = [[&a, &b, &c], [&a, &c, &b], [&b, &a, &c]];
        let orders = orders
            .into_iter()
            .flat_map(|[x, y, z]| [[x, y, z], [z, y, x]]);
        for order in orders {
            let whole = agreed(&order.map(Raw::clone)).stored();
            assert_eq!(whole, std::slice::from_ref(&greatest));
            let apart = order.map(|entry| Raw::of(&[entry]).unwrap());
            assert_eq!(Agreed::of(apart).stored(), whole, "as three values");
        }
    }

    /// The entries a writer reads when it stores one more for the member marked `a`: a
    /// copy of an earlier one, another member's that counts higher, and the one that
    /// stands, whose `held` this build cannot read.
    #[test]
    fn an_entry_counts_one_above_the_highest_that_names_its_mark() {
        let (a, now) = (Mark("a".into()), held(6, 7, &[1, 2, 3]));
        let newer = Raw::new(r#"{"of":"a","n":40,"held":"as a newer drawbar holds one"}"#);
        let other = since("b", 90, &held(9, 7, &[1]));
        let mut read = agreed(&[
            since("a", 5, &held(6, 7, &[1, 2])),
            other.clone(),
            newer.unwrap(),
        ]);
        read.agree(&a, &now).unwrap();
        assert_eq!(read.stored(), [since("a", 41, &now), other]);
    }

    #[test]
    fn an_entry_above_the_highest_count_there_is_is_refused() {
        let (a, now) = (Mark("a".into()), held(6, 7, &[1]));
        let last = since("a", u32::MAX, &held(6, 7, &[]));
        let mut read = agreed(std::slice::from_ref(&last));
        assert_eq!(read.agree(&a, &now), Err(SPENT.to_string()));
        assert_eq!(read.stored(), [last], "as it was");
        let mut below = agreed(&[since("a", u32::MAX - 1, &held(6, 7, &[]))]);
        assert_eq!(below.agree(&a, &now), Ok(()));
        assert_eq!(below.stored(), [since("a", u32::MAX, &now)]);
    }

    /// A mark's entry stays though no member has the mark, as before its link arrives.
    /// One whose `held` this build cannot read stands, and its member is kept off its
    /// keyboard; one whose mark or count it cannot read is kept as it is.
    #[test]
    fn every_marks_highest_entry_and_every_unread_one_stay_stored() {
        let stands = since("a", 2, &held(6, 7, &[1, 2]));
        let earlier = since("a", 1, &held(6, 7, &[1]));
        let orphan = since("b", 1, &held(2, 7, &[1]));
        let newer = r#"{"of":"c","n":7,"held":"as a newer drawbar holds one"}"#;
        let newer = Raw::new(newer).unwrap();
        let unknown = Raw::new(r#"{"from":"a newer drawbar"}"#).unwrap();
        let all = [&stands, &earlier, &orphan, &newer, &unknown].map(Raw::clone);
        let read = agreed(&all);
        let mut kept = vec![stands, orphan, newer, unknown];
        kept.sort();
        assert_eq!(read.stored(), kept);
        let made = member("c", "C3", held(3, 7, &[]));
        let kept_off = Link {
            keyboard: electro("C3"),
            held: None,
        };
        assert_eq!(read.link(&made), kept_off);
    }

    #[test]
    fn a_value_that_is_no_list_holds_no_entry_and_hides_none_of_a_list_beside_it() {
        let other = Raw::new(r#"{"links":"in another shape"}"#).unwrap();
        assert_eq!(Agreed::of([other.clone()]).stored(), []);
        let entry = since("a", 5, &held(6, 7, &[1]));
        let list = Raw::of(&[&entry]).unwrap();
        assert_eq!(Agreed::of([other, list]).stored(), [entry]);
    }

    /// The last member on a keyboard, as stored, is its link. On A1 that is the one made
    /// at checksum 9, though 10 is the greater number; on B2 the link, over the keep-off;
    /// on C3, of two that read alike, the one a newer build stored with a field before
    /// the others. A member this build cannot read is left out.
    #[test]
    fn the_members_of_a_file_are_read_in_the_order_of_their_stored_text() {
        let raw = |member: &Member| Raw::of(member).unwrap();
        let nine = member("a", "A1", held(6, 9, &[]));
        let ten = member("a", "A1", held(6, 10, &[]));
        let linked = member("b", "B2", held(6, 7, &[]));
        let plain = member("c", "C3", held(6, 7, &[]));
        let newer = format!(r#"{{"seen":7,{}"#, &raw(&plain).as_str()[1..]);
        let newer = Raw::new(&newer).unwrap();
        let unread = Raw::new(r#"{"keyboard":"as a newer drawbar names one"}"#).unwrap();
        let stored = [&nine, &linked, &plain, &off("B2"), &ten].map(raw);
        let read =
            [&ten, &nine, &off("B2"), &linked, &plain].map(|member| (raw(member), member.clone()));
        let read = read.into_iter().chain([(newer.clone(), plain.clone())]);
        let stored = stored.into_iter().chain([newer.clone(), unread]);
        assert_eq!(members(stored), Vec::from_iter(read));
    }

    fn at(text: &str) -> RelPath {
        RelPath::new(text).unwrap()
    }

    fn identity(path: &str, bytes: &[u8]) -> Identity {
        Contents.of_bytes(&at(path), bytes)
    }

    fn read(path: &str, len: u64) -> Vec<(u64, u64)> {
        let ranges = Contents.ranges(&at(path), len);
        ranges
            .iter()
            .map(|range| (range.offset, range.len))
            .collect()
    }

    #[test]
    fn a_nord_file_is_read_at_its_head_and_checksum_and_any_other_whole() {
        let big = 10 << 20;
        assert_eq!(read("Grand.npno", big), [(0, HEAD), (big - 2, 2)]);
        assert_eq!(read("Live/A.NE5P", big), [(0, HEAD), (big - 2, 2)]);
        assert_eq!(read("Cello.wav", big), [(0, big)]);
        assert_eq!(read("notes.pdf", big), [(0, big)]);
        assert_eq!(read("Grand", big), [(0, big)]);
        assert_eq!(read("Grand.npno", 1), [(0, 1), (0, 1)]);
    }

    #[test]
    fn a_nord_file_edited_past_the_head_has_another_identity() {
        let piano = crate::testing::piano(64);
        assert!(piano.len() as u64 > HEAD, "{} bytes", piano.len());
        let at = piano.len() - 100;
        let mut edited = piano.clone();
        edited[at] ^= 0xff;
        let body = 0x2c..edited.len();
        let crc = drawbar_format::crc::crc32(&edited[body]);
        edited[0x18..0x1c].copy_from_slice(&crc.to_le_bytes());
        assert_ne!(
            identity("Grand.npno", &piano),
            identity("Grand.npno", &edited)
        );
        assert_eq!(
            identity("Grand.npno", &piano),
            identity("Grand.npno", &piano)
        );
    }

    #[test]
    fn a_change_anywhere_in_a_file_of_another_kind_changes_its_identity() {
        let mut wav = crate::testing::wav_bytes();
        wav.resize(200_000, 7);
        for path in ["Cello.wav", "notes.pdf"] {
            for at in [0, 70_000, 150_000, 199_997] {
                let mut edited = wav.clone();
                edited[at] ^= 1;
                assert_ne!(
                    identity(path, &wav),
                    identity(path, &edited),
                    "{path} at {at}"
                );
            }
        }
    }

    #[test]
    fn files_of_one_head_and_tail_differ_by_length() {
        let a = vec![7; 70_000];
        let b = vec![7; 70_001];
        assert_ne!(identity("a.npno", &a), identity("a.npno", &b));
    }

    #[test]
    fn an_origin_the_library_keeps_comes_back_as_it_was() {
        let at = Location::from_user(4, 2);
        for origin in [
            Origin::Fresh,
            Origin::Device {
                class: ObjectClass::Sample,
                at,
            },
            Origin::Rescued { at },
        ] {
            let came = Came::of(&origin).expect("kept");
            assert_eq!(came.origin().label(), origin.label());
        }
        assert_eq!(Came::of(&Origin::File("a.ne5p".into())), None);
    }

    #[test]
    fn names_compare_as_the_volume_compares_them() {
        use toshokan::Names as _;
        let (upper, lower) = ("Live/Flu\u{308}gel.NPNO", "live/flügel.npno");
        let folding = Volume {
            folds_case: true,
            folds_form: true,
        };
        assert_eq!(folding.key(upper), folding.key(lower));
        let exact = Volume {
            folds_case: false,
            folds_form: false,
        };
        assert_ne!(exact.key(upper), exact.key(lower));
    }

    #[test]
    fn a_volume_is_probed_for_folding_case_as_it_folds_it() {
        let dir = crate::testing::Temp::new();
        std::fs::write(dir.at("probe"), b"").unwrap();
        let folds = dir.at("PROBE").exists();
        assert_eq!(Volume::probe(&dir.0).folds_case, folds);
    }

    #[test]
    fn a_volume_is_probed_by_a_name_in_the_folder_before_its_own() {
        let dir = crate::testing::Temp::new();
        std::fs::write(dir.at("probe"), b"").unwrap();
        assert_eq!(
            desktop::probed(&dir.0),
            Some((dir.0.clone(), "PROBE".to_string()))
        );
    }

    #[test]
    fn an_identity_read_from_a_file_is_the_one_of_its_bytes() {
        let dir = crate::testing::Temp::new();
        let bytes = crate::testing::wav_bytes();
        std::fs::write(dir.at("a.wav"), &bytes).unwrap();
        let mut file = std::fs::File::open(dir.at("a.wav")).unwrap();
        let path = at("a.wav");
        assert_eq!(
            identity_of(&path, &mut file).unwrap(),
            identity("a.wav", &bytes)
        );
    }

    #[test]
    fn every_class_keeps_its_code_and_a_program_slot_is_kept_as_it_was() {
        for (class, code) in CLASSES {
            assert_eq!(
                (class_code(class), class_of(code)),
                (Some(code), class),
                "{class:?}"
            );
        }
        assert_eq!(class_code(ObjectClass::Unknown(3)), None);
        assert_eq!(class_of(42), ObjectClass::Unknown(42));
        // The bytes drawbar 0.10 wrote for this slot's class, as the library keeps them.
        let came = Came::of(&Origin::Device {
            class: ObjectClass::Program,
            at: Location { bank: 1, slot: 7 },
        });
        assert_eq!(
            serde_json::to_string(&came).unwrap(),
            r#"{"from":"slot","class":4,"bank":1,"slot":7}"#
        );
    }

    #[test]
    fn an_origin_with_a_member_a_newer_build_added_reads_as_its_known_kind() {
        let read = |json: &str| serde_json::from_str::<Came>(json).ok();
        assert_eq!(read(r#"{"from":"new","by":"x"}"#), Some(Came::New));
        assert_eq!(
            read(r#"{"from":"slot","class":4,"bank":1,"slot":7,"instrument":"x"}"#),
            Some(Came::Slot {
                class: 4,
                bank: 1,
                slot: 7
            })
        );
        assert_eq!(
            read(r#"{"from":"rescued","bank":1,"slot":7,"instrument":"x"}"#),
            Some(Came::Rescued { bank: 1, slot: 7 })
        );
        assert_eq!(read(r#"{"from":"cloud","bank":1,"slot":7}"#), None);
    }

    #[test]
    fn every_checksummed_extension_is_still_a_cbin_format() {
        for extension in CHECKSUMMED {
            let format = drawbar_format::formats::by_extension(extension);
            let cbin = format.is_some_and(|f| drawbar_format::cbin_formats().any(|t| t == f.tag));
            assert!(cbin, "{extension}");
        }
    }
}
