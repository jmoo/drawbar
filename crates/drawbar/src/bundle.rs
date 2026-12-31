//! Nord bundles, which drawbar holds only on the way in and out: an import unpacks one
//! into a folder of the library, and an export writes one from a selection.

use std::io;
use std::ops::Range;
use std::sync::Arc;

use drawbar_format::bundle::archive::{Directory, DosTime, Entry};
#[cfg(target_arch = "wasm32")]
use drawbar_format::bundle::archive::{Tail, TAIL_MAX};
use drawbar_format::bundle::{manifest, Class, Item, Key, Plan};
use drawbar_format::cbin::Header;
use drawbar_format::components::library_id;
use drawbar_format::{Entity, Program};
use drawbar_usb::{Location, ObjectClass};

use crate::browser::Kind;
use crate::device::DeviceState;
use crate::ondisk::OnDisk;
use crate::store::Outside;
use crate::workspace::{Bytes, LocalEntity, VerifyState, Workspace};

/// The extensions of the bundles Nord Sound Manager writes for an Electro 5.
const EXTENSIONS: [&str; 2] = ["ne5pbundle", "ne5tbundle"];

/// Whether a file of this name is a bundle to import.
pub fn is_bundle(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, extension)| {
        EXTENSIONS
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// One file a bundle holds: its archive path, where its bytes lie in the bundle, and
/// their CRC-32.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Member {
    pub path: String,
    pub bytes: Range<u64>,
    pub crc32: u32,
}

impl Member {
    /// The member's own name, the last part of its archive path.
    pub fn leaf(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }
}

/// The files a bundle holds, its manifest left out, read from its directory without
/// reading any member.
pub async fn members(from: &Outside) -> io::Result<Vec<Member>> {
    let directory = directory(from).await?;
    Ok(directory
        .members
        .into_iter()
        .filter(|member| member.entry.name != manifest::PATH)
        .map(|member| Member {
            path: member.entry.name,
            bytes: member.body,
            crc32: member.entry.crc32,
        })
        .collect())
}

