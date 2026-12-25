# RFC-0276: Build piano libraries from a recorded take

- Start date: 2026-10-28
- Authors: mikesprad
- RFC PR: [jmoo/drawbar#276](https://github.com/jmoo/drawbar/pull/276)
- Tracking issue: [jmoo/drawbar#347](https://github.com/jmoo/drawbar/issues/347)

## Summary

Turn one long recording of an instrument, or a folder of one-note recordings, into the strokes of a
piano library, with the recording itself as the document. Detectors find the hits, name each one's
note by its pitch and its layer by its level, mark each attack and release, and find a sustain loop.
The user tells them nothing; what they get wrong is fixed in the take editor. On Save, the results
go into the WAV as standard regions and loops, labeled with stroke names. New ▸ Piano library then
builds from "a WAV, or a named region of one". Leveling, fades, hum removal and the loop crossfade
are build rules. The processing is pure functions over sample buffers in `drawbar_format::take`, beside
the WAV reading and writing in `drawbar_format::wav`. It is exposed as a `drawbar-cli` command, `drawbar-cli
piano prep`, and as a take editor in drawbar. A Python prototype did all of these steps first;
libraries built from its output play on a Stage 4.

## Motivation

A piano library starts as one long recording. Each note is played at several strengths, held,
released, and followed by a gap. New ▸ Piano library takes one finished WAV per stroke. Today every
stroke has to be cut, leveled, looped and named in other software first. For a modest library of 13
roots × 3 layers plus releases, that is 66 files edited by hand. It is also the step where most
mistakes happen: the wrong layer order, key noise before the strike, a fade inside the loop, or
releases too quiet to hear.

None of the general-purpose audio tools knows what a stroke needs. The attack has to start on the
strike, the release has to come from the same hit's key-up, the loop has to end before the damper,
and the levels must follow the library's rules rather than each file's. Nord's own Sample Editor
handles key zones but not velocity layers, and it does not export WAVs.

The prototype shows the gap can be closed. A Wurlitzer recorded through an interface (8.5 minutes,
91 hits, 23 roots, 2 to 4 layers per root) and an earlier phone recording of the same instrument (13
roots, 3 layers) each went from one WAV to a library that plays on a Stage 4 in a single run. Hit
splitting, note naming, layer order, cuts and loops came out right without hand editing; a sheet
listing the notes and a few hits to drop was the only input.

## Guide-level explanation

Recording stays outside drawbar. Anyone recording an instrument already has an audio interface and
software that records, so drawbar starts from the WAV. WAVs are documents in drawbar, as Nord files
are, and the take editor follows the other document editors.

1. **Open a take** (PCM of 8 to 32 bits, or 32- or 64-bit float, mono or stereo, at 8,000 Hz or
   more). drawbar-web opens WAVs of up to 120 MB; a larger take is for the desktop app. A take comes
   in one of three shapes, so the detectors never have to guess where a gain change or a new noise
   floor begins:
   - **One take**, each note played at every velocity in a row, loud to soft or in any order.
   - **One take per velocity layer**, each playing every note once, loudest take first. Each take is
     one layer whatever its level, so the gain may be raised for the softer ones, and each take's
     floor and hum are measured on their own. A note played twice in a take keeps its last hit.
   - **A folder of one-note takes**, one WAV per hit, each a note struck, held and released, with no
     loop: the way free sample sets are usually published. Each WAV is a take of one hit. Its note
     comes from its pitch and its layer from its level among the WAVs of its note; file names are
     not read. See One-note takes.
2. **Rate.** Detect and the take editor work at the take's own rate, and Build resamples each stroke
   to 35,002 Hz, the rate the instrument plays at, with its marks. The take is never resampled in
   place, so no Resample step is needed. `drawbar-cli piano prep` writes its regions into a 35,002 Hz copy
   instead, at the take's bit depth (24-bit or float); the build goes to 16-bit.
3. **Detect.** Detect names each hit's note by its pitch, keeps a note's hits as its layers, loudest
   first, and leaves out hits too quiet to use. It runs only when pressed, writes regions and is
   done. Where the take marks regions already, it asks before replacing them ("Detect will replace
   any hits already defined"). Its one setting is the too-quiet limit, **Skip hits [54 dB] or less
   over noise**. `drawbar-cli piano prep` takes more, for takes whose pitch or level misleads; they are
   inputs to the detectors, not stored:
   - `--notes`: the notes in playing order, as names or numbers (`B1,D2,F#2`). Takes of one layer
     each take their layer from their order.
   - `--layers`: the most each note keeps, where it has more hits than wanted. Without it, a note
     keeps every hit it has.
   - `--order played`, in place of loudness: the first hit of a note is the loudest layer. This
     suits players who play loud, medium, soft, and recordings whose level can't be trusted (a
     phone's automatic gain made measured loudness useless on our first test take).
   - Loudness, the default: hits sorted by measured level, with near-duplicates within 1 dB dropped
     and, under `--layers`, the kept ones spread evenly in dB.
4. **Take editor.** The take's waveform, with a box over each hit the regions mark (`C4 v22`), and
   under it the picked hit's own lane with its cut points. Both lanes start linear, so a hit's shape
   shows as it decays, and small + and − at the right bend the scale toward log so quiet releases
   show; lines at levels of full scale make clear the scale changes, not the gain. Each edit changes
   the WAV's regions, held until Save, and Revert takes them all back:
   - drag a hit's start, key-up, release end and loop on its lane: move the regions or loop. Loop
     points snap to a rising zero crossing (Alt places them exactly);
   - rename a hit by typing its note and layer in its name box: relabel its regions. A name the
     build would refuse is refused;
   - Add ▸ Hit at a place clicked in the take, where Detect missed one: drawbar finds the strike,
     its key-up and pitch, and guesses the note and layer, or marks default regions there to adjust;
     Add ▸ Loop and Add ▸ Release give the picked hit default ones;
   - Delete ▸ Hit, Loop or Release: delete those marks; the audio is never touched.
   Play original plays the hit as recorded; Play hit plays it as the instrument will (hold it as a
   key, or click for the whole hit, loop and release); Loop wrap cycles the loop's join; Release
   plays the release alone. ← and → step through the hits. The notes-by-layers overview is drawbar's
   own piano grid, so the take editor does not repeat it.
5. **Save** with drawbar's global save. Edits are held until then and written in one write.
6. **Build.** New ▸ Piano library takes the WAV and builds a stroke from each labeled region, so
   template, kind, gain and format work as they do now. It renders a fresh npno each time. **Build
   piano library…**, beside Detect, opens it with the open take as it is, unsaved edits included.
   **Don't decay long notes** (`--no-decay`) states no fade on any stroke, releases included, so an
   organ, pad or strings holds its notes and its releases ring out their recorded tail; the
   instrument has no organ category, so such sounds are built as Hybrid. Heard on hardware with an
   organ.

The editor uses the standard document top bar for the file name, with a row under it for Detect, its
too-quiet limit and Build piano library…. The left bar stays the file tree. Everything about the
picked hit sits in the document, under the take; the right sidebar keeps the global Selection and
Tags cards, as for any other document. In the browser, the noise search, Detect and the build run in
a worker, so the page stays live while they work.

The WAV is the record. A user decides only where each stroke sits, what it is, and where its loop
is, and standard RIFF chunks hold all three:

- a `cue ` point and a `LIST`/`adtl` `ltxt` region per stroke, labeled with the name the build
  already reads (`060-b0-l00` for the attack, `060-b2-l00` for the release);
- a `smpl` loop tied to the attack's cue ID, for a note that sustains;
- for a note that dies before its key-up, a region at the end of its attack labeled
  `060-b0-l00-fade`, where it starts fading to silence.

Two choices about the whole take sit in a small private chunk, id `npno`, of `key=value` lines, with
lines it doesn't know skipped: the category it builds as (`kind=wurlitzer`, the words `--kind`
takes) and whether it is cleaned of hum and hiss (`clean=off`). `drawbar-cli piano build` reads them:
`--kind` defaults to the takes' category, and takes that disagree are refused.

A save rewrites only the `cue `, `LIST`/`adtl`, `smpl` and `npno` chunks. The audio and every other
chunk are kept byte for byte, so another app's data is never dropped. Nothing else is stored: no
sheet, no hit states, and no overrides to re-match when a detector changes. Other editors can read
and write the same regions.

| Step | Today | With this RFC |
|---|---|---|
| Split a long take into hits | — | Onset detection that skips clicks and handling noise |
| Name each hit's root | `060-b0-l00.wav` names or the dialog | From its detected pitch, octaves checked against its neighbors; `drawbar-cli piano prep` also takes a note list |
| Choose velocity layers | `lNN` or `vNN` names | By measured loudness or playing order; renamed in the take editor |
| Cut the attack | Whole WAV | Strike detection, key-up detection, length cap |
| Cut the release | Separate WAV by hand | From the key-up of the same hit, kept only when it stands clear of the noise |
| Level | Per-WAV gain (#165) | Build rules from the audio (#279); releases keep their recorded balance with their attack |
| Loop | From a WAV's `smpl` loop (#256) | Loop search, written as a `smpl` loop on the region; crossfade at build; covers #257 |
| Background noise | — | Too-quiet hits left out; hum removed and hiss followed down per stroke at build |
| Sample rate | Resampled at build | Detect at the take's own rate; Build resamples strokes and marks together |
| Layer values, thresholds, trims, build | New ▸ Piano library (#267) | Builds from labeled regions as well as whole WAVs; v6 defaults in #278 and #279 |

## Reference-level explanation

Provenance uses the forms in `CONTRIBUTING.md`. "Heard on a Stage 4" means a by-ear check on our
instrument (Stage 4, OS 1.64), loading the library through Sound Manager.

### Input and resampling

- The take is read as PCM of 8, 16, 24 or 32 bits, or 32- or 64-bit float. A recording straight from
  an interface is normally 24-bit or float; #165's reader took only 16-bit. drawbar's WAV document
  converts to floating point for the waveform and the player, and keeps gain edits in the file's own
  format. Only the build goes down to 16 bits.
- A WAV under 8,000 Hz is not opened: the detectors filter, find pitch and find noise up to
  frequencies a lower rate cannot hold. drawbar-web opens WAVs of up to 120 MB: opening a take costs
  the page several times its file in memory, finding its noise as much again, and a browser tab gets
  at most 4 GB, often far less.
- `drawbar-cli piano prep` writes a band-limited resample to 35,002 Hz at the take's own bit depth (24-bit,
  or float for a float take) as a new WAV, and detection and loop search run on that, so its loop
  points are where the build plays them. On the interface take, detecting at 35,002 Hz rather than
  the take's 44.1 kHz gave 146 strokes for 148: one key-up and one release fell just the other side
  of their thresholds. That is accepted. drawbar's Detect runs at the take's own rate, and the build
  resamples the marks with the audio.
- The detectors read the mean of a stereo take's channels. Its strokes keep both channels, with one
  loop for both.

### Hits

- Envelope: RMS in 10 ms frames, after a 15 Hz highpass, on the take as recorded.
- Onset: the envelope rises 15 dB above its minimum over the previous 150 ms and is still 15 dB
  above the noise floor (the 10th-percentile level) 100 ms later. The second test rejects clicks. Of
  onsets closer than 1 s, the loudest wins. Only the first frame of a rise counts; otherwise a note
  whose level wavers drifts the onset 30 to 50 ms late.
- Level of a hit: the envelope's maximum over its first 100 ms.
- Pitch of a hit: over 50 to 550 ms after the onset, the fundamental whose harmonics stand highest
  in the spectrum, preferring the higher of two that score alike, so a soft note's noise does not
  pull it an octave down. A harmonic product spectrum, tried first, was fooled by mains hum on soft
  treble notes.
- Too quiet: a hit whose peak is less than 54 dB over the hum-free floor is left out. Leveling
  brings its hiss up with it: soft treble hits recorded about 30 dB over the floor gave very noisy
  loops (heard on a Stage 4).

### Notes and layers

- With no note list, each hit is named by its pitch, rounded to the nearest note. A hit an octave
  off the line its neighbors in playing order make is moved onto that line, which catches the octave
  errors common on low notes, and is warned about. On the interface take, pitch alone named 90 of
  its 91 hits as its take sheet did; the other, a second key caught with the first, is one the sheet
  skips.
- With a note list (`drawbar-cli piano prep --notes`), hits are assigned by walking it in order. A hit
  moves on to the next note when its pitch class is nearer that note's than the current one's.
  Dropped hits take no part. Comparing pitch class tolerates the octave errors common on low notes.
- A hit more than half a semitone from its note's pitch class gets a warning.
- The number of layers comes from the take: Detect and `drawbar-cli piano prep` keep each note's hits, so
  a take played with 4 strikes over the middle octaves and 3 elsewhere builds 4 and 3 layers.
- More hits than `--layers` allows: loudness mode keeps the hits nearest evenly spaced levels
  between the loudest and softest; playing-order mode keeps the first N.
- Layer values are named into the stroke names, and the build turns them into thresholds as it does
  now. Three layers take 0, 20 and 70, and four take 0, 22, 50 and 85, both chosen by ear on the
  instrument. Confirmed on hardware. One, two and five layers take the values vendor libraries use,
  and six or more are spread evenly from 0 to 100. Inferred from specimens; not confirmed on
  hardware.

### One-note takes

- Each WAV of the folder, its subfolders too, is read as a take of one hit: its loudest hit, whose
  cuts, release and loop are found as for a hit of a long take.
- Floor: each WAV's own, read on its rest. Of the half seconds after its loudest frame, the rest is
  the quietest by median whose halves lie within 1 dB of each other, at least 10 dB under the
  loudest, mostly not digital silence, and with nothing 6 dB quieter after it, so a fade, zero
  padding, a slow decay or a plateau of the release is not taken for it. Nor is a half second that
  still sounds the note: most of the note's first four harmonics peaking 6 dB over the bands beside
  them, as a slow tail cut before it reaches the hiss does and hiss does not. A held note fills most
  of its file and rests only after its key-off, so the long take's floor, the level a tenth of the
  frames are under, would read the note itself (an organ A3: -77 dB read, -96 dB real). A WAV with
  no rest has no floor to read: it is not held to the too-quiet limit, and the build finds no noise
  in it and builds it as recorded.
- Note: its pitch. The folder's hits are sorted by pitch and named as a long take's are, so the
  stretch check has each note's neighbors to go by. Each keeps the octave its pitch was read in.
  File names are not read: in one free set the numbers in them were indexes, not MIDI notes. With no
  playing order, a pitch read an octave off lands among the wrong note's WAVs, for the user to fix.
- Layer: its level among the WAVs of its note, loudest first, as a long take's hits are chosen. A
  WAV within the layer gap of a louder one, such as a second round-robin, is left out: the
  instrument has no round-robins.
- A WAV with no hit, no pitch, or too little level over its floor is listed and left out.
- `drawbar-cli piano prep FOLDER` writes each WAV's regions into it, and New ▸ Piano library builds from
  all of them at once; it refuses takes mixed with WAVs of one stroke each.

### Cuts

- Strike: the first sample within −12 dB of the hit's early peak, minus a 1 ms pre-roll, found on
  the take before any filtering. Vendor attacks reach −6 dB within 1 ms (inferred from specimens).
  Key noise kept before the strike delayed the attack, more so on keys below the root (heard on a
  Stage 4). Finding the strike after hum filtering moved it and left a click (heard on a Stage 4).
- Key-up: the earliest 0.2 s window whose fall is within 3 dB of the steepest fall of at least 10
  dB, starting while the note is 15 dB above the noise floor, searched from 0.3 s after the onset.
  The damper's thump can delay that window, so the slow decay over 0.4 to 0.15 s before it is fitted
  with a line. The key-up is where a line through the fall crosses it, found from the first frame
  that leaves the decay line by 3 dB for 3 frames running. On synthetic takes with known key-ups (6
  seeds, 102 key-ups) the error is −20 to 0 ms; the plain steepest-window version was 30 to 260 ms
  late.
- Without a key-up, the attack ends where the note sinks to 6 dB above the floor, and the hit has no
  release.
- Attack length is capped at 6 s by default. Vendor attacks are at most about 6.5 s, the lowest
  notes longest (inferred from specimens).
- Release: from 5 ms before key-up to where it reaches 6 dB over the quiet just before its hit,
  searched from the key-off's peak, at most 1 s. At build it fades in over 5 ms and out over at most
  40 ms. Against the take-wide floor with its hum removed, key-offs ran on 100 to 500 ms into hum
  and hiss. A release is kept when its key-off peak stands at least 10 dB over that quiet, or the
  note is at least 25 dB over the floor at key-up, so a damper's thump on a note that has nearly
  died is kept. Releases with neither were mostly hiss, and leveling made them buzz (heard on a
  Stage 4). Vendor releases run 0.5 to 0.9 s (inferred from specimens).
- At build each attack fades in over 0.3 ms, so it never starts on a step.
- No fade at the end of a looped attack: the end sits inside the loop. A fade there produced a loud
  square wave or fast clicking once the loop played (heard on a Stage 4).

### Keys past the take

- A root plays from 12 semitones under it to one over. In a format 6 library built from rules, the
  build pitches the lowest root's strokes down, and the highest's up, to roots that reach the 88
  keys A0 to C8, by at most 12 semitones each, as the prototype did. A stroke is pitched by the
  ratio of denominator at most 2000 nearest its interval, after cleaning and before its loop or fade
  is shaped, which are moved with it.

### Level

- Vendor libraries keep every layer near the same peak (inferred from specimens: attack layers peak
  at −12.5 to −17.5 dBFS), and the playback gain does the rest.
- A format 6 library built from rules (#279) plays each stroke at its root's loudest layer's level,
  whatever the stroke's own level, and each root at its loudest layer's audio level. So before
  rounding to 16 bits, the build brings every region of a take to one peak, −13 dBFS, as the
  prototype did. #279 levels each layer against its root's loudest, but not one root against
  another. Kept at their recorded levels, the treble roots of the interface take played 2 to 12 dB
  under the prototype's, and the top end sounded quiet and lifeless (heard on a Stage 4); brought to
  one peak, every attack plays within 0.3 dB of the prototype's. Unraised, the releases held 5 to 6
  bits, needed more boost than the instrument gives, and so turned the whole library down 24 dB. Now
  a release that needs more boost than the instrument gives plays quieter, at the most boost there
  is, and only an attack or resonance stroke turns the library down. A format 5 library, or one from
  a template, plays each stroke's own level, and nothing is changed.
- Releases from a take keep their recorded level under their own attack (the region of their root at
  their layer), lifted by at most 12 dB and never louder than 14 dB under it. A release from a
  directory of WAVs keeps #279's fixed trim, since each WAV may have been leveled on its own. Both
  levels are measured on the strokes as the build cleans them: on the raw take, hum and hiss read
  the quiet treble key-offs of the interface take about 10 dB louder than they are. Cleaned, every
  release from F#4 up plays within 0.1 dB of the prototype's balance less its 1 dB offset, and those
  below within a few dB. Scaled with their attack's gain alone, they sat 35 to 57 dB down and could
  not be heard. Leveled all to one peak, the quiet key-offs were lifted 25 to 40 dB and their noise
  came up with them (heard on a Stage 4). Trims up to about 49 dB under the attack have played fine
  (heard on a Stage 4).

### Loop

Two cases, decided by how the note decays before its key-up:

- **Dying notes** come within 20 dB of the floor before the damper, 150 ms before the key-up, and
  would finish fading before it: mostly short treble notes. They get no loop. Detect writes a fade
  region from where the note came that near the floor to where its fade reaches silence, and the
  attack ends there. At build the stroke follows the note's own decay rate, fitted over the 400 ms
  before, slowing to a third of it, down to 70 dB under its peak, then loops on 100 ms of silence.
  The fade only lowers the audio, so the noise goes down with it. A loop placed in such a note sat
  in the noise and clicked, and a straight line in dB was heard as a fade that stops (heard on a
  Stage 4). Vendor dying notes also loop on silence, 48 to 63 dB under their peak (inferred from
  specimens).
- **Sustaining notes**, every other one, held ones included: a loop of about 500 ms, ending 150 ms
  before the key-up, clear of the damper, or earlier where the note sinks to 30 dB over the floor.
  Its length is a whole number of the note's periods, tuned within one period either side for the
  best normalized correlation between the audio before the loop end and the audio before the loop
  start. At build the decay across the loop is evened out so its end meets its start. 100 ms loops
  repeated the hiss audibly and beat against the note (heard on a Stage 4).
- Detect searches on each attack as the build cleans it, so the points it finds are those that play.
  On the interface take it loops the same 66 hits as the prototype and fades the same 9, the loops
  the same length to within 21 ms, starting a median 40 ms later, all matching 0.85 or better.
  Searched on the take with only its hum removed, three treble hits had swapped loop and fade.
- At build, the last 30 ms before the loop end are crossfaded (raised cosine) into the audio before
  the loop start, so the wrap is continuous. The crossfade length is the one build setting in the
  first version; a loop's length is set by dragging it. The match score is reported, and prep's
  listing warns below 0.5.
- The build shapes loops and fades from the marks alone, so a loop or fade moved in an editor is
  shaped the same way. It does so only for a take's regions: a directory of WAVs with their own
  loops is built as it is today.
- Written as a `smpl` loop, type 0, end frame inclusive, tied to the attack's region by its cue ID.

### Noise

There is no broadband denoiser in the first version. A spectral gate (STFT, profile from the take's
quiet frames) worked on the phone take but spoiled the treble loops of an interface take: a loud C5
loop's match fell from 0.86 to 0.15 at −12 dB. The best results of both takes used no gate (heard on
a Stage 4). Instead:

- **Too-quiet hits** are left out (see Hits). Treble boost and Dyno expose whatever noise a soft hit
  carries.
- **Hum.** Mains hum is tracked from the take, its frequency measured every 4 s. Each stroke of a
  take with hum gets a 4th-order high-pass at 0.7 × its fundamental; a take with no hum keeps what
  lies under its note, so its strokes keep their knock alike whether or not hiss was measured. Below F4 the strongest hum lines are also notched,
  but only where a line is at least 30 notch-widths from a partial of the note. The filters run
  forward only: run both ways, the notches rang ahead of the attack and, near a partial, on with the
  note (heard on a Stage 4). On the interface take, 93% of the floor was 50 Hz hum.
- **Hiss follow.** A low-pass that follows the note's own top end down as it dies. Its cutoff is the
  top of the highest 1/6-octave band where the note is still 6 dB over the take's hiss. It never
  rises again after the first 50 ms, so the strike keeps all its treble, and never falls under 1.5 ×
  the fundamental. It removes the hiss above the note and leaves the note alone where it is above
  the hiss. Treble boost and Dyno had made that hiss very loud (heard on a Stage 4). The take's hiss
  is measured in its quietest stretch with its hum out, on a 2048-point transform: 59 ms at 35,002
  Hz, where the prototype's 46 ms was 2048 points at 44.1 kHz.
- A stroke is cleaned by its root's equal-tempered fundamental, so the build needs only the marks.
  Its filters run in over the 2.5 s of take before it.
- Takes should open with 3 to 5 s of silence, be free of ground loops, peak around −6 dBFS, and hold
  each note until it has died. The docs say so.

### Output

- 16-bit at 35,002 Hz, at build, mono or stereo as the take is. Brought to one peak first, the
  regions are dithered: rounded after adding triangular noise of one step either way, so what
  rounding loses becomes a steady hiss under the note, not distortion that follows it down. Silence
  stays silent, so a note faded out loops on nothing. Each stroke has noise of its own, so a chord's
  strokes don't share it and add up as little as possible. On the interface take, the dither leaves
  the last half second of every attack within 3 dB of the plain rounding (median 0 dB). It costs
  bits: the library grew from 9.1 to 11.4 MB.

### Where the code goes

- `drawbar_format::wav` reads and writes WAVs: PCM of 8 to 32 bits and float, the `cue `, `LIST`/`adtl`
  and `smpl` chunks, and the `npno` settings chunk. Writing replaces only those chunks and copies
  the rest, so WAV metadata has one home.
- `drawbar_format::take` holds the detectors, the resampler, cleaning, sustain and the build of a
  take's regions: pure functions over sample buffers, with no UI and no instrument. It builds for
  wasm, so the web app gets it too. The build that turns strokes into a library already lived in
  `drawbar-format`, and it reads the same WAVs and regions, so the take code sits beside it; a separate
  crate is under Rationale and alternatives.
- The build accepts a region of a WAV as a stroke, named by the region's label, and makes on a
  take's marks every check it makes before reading its audio, so the editor can refuse an edit the
  build would refuse.
- Pitch detection, hum tracking and hiss follow need an FFT. `drawbar_format::take` has its own radix-2
  real FFT, about 100 lines, so it adds no dependency or license to vendor. Everything else is plain
  arithmetic and IIR filters.
- `drawbar-cli` gets `drawbar-cli piano prep TAKE.wav… [--notes …] [--layers N] [--order played]`, or `drawbar-cli
  piano prep FOLDER`. It writes the regions and loops into the take (or a copy, or one per take into
  a directory), and prints a listing of hits, layers, loops and warnings. `drawbar-cli piano build` takes
  one or more takes.
- The prep command is how the steps were checked on real takes before the editor existed. A user of
  the editor never needs it.
- `drawbar` gets the take editor over a WAV document, playing regions through the existing player,
  with the noise search, Detect and the build in a worker in the browser.

```rust
pub struct Hit { pub number: usize, pub onset: usize, pub next: usize, pub level_db: f64, pub pitch: Option<f64> }
pub struct Cuts { pub attack: Range<usize>, pub keyup: Option<usize>, pub release: Option<Range<usize>>, .. }
pub enum Sustain { Loop { start: usize, len: usize, score: f64 }, Dies { fade: usize, end: usize } }

pub fn resample::resample(take: &Audio, rate: u32) -> Result<Audio, Error>;
pub fn plan::plan(mono: &[f64], rate: u32, options: &PlanOptions) -> Plan;  // hits, notes, layers, cuts, sustain
pub fn plan::Plan::regions(&self) -> Vec<Region>;
pub fn plan::Plan::loops(&self) -> Vec<Loop>;
pub fn sustain::even_loop(frames: &mut [f32], channels: usize, rate: u32, l: &Loop, o: &SustainOptions);
pub fn sustain::fade_out(frames: &[f32], channels: usize, rate: u32, fade: usize, o: &SustainOptions) -> (Vec<f32>, Loop);
pub fn clean::Noise::of(mono: &[f64], rate: u32, floor: Floor) -> Noise;  // the take's hum and hiss
pub fn clean::Noise::stroke(&self, take: &[f32], channels: usize, start: usize, frames: usize, f0: f64) -> Vec<f32>;
pub fn build::cuts(file: &str, marks: &Marks, total: usize) -> Result<Vec<Cut>>;  // the build's checks on a take's marks
```

### Tests

Per CONTRIBUTING, these test behavior rather than snapshots:

- Synthetic takes with known answers: decaying tones at chosen times, levels and pitches, with
  clicks, hiss, hum and gaps. Hit times, note assignment, layer order and cut points are asserted to
  within stated tolerances. The prototype had this generator; its 18-hit takes come out right on
  hits, notes and layers.
- A loop on a pure tone matches to within a stated correlation, and the crossfaded wrap has no step
  larger than a stated bound.
- The hum filter lowers a synthetic hum line by a stated amount and changes a tone 30 notch-widths
  away by less than a stated amount.
- Region round trip: regions, labels and loops written to a WAV read back unchanged, every other
  chunk and the audio are byte for byte the same, and the build makes the same strokes from regions
  as from the same audio cut into separate WAVs.
- 24-bit and float takes read to the same samples as a 16-bit copy, within its precision.
- The Python prototype's output on our interface take was a hand-checked reference while porting.
  Neither is committed.

### Pull requests

The pull requests that build this RFC, and those that follow it, are listed in its tracking issue,
#347.

## Drawbacks

- It is a sizable addition: the take modules in `drawbar-format`, a CLI command and a take editor.
- The detectors are heuristics tuned on few recordings: two takes of one Wurlitzer, a four-note
  pilot, free sample sets and synthetic takes. Other instruments and rooms will find cases they
  miss, so the take editor's region edits are not optional.
- Without a broadband denoiser, a noisy recording gives a noisy library. Hiss inside the note's own
  band in its first second stays. The editor can only leave out the worst hits and say what the
  recording needs.
- The plan depends on other editors keeping `cue `/`adtl` regions and `smpl` loops when they save.
  One that drops them loses the user's work on that take.

## Rationale and alternatives

| Option | Why not |
|---|---|
| Keep preparing strokes in outside editors | Slow (one file per stroke) and error-prone; no general editor knows strike, key-up, release or loop rules |
| Nord Sample Editor as the front end | It has key zones but no velocity layers, and it does not export WAVs |
| A take document (a plan over the source WAVs, with a stored sheet and overrides) | A new file format that duplicates what WAV and npno files already hold, and its overrides must be re-matched whenever a detector changes |
| A new crate, `npno-prep`, taking all WAV handling out of `drawbar-format` | Proposed first. The library build already in `drawbar-format` reads the same WAVs and regions as strokes, so a second crate would split one build across two crates; the take code went into `drawbar_format::take` and `drawbar_format::wav` instead |
| Write regions on every edit | Rewrites a large WAV on each drag and floods sync history; the other editors write on Save |
| Find loops on the take and refine them after the build's resample | Two loop searches, and the points the user dragged are not the points that play |
| A spectral gate on the take | Spoiled the treble loops of an interface take, and the best results came without it |
| Ship the Python prototype alongside drawbar | A second runtime and language; it can't run in the web app, and its UI would be separate |
| A batch tool only, with no UI | Hit detection will sometimes be wrong; fixing it needs listening and dragging, which is a UI |
| Record inside drawbar | Players already have recording software and interfaces; it adds device and latency work for little gain |

If nothing is done, library building stays limited to people willing to hand-edit every stroke.

## Prior art

- **Vendor libraries** (inferred from specimens): roots every 1 to 9 semitones, 1 to 15 attack
  layers per root, attacks up to about 6.5 s with a sustain loop near the end (m0/m1 = loop start
  and length), releases of 0.5 to 0.9 s with no loop, and every layer stored near the same peak.
- **drawbar before this RFC**: New ▸ Piano library builds from one WAV per stroke (#165), reads
  `smpl` loops (#256), fades rule-built strokes at note-off (#258) and loops by a per-kind curve
  (#264). #257 asks for an automatic loop search and #263 for tunable settings; this RFC covers the
  first and feeds the second. #279 levels and sets release trims from the audio.
- **The prototype**: `prep.py` in our project (Python, numpy/scipy), driven by a TOML sheet. Built
  through #279 as format 6 and loaded on a Stage 4, its Wurlitzer library from the interface take
  plays with working loops, dying treble notes, releases on key-up and little hiss (heard on a Stage
  4).

## Unresolved questions

- **Other editors.** Which editors keep `cue `/`adtl` regions and `smpl` loops when they save? To be
  checked before relying on them.

## Future possibilities

- Undo in the take editor, as its own RFC.
- Linking a built npno back to its takes (#271 metadata, with #226), so a library can be rebuilt
  from them. Left out of the first version: it has many edge cases to test.
- More build settings (#263): levels, fades, loop length, the hum and hiss rules.
- Typed values for the cut and loop points, beside dragging.
- Other take shapes: one take per range of the keyboard, or a retake of a few notes merged into a
  library. Each needs the detectors to place gain changes and noise floors they can't yet tell
  apart.
- Writing each hit's measured pitch into the fine-tune table.
- A denoiser for the hiss inside the note's band, stronger along each note: the attack keeps its
  character with a light touch, while the tail is a few clean partials and can take a heavy one, or
  a mask around the note's harmonics.
- Other sound profiles. The first version is designed and tested on pianos: a sharp attack, a
  decaying tail and a release at key-up. The same steps need testing on sources with a different
  attack, sustain or decay, such as a slow swell or a steady sustained tone with no decay. Those may
  need other defaults, or generic templates for the build to apply.
