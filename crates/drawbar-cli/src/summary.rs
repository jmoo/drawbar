//! The human-readable summary of a decoded entity.
//!
//! Everything here is data, so it goes to stdout, and `drawbar-cli inspect x.ne5p | grep
//! transpose` works.

use drawbar_format::cbin::Cbin;
use drawbar_format::formats::ne5;
use drawbar_format::formats::ne5::{Instrument, OrganModel};
use drawbar_format::formats::ne7;
use drawbar_format::formats::nsmp::zone::VelocityWindow;
use drawbar_format::formats::nsmp::{codec, stroke, Chain, Sample};
use drawbar_format::formats::nsmpproj;
use drawbar_format::note;
use drawbar_format::{Entity, Live, Program, Settings, Song};

use crate::slot::shown_at;
use crate::ui::{counted, Ui};

/// The Stage 2/3 program category, or the raw `aux` word when it names none.
fn category(header: &drawbar_format::cbin::Header) -> String {
    match drawbar_format::components::ProgramCategory::of(header) {
        Some(category) => format!("{category:?}"),
        None => format!("none ({:#010x})", header.aux),
    }
}

fn yn(b: bool) -> &'static str {
    if b {
        "yes"
    } else {
        "no"
    }
}

/// A library dependency id as hex. Every verb that prints an id uses this form, so an
/// id shown here matches the one `deps` reports.
pub(crate) fn dep_id(id: u32) -> String {
    match id {
        0 => "none".to_string(),
        id => format!("{id:#010x}"),
    }
}

/// Column the values line up in, counting the two-space indent.
const LABEL_WIDTH: usize = 11;
/// Same, for the effect-name column, whose longest entry is `reverb`.
const FX_WIDTH: usize = 7;
/// Same, for a setting's name, whose longest entry is `rotary rotor acceleration`.
const SETTING_WIDTH: usize = 27;

/// A version stored ×100, as the instrument prints it: `530` is `5.30`.
pub(crate) fn version_label(v: u32) -> String {
    format!("{}.{:02}", v / 100, v % 100)
}

/// `label:     value`, label dimmed so the eye runs down the values. `indent` is 2 for
/// the file's own identity and 4 for anything sitting under a section heading.
fn field(ui: &Ui, indent: usize, label: &str, value: impl std::fmt::Display) -> String {
    let label = format!("{label}:");
    format!(
        "{:indent$}{}{value}",
        "",
        ui.dim(format!("{label:<LABEL_WIDTH$}"))
    )
}

/// Start a group: a blank line, then the heading.
fn section(ui: &Ui, name: &str) {
    ui.out("");
    ui.out(format!("  {}", ui.heading(name)));
}