fn invalid(e: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

#[cfg(not(target_arch = "wasm32"))]
async fn directory(from: &Outside) -> io::Result<Directory> {
    let mut file = std::fs::File::open(from)?;
    Directory::read_from(&mut file).map_err(invalid)
}

#[cfg(target_arch = "wasm32")]
async fn directory(from: &Outside) -> io::Result<Directory> {
    use crate::ondisk::slice;
    let len = from.size() as u64;
    let tail = slice(from, len - len.min(TAIL_MAX)..len).await?;
    let tail = Tail::find(&tail, len).map_err(invalid)?;
    let bytes = slice(from, tail.directory.clone()).await?;
    let mut directory = tail.directory(&bytes).map_err(invalid)?;
    for member in &mut directory.members {
        let header = slice(from, member.header.clone()).await?;
        member.check_header(&header).map_err(invalid)?;
    }
    Ok(directory)
}

/// Where an exported member's bytes are.
pub enum Body {
    Held(Bytes),
    Resting(Arc<OnDisk>),
}

/// A bundle laid out from assets on this computer, ready to write.
pub struct Export {
    /// The file name it is offered under.
    pub name: String,
    pub plan: Plan,
    /// One per member of the plan, in its order.
    pub bodies: Vec<Body>,
    /// Assets left out, each with why.
    pub left_out: Vec<String>,
}

/// What laying out a bundle came to.
pub enum Laid {
    Ready(Export),
    /// These assets, checked or perhaps needed, must be read first.
    Read(Vec<u64>),
}

/// Lay out a bundle of `ids`, with every piano, sample and program they need that this
/// computer holds.
///
/// A program names a piano or sample by the id of its name, so one is found by hashing
/// the names of the files here. A set list names programs by slot, so one is found
/// where exactly one program on this computer claims that slot.
pub fn lay_out(ids: &[u64], workspace: &Workspace, device: &DeviceState) -> Result<Laid, String> {
    let mut chosen: Vec<u64> = Vec::new();
    let mut members: Vec<(Item, Body)> = Vec::new();
    let mut left_out = Vec::new();
    let mut to_read: Vec<u64> = Vec::new();
    let mut adding: Vec<u64> = ids.to_vec();
    while !adding.is_empty() {
        for id in adding.drain(..) {
            if chosen.contains(&id) {
                continue;
            }
            chosen.push(id);
            let Some(entity) = workspace.get(id) else {
                continue;
            };
            if entity.unread() || entity.reading() {
                to_read.push(id);
                continue;
            }
            match member(entity, device) {
                Ok((member, unnamed)) => {
                    members.push(member);
                    left_out.extend(unnamed);
                }
                Err(why) => left_out.push(why),
            }
        }
        let provided = |need: &Key| members.iter().any(|(m, _)| m.provides == Some(*need));
        let unmet: Vec<Key> = members
            .iter()
            .flat_map(|(m, _)| m.needs.iter().copied())
            .filter(|need| !provided(need))
            .collect();
        for need in unmet {
            match provider(need, workspace) {
                Provider::One(id) if !chosen.contains(&id) => adding.push(id),
                Provider::Many => {
                    let why = format!(
                        "more than one file on this computer is {}",
                        needed(need, workspace, device)
                    );
                    if !left_out.contains(&why) {
                        left_out.push(why);
                    }
                }
                Provider::Unread(ids) => to_read.extend(ids),
                Provider::One(_) | Provider::None => {}
            }
        }
    }
    if !to_read.is_empty() {
        to_read.sort_unstable();
        to_read.dedup();
        return Ok(Laid::Read(to_read));
    }
    let firmware = device
        .card()
        .and_then(|card| card.firmware)
        .map_or(manifest::ELECTRO5_FIRMWARE, u32::from);
    let items = members.iter().map(|(item, _)| item.clone()).collect();
    let plan = Plan::new(items, firmware).map_err(|e| e.to_string())?;
    let mut bodies = Vec::with_capacity(plan.members.len());
    for item in &plan.members {
        let at = members
            .iter()
            .position(|(m, _)| m.path == item.path)
            .expect("each planned member was laid out");
        bodies.push(members.swap_remove(at).1);
    }
    let root = plan
        .members
        .iter()
        .rev()
        .find(|m| matches!(m.class, Class::SetList | Class::Program))
        .or(plan.members.first())
        .ok_or("nothing checked is a file a bundle carries")?;
    let extension = match root.class {
        Class::SetList => "ne5tbundle",
        _ => "ne5pbundle",
    };
    let stem = root.path.rsplit('/').next().unwrap_or_default();
    let stem = stem.rsplit_once('.').map_or(stem, |(stem, _)| stem);
    Ok(Laid::Ready(Export {
        name: crate::store::names::portable(&format!("{stem}.{extension}")),
        plan,
        bodies,
        left_out,
    }))
}

/// Whether a bundle may carry an asset of this kind. [`lay_out`] decides whether it
/// carries the instrument's file the asset is.
pub fn carries(kind: Kind) -> bool {
    matches!(
        kind,
        Kind::Program | Kind::SetList | Kind::Piano | Kind::Sample
    )
}

/// The member an asset becomes, with the piano it plays that no member can provide, or
/// why it is left out.
fn member(
    entity: &LocalEntity,
    device: &DeviceState,
) -> Result<((Item, Body), Option<String>), String> {
    let carried = || format!("“{}” is not a file a bundle carries", entity.name);
    let (header, body) = match entity.rests() {
        Some(file) => (file.index.header().clone(), Body::Resting(file.clone())),
        None => (
            Header::from_prefix(&entity.bytes).map_err(|_| carried())?,
            Body::Held(entity.bytes.clone()),
        ),
    };
    // What a program or set list needs is in its body, so one not decoded yet is
    // decoded here.
    let owned: Entity;
    let decoded = match (Class::of(&header), entity.entity.as_deref()) {
        (Some(Class::Program | Class::SetList), Some(decoded)) => Some(decoded),
        (Some(Class::Program | Class::SetList), None) => {
            owned = drawbar_format::from_stream(&mut io::Cursor::new(&entity.bytes[..]))
                .map_err(|e| format!("“{}” does not decode: {e}", entity.name))?;
            Some(&owned)
        }
        _ => None,
    };
    let name = crate::device::slot_label(&entity.name).ok_or_else(carried)?;
    let mut item = Item::of(&header, &name, decoded).ok_or_else(carried)?;
    // The instrument's own list of what the slot an object came from needs counts over
    // the file's while the slot still holds these bytes: it can name a piano or sample
    // the file leaves at zero. Confirmed on hardware.
    // A write to the slot drops its list, so a bank unread since a write elsewhere in it
    // still holds what the list was read for.
    let holds = |&(class, at): &(ObjectClass, Location)| {
        let saved = entity.saved.crc32();
        let held = device
            .slot(class, at)
            .map(|info| info.and_then(|info| info.crc32));
        !entity.is_unsaved() && held.is_none_or(|held| held.is_some() && held == saved)
    };
    let listed = crate::device::slot_of(device, entity).filter(holds);
    let mut unnamed = None;
    if let Some(needs) = listed.and_then(|(class, at)| device.needs_of(class, at)) {
        item.needs = needs.to_vec();
    } else if let Some((category, model)) = dialed(decoded) {
        match device.piano_at(category, model) {
            Some(piano) => item.needs.insert(0, Key::Piano(library_id(piano))),
            None => {
                unnamed = Some(format!(
                    "the piano “{name}” plays, as no scan of the instrument names it"
                ))
            }
        }
    }
    Ok(((item, body), unnamed))
}

/// A program's Type and Model dials, where its piano id is 0.
///
/// ⚠️ The Electro 5 plays the piano the id names, and the piano at the dials' position
/// only where the id is 0. Confirmed on hardware.
pub(crate) fn dialed(decoded: Option<&Entity>) -> Option<(u8, usize)> {
    let Some(Entity::Program(Program::Electro5(program))) = decoded else {
        return None;
    };
    let panel = &program.piano_panel;
    let dials = (panel.category.raw(), usize::from(panel.piano_model.as_u8()));
    (panel.id.id() == 0).then_some(dials)
}

/// What a need names, in words: a piano or sample by its name, where a file here or a
/// slot on the instrument goes by its id.
pub fn needed(need: Key, workspace: &Workspace, device: &DeviceState) -> String {
    let named = |class, id| crate::plays::name_of((class, id), workspace, device);
    match need {
        Key::Piano(id) => match named(ObjectClass::Piano, id) {
            Some(name) => format!("“{name}”"),
            None => format!("the piano {id:#010x}"),
        },
        Key::Sample(id) => match named(ObjectClass::Sample, id) {
            Some(name) => format!("“{name}”"),
            None => format!("the sample {id:#010x}"),
        },
        Key::Program(bank, slot) => format!(
            "the program at {}",
            crate::strings::shown(drawbar_usb::Location {
                bank: bank.into(),
                slot: slot.into()
            },)
        ),
    }
}

/// The slots of the attached instrument holding what `export` needs and nothing on this
/// computer provides. A piano or sample more than one slot holds is not among them.
pub fn only_there(
    export: &Export,
    workspace: &Workspace,
    device: &DeviceState,
) -> Vec<(ObjectClass, Location)> {
    let mut there = Vec::new();
    for (_, need) in &export.plan.unmet {
        if !matches!(provider(*need, workspace), Provider::None) {
            continue;
        }
        if let [slot] = holding(*need, device)[..] {
            if !there.contains(&slot) {
                there.push(slot);
            }
        }
    }
    there
}

/// The slots of the attached instrument that hold what `need` names.
fn holding(need: Key, device: &DeviceState) -> Vec<(ObjectClass, Location)> {
    let library = |class, id| {
        crate::device::occupied(device, class)
            .filter(|(_, info)| crate::plays::slot_key(class, &info.name) == (class, id))
            .map(|(at, _)| (class, at))
            .collect()
    };
    match need {
        Key::Piano(id) => library(ObjectClass::Piano, id),
        Key::Sample(id) => library(ObjectClass::Sample, id),
        Key::Program(bank, slot) => {
            let (class, at) = (
                ObjectClass::Program,
                Location {
                    bank: bank.into(),
                    slot: slot.into(),
                },
            );
            let held = device.slot(class, at).flatten();
            held.map(|_| (class, at)).into_iter().collect()
        }
    }
}

/// What `export` leaves out that its members need, a sentence each. A need more than one
/// file here provides is in [`Export::left_out`] instead.
pub fn unmet(export: &Export, workspace: &Workspace, device: &DeviceState) -> Vec<String> {
    let sought = |need| {
        let class = match need {
            Key::Piano(_) => ObjectClass::Piano,
            Key::Sample(_) => ObjectClass::Sample,
            Key::Program(..) => ObjectClass::Program,
        };
        match holding(need, device).len() {
            _ if !device.connected() => "is not on this computer, and no instrument is attached",
            0 if device.read_whole(class) => "is on neither this computer nor the instrument",
            0 => "is not on this computer, and the instrument is not fully read yet",
            1 => "is not on this computer",
            _ => "is not on this computer, and more than one slot holds it",
        }
    };
    let unmet = export.plan.unmet.iter();
    unmet
        .filter(|(_, need)| !matches!(provider(*need, workspace), Provider::Many))
        .map(|(path, need)| {
            let stem = path.rsplit('/').next().unwrap_or(path);
            let program = crate::device::slot_label(stem).unwrap_or_default();
            format!(
                "Left out: {}, which “{program}” plays, {}.",
                needed(*need, workspace, device),
                sought(*need)
            )
        })
        .collect()
}

/// Who on this computer provides a need.
enum Provider {
    One(u64),
    /// More than one asset does, so none is picked.
    Many,
    /// None that has been read does, and these programs are still to be read.
    Unread(Vec<u64>),
    None,
}

/// The asset on this computer that provides `need`.
fn provider(need: Key, workspace: &Workspace) -> Provider {
    let library = |key| {
        workspace
            .entities()
            .iter()
            .filter(|e| crate::plays::key_of(e) == Some(key))
            .map(|e| e.id)
            .collect()
    };
    let found: Vec<u64> = match need {
        Key::Piano(id) => library((ObjectClass::Piano, id)),
        Key::Sample(id) => library((ObjectClass::Sample, id)),
        Key::Program(bank, slot) => workspace
            .entities()
            .iter()
            .filter(|e| match e.entity.as_deref() {
                Some(Entity::Program(Program::Electro5(file))) => {
                    file.header.slot() == (bank, slot)
                }
                _ => false,
            })
            .map(|e| e.id)
            .collect(),
    };
    // A program not read yet may claim the slot too, unless it could not be read.
    let unread: Vec<u64> = match need {
        Key::Program(..) => workspace
            .entities()
            .iter()
            .filter(|e| e.unread() || e.reading())
            .filter(|e| e.format_tag() == "ne5p" && !matches!(e.verify(), VerifyState::NotRead(_)))
            .map(|e| e.id)
            .collect(),
        Key::Piano(_) | Key::Sample(_) => Vec::new(),
    };
    match (found.as_slice(), unread.is_empty()) {
        (_, false) => Provider::Unread(unread),
        ([one], true) => Provider::One(*one),
        ([], true) => Provider::None,
        (_, true) => Provider::Many,
    }
}

/// The entries of `export`'s members, then its manifest's, each stamped `modified`.
async fn entries(export: &Export, manifest: &[u8], modified: DosTime) -> io::Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for (item, body) in export.plan.members.iter().zip(&export.bodies) {
        let (len, crc) = match body {
            Body::Held(bytes) => (bytes.len() as u64, drawbar_format::crc::crc32(bytes)),
            Body::Resting(file) => (file.len, file.crc_now().await?),
        };
        entries.push(entry(&item.path, len, crc, modified)?);
    }
    let crc = drawbar_format::crc::crc32(manifest);
    entries.push(entry(manifest::PATH, manifest.len() as u64, crc, modified)?);
    Ok(entries)
}

