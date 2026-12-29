//! The accessor-backed editors: bodies whose settable fields come from typed
//! accessors instead of the generated registry. These are the sample instrument,
//! the set list, and the Sample Editor project. Each takes `--set path=value`,
//! with paths named the way `drawbar-cli inspect` prints the same things.

use drawbar_format::cbin::Cbin;
use drawbar_format::formats::ne5::{program, song, Song};
use drawbar_format::formats::nsmpproj::{PathError, Project, MAX_VELOCITY};
use drawbar_format::note;
use drawbar_format::Sample;

use crate::ui::Ui;

/// One settable field: its path, its current value, and what it takes. `--fields`
/// prints these as a table or as JSON.
pub struct Row {
    pub path: String,
    pub value: String,
    pub accepts: Accepts,
    /// Present for a field the generated registry declares.
    pub declared: Option<Declared>,
}

/// What `--set` takes for one field.
pub enum Accepts {
    /// Every value, spelled as `--set` takes it.
    OneOf(Vec<String>),
    /// A description, where the values cannot be listed.
    Described(String),
}

impl From<&str> for Accepts {
    fn from(description: &str) -> Accepts {
        Accepts::Described(description.into())
    }
}

impl std::fmt::Display for Accepts {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Accepts::OneOf(values) => f.write_str(&drawbar_format::fields::accepted(values)),
            Accepts::Described(description) => f.write_str(description),
        }
    }
}

/// The table columns only a registry field has.
pub struct Declared {
    pub placement: &'static str,
    pub control: String,
    /// The value as `drawbar-cli inspect` renders it.
    pub display: String,
}

/// One row of `--fields --json`.
#[derive(serde::Serialize)]
pub struct JsonRow<'a> {
    path: &'a str,
    value: &'a str,
    /// Empty where [`Accepts::Described`] stands in for a list.
    accepts: &'a [String],
}

impl<'a> From<&'a Row> for JsonRow<'a> {
    fn from(row: &'a Row) -> JsonRow<'a> {
        JsonRow {
            path: &row.path,
            value: &row.value,
            accepts: match &row.accepts {
                Accepts::OneOf(values) => values,
                Accepts::Described(_) => &[],
            },
        }
    }
}

/// Column the values line up in, wide enough for the longest registry path.
pub const PATH_WIDTH: usize = 40;

/// A body whose fields can be listed and set.
pub trait Fields {
    fn rows(&self) -> Result<Vec<Row>, String>;
    fn set(&mut self, path: &str, value: &str) -> Result<(), String>;
}

/// The `--fields` table, header first. Registry fields add their placement and
/// control columns.
pub fn table(ui: &Ui, rows: &[Row]) -> Vec<String> {
    let header = if rows.iter().any(|row| row.declared.is_some()) {
        format!(
            "{:<PATH_WIDTH$} {:<12} {:<14} {:<28} {}",
            "path", "bits", "control", "value", "accepts"
        )
    } else {
        format!("{:<PATH_WIDTH$} {:<40} {}", "path", "value", "accepts")
    };
    let line = |row: &Row| match &row.declared {
        Some(declared) => {
            let value = if row.value == declared.display {
                row.value.clone()
            } else {
                format!("{} {}", row.value, ui.dim(&declared.display))
            };
            format!(
                "{:<PATH_WIDTH$} {:<12} {:<14} {value:<28} {}",
                row.path,
                declared.placement,
                ui.dim(&declared.control),
                row.accepts,
            )
        }
        None => format!(
            "{:<PATH_WIDTH$} {:<40} {}",
            row.path, row.value, row.accepts
        ),
    };
    std::iter::once(header)
        .chain(rows.iter().map(line))
        .collect()
}