/// A drawbar position as a block whose height is how far the bar is pulled out.
///
/// `0` is a dot, not the shortest block: a registration is read by which bars are out,
/// and an eighth block would read as a small value.
fn level(position: u8) -> char {
    const LEVELS: [char; 9] = ['·', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'];
    LEVELS[(position as usize).min(8)]
}

fn digits(positions: &[u8]) -> String {
    positions.iter().map(u8::to_string).collect()
}

/// Nine drawbars as a chart, with the digits alongside.
///
/// ⚠️ Without Unicode this must return only the digits, which is the form a pipe
/// carries.
fn drawbars(ui: &Ui, positions: &[u8]) -> String {
    let digits = digits(positions);
    if !ui.unicode() {
        return digits;
    }
    let chart: String = positions.iter().map(|&p| level(p)).collect();
    format!("{chart}  {}", ui.dim(digits))
}

/// The panel printout, shared by `.ne5p` programs and `.ne5l` live slots.
///
/// The live buffer is the program body under another tag, so it is the same panel and
/// gets the same rendering; only the `type` line and the slot space differ. `at` is the
/// header's own `(bank, slot)`, whichever space the caller reads it in.
fn panels(ui: &Ui, at: (u16, u16), p: &ne5::Program) {
    ui.out(field(ui, 2, "location", shown_at(at.0, at.1)));
    keyboard(ui, p);
    voices(ui, p);
    effects(ui, p);
    organ(ui, p);
}

fn keyboard(ui: &Ui, p: &ne5::Program) {
    let split = if p.center_panel.split {
        format!("yes @ {:?}", p.center_panel.split_point)
    } else {
        "no".to_string()
    };

    section(ui, "Keyboard");
    for (name, part, octave, sustain, control) in [
        (
            "lower",
            p.center_panel.lower_part,
            p.center_panel.lower_octave_shift.inner(),
            p.center_panel.lower_sustain,
            p.center_panel.lower_control,
        ),
        (
            "upper",
            p.center_panel.upper_part,
            p.center_panel.upper_octave_shift.inner(),
            p.center_panel.upper_sustain,
            p.center_panel.upper_control,
        ),
    ] {
        ui.out(field(
            ui,
            4,
            name,
            format!(
                "{part:?}  {} {octave:+}  {} {}  {} {}",
                ui.dim("octave"),
                ui.dim("sustain"),
                yn(sustain),
                ui.dim("control"),
                yn(control),
            ),
        ));
    }
    ui.out(field(ui, 4, "split", split));
    // The enable is a separate field from the value, so it is shown the way the panel
    // shows it: a light that is on or off.
    let transpose = format!("{:+}", p.center_panel.transpose.inner());
    ui.out(field(
        ui,
        4,
        "transpose",
        if p.center_panel.transpose_enabled {
            format!("{transpose}  {}", ui.dim("(on)"))
        } else {
            ui.dim(format!("{transpose}  (off)"))
        },
    ));
    ui.out(field(
        ui,
        4,
        "part mix",
        format!("{} {}", p.center_panel.part_mix, ui.dim("(lower/upper %)")),
    ));
    ui.out(field(ui, 4, "gain", p.center_panel.gain));
}

fn voices(ui: &Ui, p: &ne5::Program) {
    section(ui, "Voices");
    let (piano, sample) = (&p.piano_panel, &p.sample_panel);
    ui.out(field(
        ui,
        4,
        "piano",
        format!(
            "{}  {} {}  {} {}  {} {}  {} {}  {} {}",
            piano.category,
            ui.dim("model"),
            piano.piano_model.as_u8(),
            ui.dim("clav"),
            piano.clav_model.as_u8(),
            ui.dim("acoustics"),
            piano.acoustics.as_u8(),
            ui.dim("touch"),
            piano.touch.as_u8(),
            ui.dim("mono"),
            yn(piano.mono),
        ),
    ));
    ui.out(field(
        ui,
        4,
        "sample",
        format!(
            "{} {}  {} {}  {} {}  {} {}  {} {}",
            ui.dim("number"),
            sample.number,
            ui.dim("attack"),
            sample.attack,
            ui.dim("decay/rel"),
            sample.decay_release,
            ui.dim("dynamics"),
            sample.dynamics.as_u8(),
            ui.dim("filter"),
            yn(sample.filter),
        ),
    ));
    // The file stores only ids. `drawbar-cli program deps` on a slot resolves them to names.
    ui.out(field(
        ui,
        4,
        "depends",
        format!(
            "{} {}  {} {}",
            ui.dim("piano"),
            dep_id(piano.id.id()),
            ui.dim("sample"),
            dep_id(sample.id.id()),
        ),
    ));
}

fn effects(ui: &Ui, p: &ne5::Program) {
    let fx = &p.effects_panel;
    section(ui, "Effects");
    ui.out(format!(
        "    {}",
        ui.dim("stored value, with the panel's reading where the scale is known")
    ));
    let off = |name: &str, value: &dyn std::fmt::Display| {
        ui.out(ui.dim(format!("    {name:<FX_WIDTH$}{value}")))
    };
    match fx.fx1.part() {
        Some(part) => ui.out(format!(
            "    {:<FX_WIDTH$}{part:<5}  {:<9}  {} {}  {} {}",
            "fx1",
            fx.fx1_type,
            ui.dim("rate"),
            fx.fx1_rate,
            ui.dim("control"),
            yn(fx.fx1_control),
        )),
        None => off("fx1", &fx.fx1),
    }
    match fx.fx2.part() {
        Some(part) => ui.out(format!(
            "    {:<FX_WIDTH$}{part:<5}  {:<9}  {} {}  {} {}",
            "fx2",
            fx.fx2_type,
            ui.dim("rate"),
            fx.fx2_rate,
            ui.dim("deep"),
            yn(fx.fx2_deep),
        )),
        None => off("fx2", &fx.fx2),
    }
    match fx.fx3.part() {
        Some(part) => ui.out(format!(
            "    {:<FX_WIDTH$}{part:<5}  {:<9}  {} {}",
            "fx3",
            fx.fx3_type,
            ui.dim("compression"),
            fx.fx3_compression,
        )),
        None => off("fx3", &fx.fx3),
    }
    match fx.fx4.part() {
        Some(part) => ui.out(format!(
            "    {:<FX_WIDTH$}{part:<5}  {} {}  {} {}  {} {}  {} {}",
            "delay",
            ui.dim("feedback"),
            fx.fx4_feedback.as_u8(),
            ui.dim("tempo"),
            fx.fx4_tempo,
            ui.dim("wet"),
            fx.fx4_moisture,
            ui.dim("ping-pong"),
            yn(fx.fx4_ping_pong),
        )),
        None => off("delay", &fx.fx4),
    }
    // `fx5` set means reverb on. Inferred from specimens; not confirmed on hardware.
    if fx.fx5 {
        ui.out(format!(
            "    {:<FX_WIDTH$}{:<15}  {} {}",
            "reverb",
            fx.fx5_type,
            ui.dim("wet"),
            fx.fx5_moisture,
        ));
    } else {
        off("reverb", &"off");
    }
    // `equalizer_part` says which part, never whether: `0` is lower, and the enable
    // is the separate bit `equalizer_on`.
    if fx.equalizer_on {
        let part = fx.equalizer_part;
        ui.out(format!(
            "    {:<FX_WIDTH$}{part:<11}  {} {}  {} {}  {} {}  {} {}",
            "eq",
            ui.dim("bass"),
            fx.equalizer_bass,
            ui.dim("freq"),
            fx.equalizer_freq,
            ui.dim("gain"),
            fx.equalizer_freq_gain,
            ui.dim("treble"),
            fx.equalizer_treble,
        ));
    } else {
        off("eq", &"off");
    }
    ui.out(format!(
        "    {:<FX_WIDTH$}{} {}  {} {}",
        "rotary",
        ui.dim("speed"),
        fx.rotary_speed,
        ui.dim("stop"),
        if fx.rotary_stop { "on" } else { "off" },
    ));
}

fn organ(ui: &Ui, p: &ne5::Program) {
    // The file keeps the full state of all four models, and b3+bass cannot be
    // read without preset 1 and preset 2 side by side, so every row is printed.
    if p.center_panel.lower_part == Instrument::Organ
        || p.center_panel.upper_part == Instrument::Organ
    {
        let o = &p.organ_panel;
        let selected = p.center_panel.organ_type;
        // b3+bass shares the B3's storage, so it marks the B3 rows.
        let sel_model = selected.storage();
        section(ui, "Organ");
        ui.out(format!(
            "    {}",
            ui.dim(format!(
                "{selected} selected (*), active preset (<), drawbar positions 0-8"
            ))
        ));
        for (model, label) in [
            (OrganModel::B3, "b3"),
            (OrganModel::Vox, "vox"),
            (OrganModel::Farfisa, "farf"),
            (OrganModel::Pipe, "pipe"),
        ] {
            for preset in [ne5::Preset::One, ne5::Preset::Two] {
                let mark = if Some(model) == sel_model { "*" } else { " " };
                let live = if o.preset(model) == preset { "<" } else { " " };

                // The bass manual's two bars live outside the block, and the nine
                // nibbles are stale there: `OrganPanel::b3_bass_drawbars`.
                let bars = if selected.is_b3_bass()
                    && model == OrganModel::B3
                    && preset == ne5::Preset::One
                {
                    // Dots align the two-bar bass manual without inventing seven bars.
                    let b = o.b3_bass_drawbars();
                    let plain = format!("{}{}.......", b[0], b[1]);
                    if ui.unicode() {
                        format!("{}{}·······  {}", level(b[0]), level(b[1]), ui.dim(plain))
                    } else {
                        plain
                    }
                } else if model == OrganModel::Farfisa {
                    // On/off tabs rather than positions, with the stored nibble kept
                    // beside them: `OrganPanel::farfisa_tabs`.
                    let (on, off) = if ui.unicode() {
                        ('█', '·')
                    } else {
                        ('|', '.')
                    };
                    let tabs: String = o
                        .farfisa_tabs(preset)
                        .iter()
                        .map(|t| if *t { on } else { off })
                        .collect();
                    let pos = digits(&o.drawbars(model, preset)[..]);
                    if ui.unicode() {
                        format!("{tabs}  {}", ui.dim(format!("({pos})")))
                    } else {
                        format!("{tabs} ({pos})")
                    }
                } else {
                    drawbars(ui, &o.drawbars(model, preset)[..])
                };

                let vib = match o.vib_type(model) {
                    Some(v) if o.vib_on(model, preset) => format!("  vib {v:?}"),
                    Some(_) => "  vib off".to_string(),
                    None => String::new(),
                };
                let perc = if model == OrganModel::B3 {
                    if o.b3_perc_on(preset) {
                        let third = if o.b3_perc_third() { " +3rd" } else { "" };
                        format!("  perc {:?}{third}", o.b3_perc_speed())
                    } else {
                        "  perc off".to_string()
                    }
                } else {
                    String::new()
                };
                // Padded before styling: an escape sequence inside a width spec
                // is counted as characters and the column stops lining up.
                let name = format!("{label:<5}");
                let name = if Some(model) == sel_model {
                    ui.bold(name)
                } else {
                    name
                };
                ui.out(format!("   {mark}{name} p{preset}{live} {bars}{vib}{perc}"));
            }
        }
    }
}

/// The v3/v4 sample-instrument printout: identity, stroke count and zone map.
fn sample_v3(ui: &Ui, s: &Cbin<drawbar_format::formats::nsmp::SampleV3>) {
    ui.out(field(ui, 2, "type", "sample instrument (nsmp3/nsmp4)"));
    match (s.name(), s.sub_name()) {
        (Ok(name), Ok(sub)) if !sub.is_empty() => {
            ui.out(field(ui, 2, "name", format!("{name}_{sub}")))
        }
        (Ok(name), _) => ui.out(field(ui, 2, "name", name)),
        (Err(e), _) => ui.warn(format!("name unreadable: {e}")),
    }
    let v = s.header.version;
    ui.out(field(ui, 2, "version", version_label(v)));
    ui.out(field(ui, 2, "strokes", s.stroke_count().to_string()));

    section(ui, "Zones");
    match s.zones() {
        Err(e) => ui.warn(format!("zone table unreadable: {e}")),
        Ok(zones) => {
            for z in zones {
                let range = match z.low_note {
                    Some(low) => format!("{}..={}", low, z.top_note),
                    None => format!("..={}", z.top_note),
                };
                let mut says = format!("root {} (stroke {})", z.root_key, z.stroke_gid);
                // Shown only when narrower than the full range, since the window
                // decides whether a zone sounds at all.
                if let Some(w) = z.velocity.filter(|w| *w != VelocityWindow::FULL) {
                    says.push_str(&format!(" velocity {}..={}", w.low, w.high));
                }
                ui.out(field(ui, 2, &range, says));
            }
        }
    }
}

/// The Sample Editor project printout: identity, the audio files, the zone map.
fn sample_project(ui: &Ui, p: &nsmpproj::Project) {
    match p.name() {
        Ok(name) => ui.out(field(ui, 2, "name", name)),
        Err(e) => ui.warn(format!("name unreadable: {e}")),
    }
    if let Ok((product, version)) = p.created_by() {
        ui.out(field(ui, 2, "editor", format!("{product} {version}")));
    }
    if let Ok(v) = p.file_format_version() {
        ui.out(field(ui, 2, "version", v));
    }

    section(ui, "Audio files");
    match p.audio_files() {
        Err(e) => ui.warn(format!("audio files unreadable: {e}")),
        Ok(files) => {
            for f in files {
                ui.out(field(
                    ui,
                    4,
                    &format!("file {}", f.id),
                    format!("{}  {} {}", f.path, ui.dim("Hz"), f.sample_rate),
                ));
            }
        }
    }

    section(ui, "Zones");
    let (zones, strokes) = match (p.zones(), p.strokes()) {
        (Ok(z), Ok(s)) => (z, s),
        (Err(e), _) | (_, Err(e)) => {
            ui.warn(format!("zone table unreadable: {e}"));
            return;
        }
    };
    ui.out(format!("    {}", ui.dim("high to low")));
    for zone in &zones {
        let range = format!(
            "{}..{}",
            note::name(zone.bottom_note),
            note::name(zone.top_note)
        );
        let files: Vec<String> = zone
            .strokes
            .iter()
            .map(|zs| {
                strokes
                    .iter()
                    .find(|s| s.global_id == zs.global_id)
                    .map_or_else(
                        || format!("stroke {}?", zs.global_id),
                        |s| format!("file {}", s.file_id),
                    )
            })
            .collect();
        ui.out(field(
            ui,
            4,
            &format!("zone {}", zone.zone_id),
            format!(
                "{range:<10} {} {} ({})  {}{}",
                ui.dim("root"),
                note::name(zone.root_key),
                zone.root_key,
                files.join(", "),
                if zone.enabled { "" } else { "  (disabled)" }
            ),
        ));
    }
}

/// The sample-instrument printout: identity, then the zone map.
fn sample(ui: &Ui, s: &Cbin<Sample>) {
    let named = s.chain().is_ok_and(Chain::names_instrument);
    match s.name() {
        Ok(_) if !named => ui.out(field(ui, 2, "name", "(this library carries none)")),
        Ok(name) => ui.out(field(ui, 2, "name", name)),
        Err(e) => ui.warn(format!("name unreadable: {e}")),
    }
    // Content version, `format * 100 + revision`: 200 reads as 2.00.
    let v = s.header.version;
    ui.out(field(ui, 2, "version", version_label(v)));
    let categories = s.categories();
    if !categories.is_empty() {
        ui.out(field(ui, 2, "category", categories.join(" / ")));
    }

    section(ui, "Zones");
    let (zones, strokes) = match (s.zones(), s.strokes()) {
        (Ok(z), Ok(st)) => (z, st),
        (Err(e), _) | (_, Err(e)) => {
            ui.warn(format!("zone table unreadable: {e}"));
            return;
        }
    };
    if zones.len() != strokes.len() {
        ui.warn(format!(
            "{} zones but {} strokes; showing what pairs up",
            zones.len(),
            strokes.len()
        ));
    }
    ui.out(format!(
        "    {}",
        ui.dim("high to low; the last zone reaches the bottom of the keyboard")
    ));
    for (i, (zone, stroke)) in zones.iter().zip(&strokes).enumerate() {
        // Zones tile, so a zone's bottom is one above the next record's top note:
        // `Sample::set_zone_low_note`.
        let range = match zones.get(i + 1) {
            Some(below) => format!(
                "{}..{}",
                note::name(below.top_note.saturating_add(1)),
                note::name(zone.top_note)
            ),
            None => format!("..{}", note::name(zone.top_note)),
        };
        ui.out(field(
            ui,
            4,
            &format!("zone {}", i + 1),
            format!(
                "{range:<10} {} {} ({})  {} {}",
                ui.dim("root"),
                note::name(stroke.root_key),
                stroke.root_key,
                ui.dim("packets"),
                match stroke.packets {
                    Some(n) => n.to_string(),
                    None => "?".into(),
                },
            ),
        ));
    }
    match s.key_table() {
        Ok(table) => {
            let level = table.instrument;
            ui.out(field(
                ui,
                4,
                "keyboard",
                format!(
                    "{} {:.3} ({:+.1} dB)  {} {:+.2} st  {} {}",
                    ui.dim("gain"),
                    level.ratio(),
                    20.0 * level.ratio().log10(),
                    ui.dim("detune"),
                    level.semitones(),
                    ui.dim("keys adjusted"),
                    table.adjusted().count(),
                ),
            ));
        }
        Err(e) => ui.warn(format!("keyboard map unreadable: {e}")),
    }
    // Do not present a partial packet count as a complete measurement.
    let counted: usize = strokes.iter().filter_map(|s| s.packets).sum();
    let unknown = strokes.iter().filter(|s| s.packets.is_none()).count();
    ui.out(field(
        ui,
        4,
        "audio",
        format!(
            "{} {counted}{}  {} {}",
            ui.dim("packets"),
            if unknown > 0 {
                format!(
                    " (+{} whose header length is unknown)",
                    crate::ui::counted(unknown, "stroke", "strokes")
                )
            } else {
                String::new()
            },
            ui.dim("encoded bytes"),
            counted * stroke::packet_len(codec::Layout::V2),
        ),
    ));
}

/// The summary: a `type` line naming what the file is, then what its body decodes to.
pub fn print(ui: &Ui, entity: &Entity) {
    match entity {
        Entity::Sample(drawbar_format::Sample::V3(s)) => sample_v3(ui, s),
        Entity::Bundle(b) => bundle(ui, b),
        other => {
            let id = other.identity();
            // The three-character tags carry a trailing NUL; it is data, not display.
            let tag = id.format.trim_end_matches('\0');
            ui.out(field(ui, 2, "type", format!("{} ({tag})", id.kind)));
            body(ui, other);
        }
    }
}

fn body(ui: &Ui, entity: &Entity) {
    match entity {
        Entity::Program(Program::Electro5(p)) | Entity::Live(Live::Electro5(p)) => {
            panels(ui, p.header.slot(), p)
        }
        Entity::Program(Program::Electro7(p)) | Entity::Live(Live::Electro7(p)) => {
            ne7_panels(ui, p.header.slot(), p)
        }
        Entity::Settings(Settings::Electro7(s)) => ne7_settings(ui, s),
        Entity::Song(Song::Electro5(s)) => {
            let (bank, slot) = s.header.slot();
            ui.out(field(ui, 2, "location", shown_at(bank, slot)));
            section(ui, "Programs");
            for (n, slot) in ne5::song::Slot::ALL.into_iter().enumerate() {
                let p = s.get(slot);
                ui.out(field(
                    ui,
                    4,
                    &format!("slot {}", n + 1),
                    shown_at(p.x(), p.y()),
                ));
            }
        }
        Entity::Settings(Settings::Electro5(s)) => {
            // Startup retains both program and live locations regardless of active mode.
            let boot = &s.body;
            section(ui, "Startup");
            for (name, value) in [
                (
                    "program",
                    shown_at(boot.startup_program.x(), boot.startup_program.y()),
                ),
                ("live mode", yn(boot.startup_live_mode).to_string()),
                ("live slot", boot.startup_live_slot.to_string()),
                ("set list mode", yn(boot.startup_set_list_mode).to_string()),
                // A `song::Location`: a set list and a song inside it, not a bank
                // and a slot.
                (
                    "set list song",
                    format!(
                        "list {} song {}",
                        boot.startup_song.x() + 1,
                        boot.startup_song.y() + 1
                    ),
                ),
            ] {
                ui.out(format!(
                    "    {}{}",
                    ui.dim(format!("{name:<SETTING_WIDTH$}")),
                    value,
                ));
            }

            // Grouped and ordered by the instrument's menus, not by where the fields sit
            // in the file.
            for (menu, fields) in s.by_menu() {
                section(ui, menu.title());
                for f in fields {
                    ui.out(format!(
                        "    {}{}",
                        ui.dim(format!("{:<SETTING_WIDTH$}", f.name.replace('_', " "))),
                        f.value,
                    ));
                }
            }
        }
        Entity::Piano(p) => {
            match p.name() {
                Ok((name, variant)) if variant.is_empty() => ui.out(field(ui, 2, "name", name)),
                Ok((name, variant)) => ui.out(field(ui, 2, "name", format!("{name} ({variant})"))),
                Err(e) => ui.warn(format!("name unreadable: {e}")),
            }
            ui.out(field(
                ui,
                2,
                "version",
                version_label(p.file.header.version),
            ));
            if let Ok(map) = p.key_map() {
                let covered = map.iter().filter(|&&b| b != 0xFF).count();
                ui.out(field(ui, 2, "notes", format!("{covered} covered")));
            }
            if let Ok(library) = p.library() {
                ui.out(field(
                    ui,
                    2,
                    "strokes",
                    format!(
                        "{} over {}, {}",
                        library.strokes().len(),
                        counted(library.roots().len(), "root", "roots"),
                        counted(library.channels().into(), "channel", "channels"),
                    ),
                ));
            }
        }
        Entity::Sample(drawbar_format::Sample::V2(s)) => sample(ui, s),
        Entity::SampleProject(p) => sample_project(ui, p),
        Entity::Program(Program::Stage2(p)) | Entity::Live(Live::Stage2(p)) => ns2_globals(ui, p),
        Entity::Program(Program::Stage3(p)) | Entity::Live(Live::Stage3(p)) => ns3_globals(ui, p),
        Entity::Program(Program::Stage4(p)) | Entity::Live(Live::Stage4(p)) => ns4_globals(ui, p),
        Entity::Synth(drawbar_format::Synth::Stage4(y)) => ns4_preset(
            ui,
            &y.header,
            &[
                ("A", y.synth_a_layer_enabled),
                ("B", y.synth_b_layer_enabled),
                ("C", y.synth_c_layer_enabled),
            ],
        ),
        Entity::PianoPreset(drawbar_format::PianoPreset::Stage4(n)) => ns4_preset(
            ui,
            &n.header,
            &[
                ("A", n.piano_a_layer_enabled),
                ("B", n.piano_b_layer_enabled),
            ],
        ),
        Entity::OrganPreset(drawbar_format::OrganPreset::Stage4(o)) => ns4_preset(
            ui,
            &o.header,
            &[
                ("A", o.organ_a_layer_enabled),
                ("B", o.organ_b_layer_enabled),
            ],
        ),
        other => raw_summary(ui, other),
    }
}

fn bundle(ui: &Ui, bundle: &drawbar_format::Bundle) {
    match bundle {
        drawbar_format::Bundle::Electro5(b) => {
            ui.out(field(ui, 2, "type", "Electro 5 bundle (zip)"));
            ui.out(field(
                ui,
                2,
                "note",
                ui.dim("use --raw to list contained programs/songs"),
            ));
            // A skipped entry is a warning for the user, not data, so it goes to
            // stderr.
            for (name, why) in b.skipped() {
                ui.warn(format!("bundle entry skipped: {name}: {why}"));
            }
        }
        drawbar_format::Bundle::Drum2Bank(b) => {
            ui.out(field(ui, 2, "type", "Drum 2 bank (zip)"));
            ui.out(field(ui, 2, "programs", b.programs.len().to_string()));
        }
        drawbar_format::Bundle::Drum3KitBank(b) => {
            ui.out(field(ui, 2, "type", "Drum 3P kit bank (zip)"));
            ui.out(field(ui, 2, "kits", b.kits.len().to_string()));
        }
        drawbar_format::Bundle::Members(members) => {
            ui.out(field(ui, 2, "type", "bundle (zip)"));
            let mut by_tag: std::collections::BTreeMap<String, usize> = Default::default();
            for (_, m) in members {
                *by_tag
                    .entry(String::from_utf8_lossy(&m.header.tag).replace('\0', ""))
                    .or_default() += 1;
            }
            let counts = by_tag
                .iter()
                .map(|(tag, n)| format!("{n} {tag}"))
                .collect::<Vec<_>>()
                .join(", ");
            ui.out(field(ui, 2, "members", counts));
        }
    }
}

/// The Stage 2 program-wide globals. The summary stops there; the slots and effects are
/// fields `edit` lists.
fn ns2_globals(ui: &Ui, p: &Cbin<drawbar_format::formats::ns2::Program>) {
    let (bank, slot) = p.header.slot();
    ui.out(field(ui, 2, "location", shown_at(bank, slot)));
    ui.out(field(ui, 2, "category", category(&p.header)));
    ui.out(field(ui, 2, "version", p.header.version.to_string()));

    section(ui, "Globals");
    ui.out(field(
        ui,
        4,
        "transpose",
        transpose(p.transpose_enabled, p.transpose),
    ));
    let split = if p.split_three_zones {
        format!("{:?} / {:?}", p.split_low_note, p.split_high_note)
    } else if p.split_two_zones {
        format!("{:?}", p.split_low_note)
    } else {
        "off".to_string()
    };
    ui.out(field(ui, 4, "split", split));
    ui.out(field(
        ui,
        4,
        "clock",
        format!("{} bpm", p.master_clock.bpm()),
    ));
    ui.out(field(ui, 4, "dual kb", yn(p.dual_keyboard)));
    ui.out(field(
        ui,
        4,
        "note",
        ui.dim("globals only; `edit --fields` lists every setting"),
    ));
}

/// The Stage 3 program-wide globals.
fn ns3_globals(ui: &Ui, p: &Cbin<drawbar_format::formats::ns3::Program>) {
    let (bank, slot) = p.header.slot();
    ui.out(field(ui, 2, "location", shown_at(bank, slot)));
    ui.out(field(ui, 2, "category", category(&p.header)));
    ui.out(field(ui, 2, "version", version_label(p.header.version)));

    section(ui, "Globals");
    ui.out(field(ui, 4, "panels", format!("{:?}", p.panel_enable)));
    ui.out(field(
        ui,
        4,
        "transpose",
        transpose(p.transpose_enabled, p.transpose),
    ));
    let split = if p.split_enabled {
        let mut zones = Vec::new();
        for (on, note, width) in [
            (p.split_low_enabled, p.split_low_note, p.split_low_width),
            (p.split_mid_enabled, p.split_mid_note, p.split_mid_width),
            (p.split_high_enabled, p.split_high_note, p.split_high_width),
        ] {
            if on {
                // `width` Displays as its semitone label (1/6/12), not the
                // variant name.
                zones.push(format!("{note:?} (width {width})"));
            }
        }
        zones.join(" / ")
    } else {
        "off".to_string()
    };
    ui.out(field(ui, 4, "split", split));
    ui.out(field(
        ui,
        4,
        "clock",
        format!("{} bpm", p.master_clock.bpm()),
    ));
    let dual = if p.dual_keyboard {
        format!("on ({:?})", p.dual_keyboard_style)
    } else {
        "off".to_string()
    };
    ui.out(field(ui, 4, "dual kb", dual));
    ui.out(field(
        ui,
        4,
        "note",
        ui.dim("globals only; `edit --fields` lists every setting"),
    ));
}

/// Which of a section's layers are switched on: `A+B`, `A`, or a dash for none.
fn layers(ui: &Ui, on: &[(&str, bool)]) -> String {
    let live: Vec<&str> = on.iter().filter(|(_, on)| *on).map(|(n, _)| *n).collect();
    if live.is_empty() {
        ui.dash().to_string()
    } else {
        live.join("+")
    }
}

/// The container facts every Stage 4 file carries. The category is shown as its
/// stored id: what the ids name on this model is not decoded.
fn ns4_head(ui: &Ui, header: &drawbar_format::cbin::Header) {
    let (bank, slot) = header.slot();
    ui.out(field(ui, 2, "location", shown_at(bank, slot)));
    if let Some(id) = header.category() {
        ui.out(field(ui, 2, "category", format!("id {id}")));
    }
    ui.out(field(ui, 2, "version", version_label(header.version)));
}

/// A Stage 4 synth, piano or organ preset: its container facts and which layers are on.
fn ns4_preset(ui: &Ui, header: &drawbar_format::cbin::Header, on: &[(&str, bool)]) {
    ns4_head(ui, header);
    section(ui, "Layers");
    ui.out(field(ui, 4, "on", layers(ui, on)));
    ns4_note(ui);
}

fn ns4_note(ui: &Ui) {
    ui.out(field(
        ui,
        4,
        "note",
        ui.dim("every parameter decodes; use --raw to read them"),
    ));
}

/// The Stage 4 program-wide globals.
///
/// The parameters of the sections are left to `--raw`.
fn ns4_globals(ui: &Ui, p: &Cbin<drawbar_format::formats::ns4::Program>) {
    ns4_head(ui, &p.header);

    section(ui, "Globals");
    ui.out(field(
        ui,
        4,
        "sections",
        format!(
            "organ {}, piano {}, synth {}",
            yn(p.organ_section_enabled),
            yn(p.piano_section_enabled),
            yn(p.synth_section_enabled),
        ),
    ));
    ui.out(field(
        ui,
        4,
        "layers",
        format!(
            "organ {}, piano {}, synth {}",
            layers(
                ui,
                &[
                    ("A", p.organ_a_layer_enabled),
                    ("B", p.organ_b_layer_enabled)
                ]
            ),
            layers(
                ui,
                &[
                    ("A", p.piano_a_layer_enabled),
                    ("B", p.piano_b_layer_enabled)
                ]
            ),
            layers(
                ui,
                &[
                    ("A", p.synth_a_layer_enabled),
                    ("B", p.synth_b_layer_enabled),
                    ("C", p.synth_c_layer_enabled),
                ]
            ),
        ),
    ));
    let split = if p.split_enabled {
        layers(
            ui,
            &[
                ("1-2", p.kb_zones_1_2_split_point_enabled),
                ("2-3", p.kb_zones_2_3_split_point_enabled),
                ("3-4", p.kb_zones_3_4_split_point_enabled),
            ],
        )
    } else {
        "off".to_string()
    };
    ui.out(field(ui, 4, "split", split));
    ui.out(field(
        ui,
        4,
        "transpose",
        if p.program_transpose_enabled {
            format!("on (stored {})", p.program_transpose_amount)
        } else {
            "off".to_string()
        },
    ));
    ui.out(field(
        ui,
        4,
        "global fx",
        format!(
            "comp {}, delay {}, reverb {}",
            yn(p.fx_comp_global_enabled),
            yn(p.fx_delay_global_enabled),
            yn(p.fx_reverb_global_enabled),
        ),
    ));
    ns4_note(ui);
}

/// `+3`, or `off (stored -2)`: the enable bit means the value was touched at least
/// once, so the stored value is shown either way. A pattern outside the table (an
/// untouched live buffer) reads as plain `off`.
fn transpose(enabled: bool, t: drawbar_format::components::StageTranspose) -> String {
    match (enabled, t.semitones()) {
        (true, Some(s)) => format!("{s:+}"),
        (true, None) => format!("unknown ({})", t.raw()),
        (false, Some(0)) | (false, None) => "off".to_string(),
        (false, Some(s)) => format!("off (stored {s:+})"),
    }
}

// The Electro 7 printout, shared by programs and live slots, and its settings. A selector
// whose positions have no names prints its stored position, and a knob prints with `{:?}`,
// the stored number without a panel reading.

/// The panel printout. `at` is the header's own `(bank, slot)`.
fn ne7_panels(ui: &Ui, at: (u16, u16), p: &ne7::Program) {
    ui.out(field(ui, 2, "location", shown_at(at.0, at.1)));
    section(ui, "Sections");
    for line in ne7_sections(ui, p) {
        ui.out(line);
    }
    if p.organ.enabled {
        section(ui, "Organ");
        for line in ne7_organ(ui, p) {
            ui.out(line);
        }
    }
    if p.piano.enabled {
        section(ui, "Piano");
        ui.out(ne7_piano(ui, p));
    }
    if p.synth.enabled {
        section(ui, "Synth");
        for line in ne7_synth(ui, p) {
            ui.out(line);
        }
    }
    section(ui, "Effects");
    for line in ne7_effects(ui, p) {
        ui.out(line);
    }
    ui.out(field(
        ui,
        4,
        "note",
        ui.dim("values are raw; a section that is off is left to --raw"),
    ));
}

/// `on` in plain text, `off` dimmed, so the sections in play stand out.
fn ne7_on_off(ui: &Ui, on: bool) -> String {
    if on {
        "on ".to_string()
    } else {
        ui.dim("off")
    }
}

fn ne7_sections(ui: &Ui, p: &ne7::Program) -> Vec<String> {
    let (organ, piano, synth) = (&p.organ, &p.piano, &p.synth);
    let split = match p.global.split_enabled {
        true => p.global.split_point.to_string(),
        false => ui.dim("off"),
    };
    vec![
        field(ui, 4, "split", split),
        field(
            ui,
            4,
            "organ",
            format!(
                "{}  {} {:?}  {} {:?}  {} {:?}  {} {}  {} {}",
                ne7_on_off(ui, organ.enabled),
                ui.dim("model"),
                organ.model,
                ui.dim("level"),
                organ.level,
                ui.dim("zone"),
                organ.kb_zone,
                ui.dim("sustain"),
                yn(organ.sustain_pedal_enabled),
                ui.dim("swell"),
                yn(organ.swell_pedal_enabled),
            ),
        ),
        field(
            ui,
            4,
            "piano",
            format!(
                "{}  {} {:?}  {} {}  {} {}",
                ne7_on_off(ui, piano.enabled),
                ui.dim("level"),
                piano.level,
                ui.dim("octave"),
                piano.octave_shift,
                ui.dim("sustain"),
                yn(piano.sustain_pedal_enabled),
            ),
        ),
        field(
            ui,
            4,
            "synth",
            format!(
                "{}  {} {:?}  {} {}  {} {:?}  {} {}",
                ne7_on_off(ui, synth.enabled),
                ui.dim("level"),
                synth.level,
                ui.dim("octave"),
                synth.octave_shift,
                ui.dim("zone"),
                synth.kb_zone,
                ui.dim("sustain"),
                yn(synth.sustain_pedal_enabled),
            ),
        ),
        // The file stores only ids. `drawbar-cli program deps` on a slot resolves them.
        field(
            ui,
            4,
            "depends",
            format!(
                "{} {}  {} {}",
                ui.dim("piano"),
                dep_id(piano.model_id.id()),
                ui.dim("sample"),
                dep_id(p.synth_data.sample_id.id()),
            ),
        ),
    ]
}

fn ne7_organ(ui: &Ui, p: &ne7::Program) -> Vec<String> {
    let o = &p.organ;
    vec![
        format!("    {}", ui.dim("drawbar positions 0-8")),
        ne7_drawbar_set(ui, "set 1", &p.organ_drawbars_1, &p.organ_octaves_1),
        ne7_drawbar_set(ui, "set 2", &p.organ_drawbars_2, &p.organ_octaves_2),
        field(
            ui,
            4,
            "vibrato",
            format!(
                "{} {:?}  {} {:?}  {} {:?}  {} {}",
                ui.dim("b3"),
                o.b3_vib_type,
                ui.dim("vox"),
                o.vox_vib_type,
                ui.dim("farfisa"),
                o.farfisa_vib_type,
                ui.dim("deep"),
                yn(o.vib_deep_enabled),
            ),
        ),
        field(ui, 4, "perc poly", yn(o.percussion_poly_enabled)),
    ]
}

/// One drawbar set with the octave shift and switches stored beside it.
fn ne7_drawbar_set(
    ui: &Ui,
    name: &str,
    set: &ne7::organ::OrganDrawbars,
    octaves: &ne7::organ::OrganOctaves,
) -> String {
    let bars = [
        set.drawbar_1,
        set.drawbar_2,
        set.drawbar_3,
        set.drawbar_4,
        set.drawbar_5,
        set.drawbar_6,
        set.drawbar_7,
        set.drawbar_8,
        set.drawbar_9,
    ]
    .map(|bar| bar.raw());
    let perc = if set.percussion_enabled {
        format!(
            "{} {}  {} {}  {} {}",
            ui.dim("harmonic"),
            set.percussion_harmonic,
            ui.dim("decay"),
            set.percussion_decay,
            ui.dim("volume"),
            set.percussion_volume,
        )
    } else {
        "off".to_string()
    };
    field(
        ui,
        4,
        name,
        format!(
            "{}  {} {}  {} {}  {} {perc}",
            drawbars(ui, &bars),
            ui.dim("octave"),
            octaves.octave_shift,
            ui.dim("vib/chorus"),
            yn(set.vib_chorus_enabled),
            ui.dim("perc"),
        ),
    )
}

fn ne7_piano(ui: &Ui, p: &ne7::Program) -> String {
    let piano = &p.piano;
    field(
        ui,
        4,
        "piano",
        format!(
            "{} {:?}  {} {:?}  {} {:?}  {} {:?}  {} {}",
            ui.dim("touch"),
            piano.touch,
            ui.dim("timbre"),
            piano.timbre,
            ui.dim("dyn comp"),
            piano.dyn_comp,
            ui.dim("unison"),
            piano.unison_level,
            ui.dim("string res"),
            yn(piano.string_res_enabled),
        ),
    )
}

fn ne7_synth(ui: &Ui, p: &ne7::Program) -> Vec<String> {
    let s = &p.synth_data;
    let vibrato = if s.vibrato_enabled {
        format!(
            "{} {:?}  {} {:?}  {} {:?}",
            ui.dim("rate"),
            s.vibrato_rate,
            ui.dim("amount"),
            s.vibrato_amount,
            ui.dim("delay"),
            s.vibrato_delay,
        )
    } else {
        "off".to_string()
    };
    let filter = if s.filter_enabled {
        format!(
            "{} {:?}  {} {:?}  {} {:?}  {} {:?}  {} {:?}",
            ui.dim("freq"),
            s.filter_freq,
            ui.dim("resonance"),
            s.filter_resonance,
            ui.dim("track"),
            s.filter_track,
            ui.dim("drive"),
            s.filter_drive,
            ui.dim("env"),
            s.filter_env_amount,
        )
    } else {
        "off".to_string()
    };
    vec![
        field(
            ui,
            4,
            "mode",
            format!(
                "{:?}  {} {:?}  {} {:?}  {} {:?}  {} {:?}",
                s.mode,
                ui.dim("voice"),
                s.voice_mode,
                ui.dim("glide"),
                s.glide,
                ui.dim("unison"),
                s.unison,
                ui.dim("dynamics"),
                s.dynamics,
            ),
        ),
        field(
            ui,
            4,
            "pitch stick",
            format!(
                "{}  {} {}{}  {} {}",
                yn(p.synth.pitch_stick_enabled),
                ui.dim("bend range"),
                p.synth.pitch_bend_range,
                match p.synth.pitch_bend_range.is_unknown() {
                    true => "",
                    false => " semitones",
                },
                ui.dim("level on wheel"),
                yn(p.synth.level_on_wheel_enabled),
            ),
        ),
        field(
            ui,
            4,
            "sample",
            format!(
                "{} {:?}  {} {}",
                ui.dim("number"),
                s.sample_number,
                ui.dim("id"),
                dep_id(s.sample_id.id()),
            ),
        ),
        field(
            ui,
            4,
            "analog",
            format!(
                "{} {}  {} {}  {} {}  {} {:?}  {} {}",
                ui.dim("a wave"),
                s.analog_a_waveform,
                ui.dim("b wave"),
                s.analog_b_waveform,
                ui.dim("b semi"),
                s.analog_b_semi,
                ui.dim("b detune"),
                s.analog_b_detune,
                ui.dim("b level"),
                s.analog_b_level,
            ),
        ),
        field(
            ui,
            4,
            "fm",
            format!(
                "{} {}  {} {:?}  {} {:?}  {} {:?}  {} {:?}",
                ui.dim("balance"),
                s.fm_balance,
                ui.dim("feedback"),
                s.fm_feedback,
                ui.dim("body env"),
                s.fm_body_env_amount,
                ui.dim("body partial"),
                s.fm_body_partial,
                ui.dim("spectra partial"),
                s.fm_spectra_partial,
            ),
        ),
        field(ui, 4, "vibrato", vibrato),
        field(ui, 4, "filter", filter),
        field(
            ui,
            4,
            "amp env",
            ne7_envelope(
                ui,
                [
                    s.amp_env_attack.as_u8(),
                    s.amp_env_decay.as_u8(),
                    s.amp_env_sustain.as_u8(),
                    s.amp_env_release.as_u8(),
                ],
            ),
        ),
        field(
            ui,
            4,
            "filt env",
            format!(
                "{}  {} {}",
                ne7_envelope(
                    ui,
                    [
                        s.filter_fm_env_attack.as_u8(),
                        s.filter_fm_env_decay.as_u8(),
                        s.filter_fm_env_sustain.as_u8(),
                        s.filter_fm_env_release.as_u8(),
                    ],
                ),
                ui.dim("velocity"),
                yn(s.filter_fm_env_velocity_enabled),
            ),
        ),
    ]
}

fn ne7_envelope(ui: &Ui, adsr: [u8; 4]) -> String {
    let [a, d, s, r] = adsr;
    format!(
        "{} {a}  {} {d}  {} {s}  {} {r}",
        ui.dim("a"),
        ui.dim("d"),
        ui.dim("s"),
        ui.dim("r"),
    )
}

fn ne7_effects(ui: &Ui, p: &ne7::Program) -> Vec<String> {
    let g = &p.global;
    let mut lines = vec![field(
        ui,
        4,
        "global",
        format!(
            "{} {:?}  {} {}  {} {}",
            ui.dim("focus"),
            g.fx_focus,
            ui.dim("delay"),
            yn(g.delay_global_enabled),
            ui.dim("comp"),
            yn(g.compressor_global_enabled),
        ),
    )];
    lines.push(field(
        ui,
        4,
        "reverb",
        if g.reverb_enabled {
            format!(
                "{} {:?}  {} {:?}  {} {}  {} {}",
                ui.dim("type"),
                g.reverb_type,
                ui.dim("dark/bright"),
                g.reverb_dark_bright,
                ui.dim("chorale"),
                yn(g.reverb_chorale_enabled),
                ui.dim("layer send"),
                yn(g.reverb_layer_send_enabled),
            )
        } else {
            ui.dim("off")
        },
    ));
    lines.push(field(
        ui,
        4,
        "rotary",
        if g.rotary_enabled {
            format!(
                "{} {:?}  {} {:?}  {} {:?}",
                ui.dim("source"),
                g.rotary_source,
                ui.dim("speed"),
                g.rotary_speed,
                ui.dim("drive"),
                g.rotary_drive,
            )
        } else {
            ui.dim("off")
        },
    ));
    for (name, on, fx) in [
        ("organ", p.organ.enabled, &p.organ_fx),
        ("piano", p.piano.enabled, &p.piano_fx),
        ("synth", p.synth.enabled, &p.synth_fx),
    ] {
        if on {
            lines.push(format!("    {}", ui.bold(name)));
            lines.extend(ne7_section_effects(ui, fx));
        }
    }
    lines
}

/// The effect-name column, whose longest entry is `amp/eq`, and two spaces.
const NE7_FX_WIDTH: usize = 8;

/// One section's effects chunk, one row per unit, an unused unit dimmed as `off`.
fn ne7_section_effects(ui: &Ui, fx: &ne7::fx::Effects) -> Vec<String> {
    let row = |name: &str, on: bool, says: String| {
        if on {
            format!("      {name:<NE7_FX_WIDTH$}{says}")
        } else {
            ui.dim(format!("      {name:<NE7_FX_WIDTH$}off"))
        }
    };
    vec![
        row(
            "mod 1",
            fx.mod_1_enabled,
            format!(
                "{} {:?}  {} {:?}  {} {:?}",
                ui.dim("type"),
                fx.mod_1_type,
                ui.dim("rate"),
                fx.mod_1_rate,
                ui.dim("amount"),
                fx.mod_1_amount,
            ),
        ),
        row(
            "mod 2",
            fx.mod_2_enabled,
            format!(
                "{} {:?}  {} {:?}  {} {:?}  {} {}",
                ui.dim("type"),
                fx.mod_2_type,
                ui.dim("rate"),
                fx.mod_2_rate,
                ui.dim("amount"),
                fx.mod_2_amount,
                ui.dim("wide"),
                yn(fx.mod_2_wide_enabled),
            ),
        ),
        row(
            "amp/eq",
            fx.amp_sim_eq_enabled,
            format!(
                "{} {:?}  {} {:?}  {} {}  {} {}  {} {}  {} {:?}",
                ui.dim("type"),
                fx.amp_sim_eq_type,
                ui.dim("drive"),
                fx.amp_sim_eq_drive,
                ui.dim("treble"),
                fx.amp_sim_eq_treb,
                ui.dim("mid"),
                fx.amp_sim_eq_mid,
                ui.dim("bass"),
                fx.amp_sim_eq_bass,
                ui.dim("freq"),
                fx.amp_sim_eq_freq,
            ),
        ),
        row(
            "delay",
            fx.delay_enabled,
            format!(
                "{} {:?}  {} {:?}  {} {:?}  {} {:?}  {} {:?}  {} {}",
                ui.dim("tempo"),
                fx.delay_tempo,
                ui.dim("mix"),
                fx.delay_mix,
                ui.dim("feedback"),
                fx.delay_feedback,
                ui.dim("ping-pong"),
                fx.delay_ping_pong,
                ui.dim("filter"),
                fx.delay_filter_type,
                ui.dim("analog"),
                yn(fx.delay_analog_enabled),
            ),
        ),
        row(
            "comp",
            fx.comp_enabled,
            format!("{} {:?}", ui.dim("amount"), fx.comp_amount),
        ),
        format!(
            "      {:<NE7_FX_WIDTH$}{} {:?}",
            "reverb",
            ui.dim("amount"),
            fx.reverb_amount,
        ),
    ]
}

/// The settings, grouped the way the body declares them.
fn ne7_settings(ui: &Ui, s: &ne7::Settings) {
    for (group, rows) in ne7_settings_groups(s) {
        section(ui, group);
        for (name, value) in rows {
            ui.out(format!(
                "    {}{value}",
                ui.dim(format!("{name:<SETTING_WIDTH$}"))
            ));
        }
    }
}

type Ne7Rows = Vec<(&'static str, String)>;

fn ne7_settings_groups(s: &ne7::Settings) -> Vec<(&'static str, Ne7Rows)> {
    let b = |on: bool| yn(on).to_string();
    vec![
        (
            "System",
            vec![
                ("memory protect", b(s.memory_protect_enabled)),
                ("global transpose", s.global_transpose.to_string()),
                ("fine tune", s.fine_tune.to_string()),
                ("display brightness", format!("{:?}", s.display_brightness)),
                ("led brightness", format!("{:?}", s.led_brightness)),
            ],
        ),
        (
            "MIDI",
            vec![
                ("global channel", format!("{:?}", s.global_channel)),
                ("aux kb channel", format!("{:?}", s.aux_kb_channel)),
                (
                    "control change mode",
                    format!("{:?}", s.control_change_mode),
                ),
                (
                    "program change mode",
                    format!("{:?}", s.program_change_mode),
                ),
                ("device change mode", format!("{:?}", s.device_change_mode)),
                ("transpose at", format!("{:?}", s.transpose_at)),
                ("output velocity", format!("{:?}", s.output_velocity)),
                ("midi type", format!("{:?}", s.midi_type)),
            ],
        ),
        (
            "Pedals",
            vec![
                ("sustain pedal type", format!("{:?}", s.sustain_pedal_type)),
                ("foot switch type", format!("{:?}", s.foot_switch_type)),
                ("switch a", format!("{:?}", s.switch_a)),
                ("switch b", format!("{:?}", s.switch_b)),
                (
                    "expression pedal type",
                    format!("{:?}", s.expression_pedal_type),
                ),
                (
                    "expression pedal gain",
                    format!("{:?}", s.expression_pedal_gain),
                ),
                ("sustain left pedal", format!("{:?}", s.sustain_left_pedal)),
                (
                    "sustain right pedal",
                    format!("{:?}", s.sustain_right_pedal),
                ),
            ],
        ),
        (
            "Piano",
            vec![
                ("pedal noise", b(s.piano_pedal_noise_enabled)),
                ("pedal noise level", s.piano_pedal_noise_level.to_string()),
                ("string resonance", s.piano_string_resonance.to_string()),
            ],
        ),
        (
            "Organ",
            vec![
                ("trigger point", format!("{:?}", s.organ_trigger_point)),
                ("b3 perc decay slow", format!("{:?}", s.b3_perc_decay_slow)),
                ("b3 perc decay fast", format!("{:?}", s.b3_perc_decay_fast)),
                (
                    "b3 perc volume normal",
                    format!("{:?}", s.b3_perc_volume_normal),
                ),
                (
                    "b3 perc volume soft",
                    format!("{:?}", s.b3_perc_volume_soft),
                ),
                ("b3 key click level", format!("{:?}", s.b3_key_click_level)),
                ("b3 key bounce", b(s.b3_key_bounce)),
                ("b3 tonewheel mode", format!("{:?}", s.b3_tonewheel_mode)),
            ],
        ),
        (
            "Rotary",
            vec![
                ("horn speed", format!("{:?}", s.rotary_horn_speed)),
                ("rotor speed", format!("{:?}", s.rotary_rotor_speed)),
                (
                    "horn acceleration",
                    format!("{:?}", s.rotary_horn_acceleration),
                ),
                (
                    "rotor acceleration",
                    format!("{:?}", s.rotary_rotor_acceleration),
                ),
                ("balance", format!("{:?}", s.rotary_balance)),
            ],
        ),
    ]
}

/// Everything without a decoded body: the container's facts.
fn raw_summary(ui: &Ui, entity: &Entity) {
    if let Some(f) = entity.raw() {
        let header = &f.header;
        // A location word with its high bits set is not a bank/slot pair, so show it
        // in hex instead of as an absurd bank number.
        if header.location & 0xff00_ff00 == 0 {
            let (bank, slot) = header.slot();
            ui.out(field(ui, 2, "location", shown_at(bank, slot)));
        } else {
            ui.out(field(
                ui,
                2,
                "location",
                format!("{:#010x}", header.location),
            ));
        }
        ui.out(field(ui, 2, "version", header.version.to_string()));
        ui.out(field(ui, 2, "body", format!("{} bytes", f.body.0.len())));
        ui.out(field(
            ui,
            2,
            "note",
            ui.dim("body unmapped; container verified"),
        ));
        return;
    }

    match entity {
        Entity::Sysex(s) => {
            ui.out(field(ui, 2, "family", format!("{:?}", s.family())));
            ui.out(field(ui, 2, "messages", s.messages().count().to_string()));
            ui.out(field(ui, 2, "bytes", s.data.len().to_string()));
        }
        Entity::Midi(m) => ui.out(field(ui, 2, "bytes", m.data.len().to_string())),
        Entity::Cne3(c) => ui.out(field(ui, 2, "bytes", c.data.len().to_string())),
        _ => {}
    }
}

#[cfg(test)]
mod ne7_tests {
    use super::*;
    use drawbar_format::formats::ne7::program::BODY_LEN;
    use drawbar_format::formats::ne7::settings;

    /// A program body that is zero but for `(body byte, value)` pairs, with every chunk's
    /// length byte left zero: no field reads it.
    fn program(bytes: &[(usize, u8)]) -> ne7::Program {
        let mut raw = [0u8; BODY_LEN];
        for &(at, byte) in bytes {
            raw[at] = byte;
        }
        ne7::Program::try_from(raw).expect("a zero body decodes")
    }

    fn settings_body(bytes: &[(usize, u8)]) -> ne7::Settings {
        let mut raw = [0u8; settings::BODY_LEN];
        for &(at, byte) in bytes {
            raw[at] = byte;
        }
        ne7::Settings::try_from(raw).expect("a zero body decodes")
    }

    fn value<'a>(groups: &'a [(&str, Ne7Rows)], name: &str) -> &'a str {
        groups
            .iter()
            .flat_map(|(_, rows)| rows)
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v.as_str())
            .unwrap_or_else(|| panic!("no setting {name}"))
    }

    #[test]
    fn a_drawbar_set_prints_its_nine_stored_positions_and_its_octave() {
        // The first set's drawbars start one byte into the chunk at 119, its octave
        // nibble one byte into the chunk at 95.
        let p = program(&[(120, 0x88), (121, 0x80), (122, 0x04), (96, 0xf0)]);
        let set = ne7_drawbar_set(
            &Ui::piped(),
            "set 1",
            &p.organ_drawbars_1,
            &p.organ_octaves_1,
        );
        assert_eq!(
            set,
            "    set 1:     888004000  octave -1  vib/chorus no  perc off",
        );
    }

    #[test]
    fn a_selector_prints_its_stored_position_not_a_name() {
        // Organ enabled, model position 5, level 127.
        let p = program(&[(38, 0b1101_1111), (39, 0b1110_0000)]);
        let organ = &ne7_sections(&Ui::piped(), &p)[1];
        assert!(organ.contains("on   model 5  level 127"), "{organ}");
    }

    #[test]
    fn a_section_that_is_off_says_so_and_leaves_its_effects_out() {
        let p = program(&[]);
        let ui = Ui::piped();
        assert!(ne7_sections(&ui, &p)[2].starts_with("    piano:     off  level 0"));
        assert!(
            ne7_effects(&ui, &p)
                .iter()
                .all(|line| !line.contains("mod 1")),
            "{:?}",
            ne7_effects(&ui, &p)
        );
    }

    #[test]
    fn an_unused_effect_prints_off_and_a_signed_eq_gain_keeps_its_sign() {
        // Organ effects chunk at 54: amp/eq enabled at bit 54, treble -60 at 67..=73.
        let p = program(&[(54 + 6, 0b0000_0010), (54 + 8, 0b0001_0001)]);
        let rows = ne7_section_effects(&Ui::piped(), &p.organ_fx);
        assert_eq!(rows[0], "      mod 1   off");
        assert!(rows[2].contains("treble -60  mid +0"), "{}", rows[2]);
    }

    #[test]
    fn a_split_prints_its_note_only_while_it_is_on() {
        // The split switch is body bit 40 and the point bits 41..=44; 3 is C4.
        let split = |byte| ne7_sections(&Ui::piped(), &program(&[(5, byte)]))[0].clone();
        assert_eq!(split(0b1001_1000), "    split:     C4");
        assert_eq!(split(0b0001_1000), "    split:     off");
    }

    #[test]
    fn a_bend_range_prints_in_semitones() {
        // The synth header starts at body byte 211: the stick at bit 25, the range at 26.
        let stick = |byte| {
            ne7_synth(&Ui::piped(), &program(&[(214, byte)]))
                .into_iter()
                .find(|line| line.contains("pitch stick"))
                .unwrap()
        };
        let line = stick(0b0100_0100);
        assert!(line.contains("yes  bend range 2 semitones"), "{line}");
        let line = stick(0b0110_0100);
        assert!(line.contains("yes  bend range -24/+2 semitones"), "{line}");
        let line = stick(0b0110_1000);
        assert!(line.contains("yes  bend range unknown (10)"), "{line}");
        assert!(!line.contains("semitones"), "{line}");
    }

    #[test]
    fn a_named_position_prints_as_the_panel_spells_it() {
        // Drawbar set 1: percussion on at bit 45 of its chunk, harmonic 3rd at bit 46.
        let p = program(&[(119 + 5, 0b0000_0110)]);
        let set = ne7_drawbar_set(
            &Ui::piped(),
            "set 1",
            &p.organ_drawbars_1,
            &p.organ_octaves_1,
        );
        assert!(
            set.ends_with("perc harmonic 3rd  decay Slow  volume Normal"),
            "{set}"
        );
        // Oscillator A at body bits 1913..=1915, B at 1933..=1935: both at position 5.
        let p = program(&[(239, 0b0101_0000), (241, 0b0000_0101)]);
        let analog = ne7_synth(&Ui::piped(), &p)
            .into_iter()
            .find(|line| line.contains("a wave"))
            .unwrap();
        assert!(
            analog.contains("a wave Super Saw  b wave Pulse 10"),
            "{analog}"
        );
    }

    #[test]
    fn an_absent_dependency_prints_none() {
        let line = &ne7_sections(&Ui::piped(), &program(&[]))[4];
        assert_eq!(line, "    depends:   piano none  sample none");
    }

    #[test]
    fn a_signed_setting_prints_its_sign_and_a_menu_choice_its_number() {
        // Transpose -6 stores 0b1010 at bits 73..=76; display brightness 2 at 85..=86.
        let s = settings_body(&[(9, 0b0101_0000), (10, 0b0000_0100)]);
        let groups = ne7_settings_groups(&s);
        assert_eq!(value(&groups, "global transpose"), "-6");
        assert_eq!(value(&groups, "display brightness"), "2");
        assert_eq!(value(&groups, "memory protect"), "no");
    }
}