fn entry(path: &str, len: u64, crc: u32, modified: DosTime) -> io::Result<Entry> {
    let size = u32::try_from(len).map_err(|_| invalid(format!("{path} is over 4 GiB")))?;
    Ok(Entry::new(path.to_string(), size, crc, modified))
}

fn now() -> DosTime {
    crate::work::unix_seconds()
        .and_then(|seconds| DosTime::from_unix(seconds.into()))
        .unwrap_or_default()
}

/// Ask where to save `export`, and write it there. Returns what to say once it is
/// written.
#[cfg(not(target_arch = "wasm32"))]
pub async fn write(export: Export) -> io::Result<String> {
    let Some(handle) = rfd::AsyncFileDialog::new()
        .set_file_name(&export.name)
        .save_file()
        .await
    else {
        return Ok(format!("{}: save canceled", export.name));
    };
    write_to(&export, handle.path()).await?;
    Ok(format!("wrote {}", handle.file_name()))
}

/// Write `export` to `path`, each member streamed from where it is, through a sibling
/// file renamed over `path` once it is whole.
#[cfg(not(target_arch = "wasm32"))]
pub async fn write_to(export: &Export, path: &std::path::Path) -> io::Result<()> {
    use drawbar_format::bundle::archive::Writer;
    use std::io::Write as _;

    let manifest = export.plan.manifest.to_bytes();
    let entries = entries(export, &manifest, now()).await?;
    let mut temp = path.as_os_str().to_owned();
    temp.push(".tmp");
    let temp = std::path::PathBuf::from(temp);
    let wrote = (|| -> io::Result<()> {
        let mut writer = Writer::new(io::BufWriter::new(std::fs::File::create(&temp)?));
        let mut entries = entries.into_iter();
        for body in &export.bodies {
            let entry = entries.next().expect("an entry per member");
            match body {
                Body::Held(bytes) => writer.member(entry, &mut &bytes[..]),
                Body::Resting(file) => writer.member(entry, &mut file.reader()),
            }
            .map_err(invalid)?;
        }
        let entry = entries.next().expect("an entry for the manifest");
        writer.member(entry, &mut &manifest[..]).map_err(invalid)?;
        writer.finish(&[]).map_err(invalid)?.flush()?;
        std::fs::rename(&temp, path)
    })();
    if wrote.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    wrote
}