/// List the fields (`--fields`, returning `None`) or apply every `--set`,
/// returning how many fields changed.
///
/// Every edit goes through here: file or slot, noun or file verb,
/// accessor-backed body or generated registry.
pub fn stage(
    ui: &Ui,
    fields: bool,
    json: bool,
    sets: &[String],
    editor: &mut dyn Fields,
) -> Result<Option<usize>, String> {
    if fields {
        if !sets.is_empty() {
            return Err("--fields lists and writes nothing; drop it to apply --set".into());
        }
        let rows = editor.rows()?;
        if json {
            ui.json(&rows.iter().map(JsonRow::from).collect::<Vec<_>>())?;
        } else {
            table(ui, &rows).into_iter().for_each(|line| ui.out(line));
        }
        return Ok(None);
    }
    if sets.is_empty() {
        return Err("nothing to do: pass --set PATH=VALUE, or --fields to see what exists".into());
    }

    // Every change lands before anything is written, so a bad path or an
    // out-of-range value cannot leave a half-edited body behind.
    let before = editor.rows()?;
    for assignment in sets {
        let (path, value) = assignment
            .split_once('=')
            .ok_or_else(|| format!("expected PATH=VALUE, got {assignment:?}"))?;
        editor.set(path.trim(), value.trim())?;
    }
    crate::edit::warn_on_sticky_pairs(ui, sets);
    let after = editor.rows()?;

    let mut changed = 0;
    for (b, a) in before.iter().zip(&after) {
        // Compare stored values, not their display: two stored values can display
        // the same way, and the stored value is what gets written.
        if b.value != a.value {
            changed += 1;
            ui.out(format!(
                "{:<PATH_WIDTH$} {} -> {}",
                a.path,
                b.value,
                ui.bold(&a.value)
            ));
        }
    }
    Ok(Some(changed))
}

const NOTE_ACCEPTS: &str = "a note name (C4, F#3) or 0-127";

fn unknown(path: &str) -> String {
    format!("unknown field {path:?}; --fields lists what exists")
}

/// `zone3` → 3, for any label, in the 1-based numbering every listing uses.
///
/// The result is as wide as the ids the formats store, so an id too large for
/// that is not a path, and cannot wrap around to name another block.
fn indexed(part: &str, label: &str) -> Option<u32> {
    part.strip_prefix(label)
        .and_then(|n| n.parse().ok())
        .filter(|&n| n >= 1)
}

/// The boolean words registry fields take, so both kinds of editor accept the same
/// ones.
const SWITCH_ACCEPTS: &str = "on or off";

fn switch(v: bool) -> String {
    v.to_string()
}

/// The sample instrument: its name where the instrument stores one, plus each
/// zone's root key and boundaries where the keyboard layout can be edited without
/// leaving another map stale. `low_note` is listed only where the generation
/// stores one; elsewhere zones tile and a zone's bottom follows from the one below
/// it.
pub struct SampleEditor<'a>(pub &'a mut Sample);