/// Hand `export` to the browser's downloads as one file assembled from parts: each
/// member a file the library rests in or bytes this tab holds, between the headers and
/// directory written here, so no member passes through this tab whole.
#[cfg(target_arch = "wasm32")]
pub async fn write(export: Export) -> io::Result<String> {
    use drawbar_format::bundle::archive::Frame;

    let manifest = export.plan.manifest.to_bytes();
    let entries = entries(&export, &manifest, now()).await?;
    let frame = Frame::new(&entries, &[]).map_err(invalid)?;
    let parts = js_sys::Array::new();
    let bytes = |bytes: &[u8]| js_sys::Uint8Array::from(bytes);
    for (header, body) in frame.headers.iter().zip(&export.bodies) {
        parts.push(&bytes(header));
        match body {
            Body::Held(held) => parts.push(&bytes(held)),
            Body::Resting(file) => {
                let file = file
                    .snapshot()
                    .ok_or_else(|| io::Error::other("drawbar no longer reads a member's file"))?;
                parts.push(&file)
            }
        };
    }
    parts.push(&bytes(frame.headers.last().expect("the manifest's header")));
    parts.push(&bytes(&manifest));
    parts.push(&bytes(&frame.trailer));
    let blob = web_sys::Blob::new_with_u8_array_sequence(&parts)
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    crate::workspace::hand_over(&export.name, &blob)
        .map_err(|e| io::Error::other(format!("{e:?}")))?;
    Ok(format!("downloaded {}", export.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bundle_is_named_by_its_extension() {
        assert!(is_bundle("B3 Split.ne5tbundle"));
        assert!(is_bundle("foo.NE5PBUNDLE"));
        assert!(!is_bundle("foo.ne5p"));
        assert!(!is_bundle("ne5pbundle"));
    }

    #[test]
    fn a_program_copied_from_a_slot_needs_what_the_slot_lists_only_while_the_slot_holds_it() {
        use crate::device::Device;
        use crate::log::Log;
        use crate::workspace::{Fresh, Origin};
        use drawbar_usb::wire::Dependency;

        let (class, at) = (ObjectClass::Program, Location { bank: 6, slot: 0 });
        let (in_file, in_slot) = (0x0a0b_0c0d, 0x0102_0304);
        let ctx = crate::testing::context();
        let mut log = Log::default();
        let mut workspace = Workspace::new(ctx.clone());
        let fresh = Fresh::Program.bytes().unwrap();
        let (_, bytes) =
            crate::fields::apply(&fresh, &[("piano_panel.id".into(), in_file.to_string())])
                .unwrap();
        let id = workspace.ingest(
            "Edited.ne5p".into(),
            Origin::Device { class, at },
            bytes,
            &mut log,
        );
        let mut device = Device::new(ctx);
        device.pretend_attached();
        let print = workspace.get(id).unwrap().saved_print().unwrap();
        crate::device::link_copy(&device.state, &mut workspace, id, class, at, print);
        let entity = workspace.get(id).unwrap();
        let saved = print.crc;
        device.pretend_deps(
            class,
            at,
            vec![Dependency {
                flag: 1,
                class: ObjectClass::Piano,
                id: in_slot,
                name: "EP 1".into(),
                location: None,
            }],
        );
        let needs = |device: &Device| {
            let ((item, _), _) = member(entity, &device.state).unwrap();
            item.needs
        };

        device.pretend_bodies(class, 7, &[Some(("Edited", saved))]);
        assert_eq!(
            needs(&device),
            [Key::Piano(in_slot)],
            "the slot holds the file"
        );

        device.pretend_bodies(class, 7, &[Some(("Edited", saved ^ 1))]);
        assert_eq!(
            needs(&device),
            [Key::Piano(in_file)],
            "the slot holds another body"
        );
    }

    /// 0x92e0cba2 is the `library_id` of `drawbar-tine`.
    #[test]
    fn a_program_whose_piano_id_is_zero_needs_the_piano_its_dials_pick() {
        use crate::device::Device;
        use crate::log::Log;
        use crate::workspace::{Fresh, Origin};

        let ctx = crate::testing::context();
        let mut log = Log::default();
        let mut workspace = Workspace::new(ctx.clone());
        let dials = [
            ("piano_panel.id".into(), "0".into()),
            ("piano_panel.category".into(), "Upright".into()),
            ("piano_panel.piano_model".into(), "2".into()),
        ];
        let bytes = crate::fields::apply(&Fresh::Program.bytes().unwrap(), &dials)
            .unwrap()
            .1;
        let id = workspace.ingest("Dialed.ne5p".into(), Origin::Fresh, bytes, &mut log);
        let entity = workspace.get(id).unwrap();
        let mut device = Device::new(ctx);
        let laid = |device: &Device| {
            let ((item, _), unnamed) = member(entity, &device.state).unwrap();
            (item.needs, unnamed)
        };

        let (needs, unnamed) = laid(&device);
        assert_eq!(needs, []);
        assert!(
            unnamed.as_deref().is_some_and(|why| why.contains("Dialed")),
            "{unnamed:?}"
        );

        device.pretend_scanned(ObjectClass::Piano, 2, &["Upright U1", "", "drawbar-tine"]);
        assert_eq!(laid(&device), (vec![Key::Piano(0x92e0_cba2)], None));
    }
}