impl Fields for SampleEditor<'_> {
    fn rows(&self) -> Result<Vec<Row>, String> {
        let sample = &self.0;
        let mut out = Vec::new();
        if sample.name_is_editable() {
            out.push(Row {
                path: "name".into(),
                value: sample.name().map_err(|e| e.to_string())?,
                accepts: Accepts::Described(format!("up to {} bytes", sample.max_name_len())),
                declared: None,
            });
        }
        if !sample.zones_are_editable() {
            return Ok(out);
        }
        for (i, zone) in sample
            .zones()
            .map_err(|e| e.to_string())?
            .iter()
            .enumerate()
        {
            let n = i + 1;
            out.push(Row {
                path: format!("zone{n}.root_key"),
                value: note::name(zone.root_key),
                accepts: NOTE_ACCEPTS.into(),
                declared: None,
            });
            out.push(Row {
                path: format!("zone{n}.top_note"),
                value: note::name(zone.top_note),
                accepts: NOTE_ACCEPTS.into(),
                declared: None,
            });
            if let Some(low) = zone.low_note {
                out.push(Row {
                    path: format!("zone{n}.low_note"),
                    value: note::name(low),
                    accepts: NOTE_ACCEPTS.into(),
                    declared: None,
                });
            }
        }
        Ok(out)
    }

    fn set(&mut self, path: &str, value: &str) -> Result<(), String> {
        let sample = &mut self.0;
        if path == "name" {
            if !sample.name_is_editable() {
                return Err(
                    "name: this instrument stores no name; --fields lists what can be edited"
                        .into(),
                );
            }
            return sample.set_name(value).map_err(|e| e.to_string());
        }
        if !sample.zones_are_editable() {
            return Err(format!(
                "{path}: this instrument's zones cannot be edited; --fields lists what can"
            ));
        }
        let (zone, field) = path.split_once('.').ok_or_else(|| unknown(path))?;
        let index = indexed(zone, "zone").ok_or_else(|| unknown(path))?;
        // Checked here so the message speaks the CLI's 1-based numbering, not
        // the format crate's 0-based one.
        let zones = sample.zones().map_err(|e| e.to_string())?.len();
        let at = usize::try_from(index - 1)
            .ok()
            .filter(|&at| at < zones)
            .ok_or_else(|| format!("no zone {index}: the instrument has {zones}"))?;
        let value = note::parse(value)?;
        match field {
            "root_key" => sample.set_root_key(at, value),
            "top_note" => sample.set_zone_top_note(at, value),
            "low_note" => sample.set_zone_low_note(at, value),
            _ => return Err(unknown(path)),
        }
        .map_err(|e| e.to_string())
    }
}

/// The set list: the four program slots it points at, spelled `BANK:SLOT` the
/// way the instrument shows them.
pub struct SongEditor<'a>(pub &'a mut Cbin<Song>);

impl Fields for SongEditor<'_> {
    fn rows(&self) -> Result<Vec<Row>, String> {
        Ok(song::Slot::ALL
            .into_iter()
            .enumerate()
            .map(|(n, slot)| {
                let (bank, at) = self.0.get(slot).inner();
                Row {
                    path: format!("slot{}", n + 1),
                    value: format!("{}:{}", bank + 1, at + 1),
                    accepts: Accepts::Described(format!(
                        "a program slot, BANK:SLOT (1:1 .. {}:{})",
                        program::BANK_COUNT,
                        program::SLOT_COUNT
                    )),
                    declared: None,
                }
            })
            .collect())
    }

    fn set(&mut self, path: &str, value: &str) -> Result<(), String> {
        let slot = indexed(path, "slot")
            .and_then(|n| song::Slot::at(usize::try_from(n - 1).ok()?))
            .ok_or_else(|| unknown(path))?;
        let at = crate::slot::parse(value)?;
        let in_range = |n: u32| {
            u16::try_from(n).map_err(|_| {
                format!(
                    "{path}: {value:?} is not a program slot (1:1 .. {}:{})",
                    program::BANK_COUNT,
                    program::SLOT_COUNT
                )
            })
        };
        let target: program::Location = (in_range(at.bank)?, in_range(at.slot)?)
            .try_into()
            .map_err(|e| format!("{path}: {e}"))?;
        self.0.set(slot, target);
        Ok(())
    }
}

const FRAMES: &str = "a position in frames";
const WHOLE: &str = "a whole number";
const STORED: &str = "a whole number, 0-255";
const GAIN: &str = "a gain, 0 or more";
const DECAY: &str = "a decay, 0 or more";
const PERCENT: &str = "a percentage of the loop's length";

/// The Sample Editor project: the instrument name, each zone's root key and
/// key range, each stroke's trim, loop, gain and velocity window, the
/// instrument's velocity defaults, and each audio file's path.
///
/// Zones and files are addressed by the ids `drawbar-cli inspect` prints, and a stroke
/// by the global id that both blocks holding it use.
pub struct ProjectEditor<'a>(pub &'a mut Project);

impl Fields for ProjectEditor<'_> {
    fn rows(&self) -> Result<Vec<Row>, String> {
        let project = &self.0;
        let mut out = vec![Row {
            path: "name".into(),
            value: project.name().map_err(|e| e.to_string())?,
            accepts: "the instrument's name".into(),
            declared: None,
        }];
        for zone in project.zones().map_err(|e| e.to_string())? {
            let id = zone.zone_id;
            for (field, value) in [
                ("root_key", zone.root_key),
                ("bottom_note", zone.bottom_note),
                ("top_note", zone.top_note),
            ] {
                out.push(Row {
                    path: format!("zone{id}.{field}"),
                    value: note::name(value),
                    accepts: NOTE_ACCEPTS.into(),
                    declared: None,
                });
            }
        }
        for file in project.audio_files().map_err(|e| e.to_string())? {
            out.push(Row {
                path: format!("file{}.path", file.id),
                value: file.path,
                accepts: "a path the editor resolves from the project's directory".into(),
                declared: None,
            });
        }

        // The trim and loop points come from the `common_stroke`, gain and the
        // velocity window from the `map_stroke` under the same global id.
        let played: Vec<_> = project
            .zones()
            .map_err(|e| e.to_string())?
            .into_iter()
            .flat_map(|z| z.strokes)
            .collect();
        let velocity = format!("0-{MAX_VELOCITY}");
        for s in project.strokes().map_err(|e| e.to_string())? {
            let id = s.global_id;
            let map = played
                .iter()
                .find(|z| z.global_id == id)
                .ok_or_else(|| format!("stroke {id} is in no zone's map"))?;
            for (field, value, accepts) in [
                ("start", s.start.to_string(), FRAMES),
                ("stop", s.stop.to_string(), FRAMES),
                ("gain", map.gain.to_string(), GAIN),
                ("velocity_min", map.velocity.0.to_string(), &velocity),
                ("velocity_max", map.velocity.1.to_string(), &velocity),
                ("loop_enabled", switch(s.loop_enabled), SWITCH_ACCEPTS),
                ("loop_start", s.loop_start.to_string(), FRAMES),
                ("loop_length", s.loop_length.to_string(), FRAMES),
                ("loop_crossfade", s.loop_crossfade.to_string(), FRAMES),
                (
                    "loop_crossfade_mode",
                    s.loop_crossfade_mode.to_string(),
                    WHOLE,
                ),
                (
                    "loop_decay_enabled",
                    switch(s.loop_decay_enabled),
                    SWITCH_ACCEPTS,
                ),
                ("loop_decay", s.loop_decay.to_string(), DECAY),
                ("loop_detune", s.loop_detune.to_string(), WHOLE),
                (
                    "short_loop_enabled",
                    switch(s.short_loop_enabled),
                    SWITCH_ACCEPTS,
                ),
                ("short_loop_length", s.short_loop_length.to_string(), FRAMES),
                (
                    "short_loop_crossfade",
                    s.short_loop_crossfade.to_string(),
                    PERCENT,
                ),
                (
                    "short_loop_uses_pitch",
                    switch(s.short_loop_uses_pitch),
                    SWITCH_ACCEPTS,
                ),
            ] {
                out.push(Row {
                    path: format!("stroke{id}.{field}"),
                    value,
                    accepts: accepts.into(),
                    declared: None,
                });
            }
        }

        let defaults = project.velocity_defaults().map_err(|e| e.to_string())?;
        for (field, value) in [
            ("attack_amount", defaults.attack_amount),
            ("amplitude", defaults.amplitude),
            ("timbre", defaults.timbre),
        ] {
            out.push(Row {
                path: format!("velocity.{field}"),
                value: value.to_string(),
                accepts: STORED.into(),
                declared: None,
            });
        }
        Ok(out)
    }

    fn set(&mut self, path: &str, value: &str) -> Result<(), String> {
        self.0.set_path(path, value).map_err(|e| match e {
            PathError::Unknown => unknown(path),
            PathError::NoZone(id) => {
                format!("no zone {id}; --fields lists the ids this project holds")
            }
            PathError::Refused(e) => format!("{path}: {e}"),
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use drawbar_format::cbin::Header;
    use drawbar_format::formats::ne5;
    use drawbar_format::formats::nsmp::codec::Layout;
    use drawbar_format::formats::nsmp::{self, encode, section, SampleV3};
    use drawbar_format::formats::nsmpproj::NewZone;

    pub(crate) fn project() -> Project {
        Project::new(
            "Marimba",
            &[
                NewZone {
                    path: "low.wav".into(),
                    sample_rate: 44100,
                    frames: 44100,
                    root_key: 48,
                },
                NewZone {
                    path: "high.wav".into(),
                    sample_rate: 44100,
                    frames: 44100,
                    root_key: 72,
                },
            ],
            0,
        )
        .unwrap()
    }

    fn sample_with_key_map() -> Sample {
        let count_at = nsmp::zone::Wide::V21.count_at().unwrap();
        let quad = |key: usize| 6 + key * 10 + 6;
        let mut map = vec![0u8; count_at + 1 + 2 * 16 + 2];
        for key in 0..128 {
            map[quad(key)..][..4].fill(key as u8);
        }
        let record = count_at + 1;
        map[count_at] = 2;
        for key in 48..=60 {
            map[quad(key)..][..3].fill(62);
        }
        for key in 61..=84 {
            map[quad(key)..][..3].fill(60);
        }
        for (i, (root, top, low, gid)) in [(60, 60, 48, 9u32), (62, 84, 61, 10)]
            .into_iter()
            .enumerate()
        {
            let at = record + i * 16;
            map[at] = root;
            map[at + 1] = top;
            map[at + 2] = low;
            map[at + 8..at + 12].copy_from_slice(&gid.to_be_bytes());
        }

        Sample::V3(Cbin {
            header: Header::new("nsmp", (0, 0), 400),
            body: SampleV3 {
                sections: vec![
                    section::Section4 {
                        tag: *section::HDR4,
                        version: 1,
                        payload: vec![0; 76],
                    },
                    section::Section4 {
                        tag: *section::MAP4,
                        version: 21,
                        payload: map,
                    },
                    section::Section4 {
                        tag: *section::STK4,
                        version: 1,
                        payload: vec![0, 0, 0, 9, 0, 60],
                    },
                    section::Section4 {
                        tag: *section::STK4,
                        version: 1,
                        payload: vec![0, 0, 0, 10, 0, 62],
                    },
                ],
            },
        })
    }

    #[test]
    fn a_registry_row_prints_bits_control_its_display_and_a_long_list_as_a_range() {
        let row = Row {
            path: "center_panel.gain".into(),
            value: "0x40".into(),
            accepts: Accepts::OneOf((0..=127).map(|n: u8| n.to_string()).collect()),
            declared: Some(Declared {
                placement: "8..=14",
                control: "knob 0-10".into(),
                display: "64".into(),
            }),
        };
        assert_eq!(
            table(&Ui::piped(), &[row]),
            [
                "path                                     bits         control        value                        accepts",
                "center_panel.gain                        8..=14       knob 0-10      0x40 64                      0 .. 127",
            ]
        );
    }

    /// A signed field lists its negative half last, and `--fields` still prints its range
    /// from low to high.
    #[test]
    fn a_long_signed_list_prints_low_to_high() {
        let accepts = Accepts::OneOf((0..=30).chain(-30..=-1).map(|n| n.to_string()).collect());
        assert_eq!(accepts.to_string(), "-30 .. 30");
    }

    #[test]
    fn an_accessor_row_prints_path_value_and_its_description() {
        let row = Row {
            path: "slot1".into(),
            value: "1:1".into(),
            accepts: "a program slot, BANK:SLOT (1:1 .. 8:50)".into(),
            declared: None,
        };
        assert_eq!(
            table(&Ui::piped(), &[row]),
            [
                "path                                     value                                    accepts",
                "slot1                                    1:1                                      a program slot, BANK:SLOT (1:1 .. 8:50)",
            ]
        );
    }

    /// A wide sample whose `map` is too short to hold a zone table.
    fn sample_with_unreadable_map() -> Sample {
        let Sample::V3(mut body) = sample_with_key_map() else {
            unreachable!()
        };
        section::find_mut(&mut body.body.sections, section::MAP4)
            .unwrap()
            .payload = vec![0; 8];
        Sample::V3(body)
    }

    #[test]
    fn uneditable_zone_paths_are_not_listed() {
        let mut sample = sample_with_unreadable_map();
        let rows = SampleEditor(&mut sample).rows().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].path, "name");
    }

    /// A path `--fields` does not list is not settable either: the listing is the
    /// contract, and the name stays settable whatever the key map says.
    #[test]
    fn uneditable_zone_paths_are_not_settable_either() {
        let mut sample = sample_with_unreadable_map();
        let err = SampleEditor(&mut sample)
            .set("zone1.root_key", "C4")
            .unwrap_err();
        assert!(err.contains("cannot be edited"), "{err}");
        SampleEditor(&mut sample).set("name", "Marimba").unwrap();
        assert_eq!(sample.name().unwrap(), "Marimba");
    }

    /// An instrument of `layout`, with its `hdr` cut to `hdr_len` bytes when given.
    pub(crate) fn encoded(layout: Layout, hdr_len: Option<usize>) -> Sample {
        let mut sample = encode::instrument(
            &[0i16; encode::MIN_FRAMES],
            &encode::Options::new("Tone").layout(layout),
        )
        .unwrap();
        if let Some(len) = hdr_len {
            match &mut sample {
                Sample::V2(s) => section::find_mut(&mut s.body.sections, section::HDR)
                    .expect("the encoder writes a hdr")
                    .payload
                    .truncate(len),
                Sample::V3(s) => section::find_mut(&mut s.body.sections, section::HDR4)
                    .expect("the encoder writes a hdr4")
                    .payload
                    .truncate(len),
            }
        }
        sample
    }

    /// Every path `--fields` lists takes the value it lists, so the listing and
    /// `--set` agree on what exists.
    fn assert_every_listed_path_is_settable(sample: &mut Sample) {
        let rows = SampleEditor(sample).rows().unwrap();
        for row in rows {
            SampleEditor(sample)
                .set(&row.path, &row.value)
                .unwrap_or_else(|e| {
                    panic!("--fields lists {}, and --set refuses it: {e}", row.path)
                });
        }
    }

    /// A `hdr` that stops short of the name field lists no name and refuses one,
    /// where a whole `hdr` lists and takes it.
    fn assert_name_listed_only_where_stored(layout: Layout, short_hdr: usize) {
        let mut named = encoded(layout, None);
        assert_every_listed_path_is_settable(&mut named);
        SampleEditor(&mut named).set("name", "Marimba").unwrap();
        assert_eq!(named.name().unwrap(), "Marimba");

        let mut nameless = encoded(layout, Some(short_hdr));
        assert_every_listed_path_is_settable(&mut nameless);
        let rows = SampleEditor(&mut nameless).rows().unwrap();
        assert!(
            rows.iter().all(|r| r.path != "name"),
            "{layout:?}: a hdr of {short_hdr} bytes lists a name"
        );
        let err = SampleEditor(&mut nameless)
            .set("name", "Marimba")
            .expect_err("a hdr without a name field refuses a name");
        assert!(err.contains("no name"), "{err}");
    }

    /// Sample Library 1 instruments store an 18-byte `hdr` with no name field.
    #[test]
    fn v2_lists_a_name_only_where_its_hdr_stores_one() {
        assert_name_listed_only_where_stored(Layout::V2, 18);
    }

    #[test]
    fn v3_lists_a_name_only_where_its_hdr_stores_one() {
        assert_name_listed_only_where_stored(Layout::V3, 10);
    }

    #[test]
    fn v4_lists_a_name_only_where_its_hdr_stores_one() {
        assert_name_listed_only_where_stored(Layout::V4, 10);
    }

    /// The zone paths the listing prints come back out of it holding what was
    /// set, and a zone past the last one is refused rather than editing another.
    #[test]
    fn sample_zone_paths_round_trip_and_stop_at_the_last_zone() {
        let mut sample = sample_with_key_map();
        {
            let mut editor = SampleEditor(&mut sample);
            editor.set("zone1.root_key", "B3").unwrap();
            editor.set("zone2.top_note", "C7").unwrap();
            let err = editor.set("zone3.root_key", "C4").unwrap_err();
            assert!(err.contains("no zone 3"), "{err}");
        }
        let rows = SampleEditor(&mut sample).rows().unwrap();
        let value = |path: &str| {
            rows.iter()
                .find(|r| r.path == path)
                .unwrap_or_else(|| panic!("{path} is not listed"))
                .value
                .clone()
        };
        assert_eq!(value("zone1.root_key"), "B3");
        assert_eq!(value("zone2.top_note"), "C7");
    }

    /// The paths a listing prints are the paths `set` takes, ids included.
    #[test]
    fn project_paths_round_trip_from_the_listing() {
        let mut project = project();
        let rows = ProjectEditor(&mut project).rows().unwrap();
        let paths: Vec<&str> = rows.iter().map(|r| r.path.as_str()).collect();
        assert!(paths.contains(&"name"), "{paths:?}");
        // Ids rise with the root key from FIRST_ZONE_ID, and inspect prints them.
        assert!(paths.iter().any(|p| p.starts_with("zone129.")), "{paths:?}");
        assert!(paths.contains(&"file1.path"), "{paths:?}");

        let mut editor = ProjectEditor(&mut project);
        for (path, value) in [
            ("name", "Vibes"),
            ("zone129.root_key", "C2"),
            ("file1.path", "verylow.wav"),
        ] {
            editor.set(path, value).unwrap();
        }
        assert_eq!(project.name().unwrap(), "Vibes");
        // Zones are stored high to low; 129 is the lowest, whatever its position.
        let zones = project.zones().unwrap();
        let edited = zones.iter().find(|z| z.zone_id == 129).unwrap();
        assert_eq!(edited.root_key, 36);
        assert_eq!(project.audio_files().unwrap()[0].path, "verylow.wav");
    }

    #[test]
    fn every_project_path_the_listing_prints_is_settable() {
        let mut project = project();
        let rows = ProjectEditor(&mut project).rows().unwrap();
        assert!(rows.iter().any(|r| r.path == "stroke1.loop_start"));
        assert!(rows.iter().any(|r| r.path == "velocity.attack_amount"));
        for row in &rows {
            ProjectEditor(&mut project)
                .set(&row.path, &row.value)
                .unwrap_or_else(|e| panic!("{} = {}: {e}", row.path, row.value));
        }
        let after = ProjectEditor(&mut project).rows().unwrap();
        let values = |rows: &[Row]| rows.iter().map(|r| r.value.clone()).collect::<Vec<_>>();
        assert_eq!(values(&after), values(&rows));
    }

    #[test]
    fn stroke_paths_reach_both_blocks() {
        let mut project = project();
        {
            let mut editor = ProjectEditor(&mut project);
            for (path, value) in [
                ("stroke1.loop_enabled", "on"),
                ("stroke1.loop_start", "1000"),
                ("stroke1.loop_length", "500"),
                ("stroke1.start", "2"),
                ("stroke1.gain", "0.25"),
                ("stroke1.velocity_max", "90"),
                ("velocity.attack_amount", "64"),
            ] {
                editor
                    .set(path, value)
                    .unwrap_or_else(|e| panic!("{path}: {e}"));
            }
        }
        let stroke = project
            .strokes()
            .unwrap()
            .into_iter()
            .find(|s| s.global_id == 1)
            .unwrap();
        assert!(stroke.loop_enabled);
        assert_eq!((stroke.loop_start, stroke.loop_length), (1000.0, 500.0));
        assert_eq!(stroke.start, 2.0);

        let played = project
            .zones()
            .unwrap()
            .into_iter()
            .flat_map(|z| z.strokes)
            .find(|z| z.global_id == 1)
            .unwrap();
        assert_eq!(played.gain, 0.25);
        assert_eq!(played.velocity, (0, 90));
        assert_eq!(project.velocity_defaults().unwrap().attack_amount, 64);
    }

    #[test]
    fn a_bad_stroke_assignment_is_refused() {
        let mut project = project();
        let mut editor = ProjectEditor(&mut project);
        for (path, value) in [
            ("stroke1.loop_enabled", "maybe"),
            ("stroke1.loop_start", "-1"),
            ("stroke1.loop_start", "soon"),
            ("stroke1.velocity_max", "200"),
            ("stroke1.gain", "-1"),
            ("stroke1.nope", "1"),
            ("stroke9.gain", "1"),
            ("velocity.nope", "1"),
        ] {
            assert!(editor.set(path, value).is_err(), "{path}={value}");
        }
    }

    /// An id wider than the format's own is no block at all: truncating one
    /// would edit whichever block the low bits happen to name.
    #[test]
    fn an_overlong_block_id_is_unknown_rather_than_wrapped() {
        let mut project = project();
        let before = project.audio_files().unwrap()[0].path.clone();
        let err = ProjectEditor(&mut project)
            .set("file4294967297.path", "wrapped.wav")
            .unwrap_err();
        assert!(err.contains("unknown field"), "{err}");
        assert_eq!(project.audio_files().unwrap()[0].path, before);
    }

    #[test]
    fn a_key_range_moves_one_end_at_a_time() {
        let mut project = project();
        let before = project.zones().unwrap()[0].clone();
        ProjectEditor(&mut project)
            .set(&format!("zone{}.top_note", before.zone_id), "C7")
            .unwrap();
        let after = &project.zones().unwrap()[0];
        assert_eq!(after.top_note, 96);
        assert_eq!(after.bottom_note, before.bottom_note);
    }

    /// A slot is spelled the way the instrument shows it, and an impossible one
    /// is refused by the location type rather than clamped.
    #[test]
    fn song_slots_speak_the_instruments_numbering() {
        let mut song = ne5::song::new(
            (0, 0).try_into().unwrap(),
            ne5::song::DEFAULT_VERSION,
            [(0, 0).try_into().unwrap(); 4],
        )
        .unwrap();
        SongEditor(&mut song).set("slot2", "3:14").unwrap();
        assert_eq!(song.get(song::Slot::B).inner(), (2, 13));
        let rows = SongEditor(&mut song).rows().unwrap();
        assert_eq!(rows[1].path, "slot2");
        assert_eq!(rows[1].value, "3:14");

        for bad in ["9:1", "1:51"] {
            assert!(SongEditor(&mut song).set("slot1", bad).is_err(), "{bad}");
        }
        assert!(SongEditor(&mut song).set("slot5", "1:1").is_err());
    }

    /// An address wider than the location type is refused: narrowing one would
    /// point the slot at whatever the low bits spell.
    #[test]
    fn a_program_address_too_wide_for_a_location_is_refused_rather_than_narrowed() {
        let mut song = ne5::song::new(
            (0, 0).try_into().unwrap(),
            ne5::song::DEFAULT_VERSION,
            [(0, 0).try_into().unwrap(); 4],
        )
        .unwrap();
        for bad in ["65537:1", "1:65537", "4294967297:1"] {
            assert!(SongEditor(&mut song).set("slot1", bad).is_err(), "{bad}");
        }
        assert_eq!(song.get(ne5::song::Slot::A).inner(), (0, 0));
    }
}
