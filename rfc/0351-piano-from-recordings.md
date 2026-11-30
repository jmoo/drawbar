# RFC-0351: A piano library from recordings

- Start date: 2026-11-20
- Authors: mikesprad
- RFC PR: [jmoo/drawbar#351](https://github.com/jmoo/drawbar/pull/351)
- Tracking issue: none yet

## Summary

Add **New ▸ Piano project…**, a way into building a piano library from recordings, next to **New ▸
Piano library (.npno)…**, which stays as it is. It asks what was recorded: one recording of the whole
instrument, a few recordings (one per layer, or one per range of keys), one recording per note struck,
or finished strokes. drawbar copies the WAVs into a new folder, and that folder is the project: there
is no project file. Each copy states the set's shape and category in its own settings, which is what
makes the folder a project. Opening any of its WAVs opens the project's tab: Detect, Build and Save
all for the whole set, an overview of every WAV side by side in note and layer order, and the picked
hit's editor under it.

## Motivation

RFC-0276 built the take editor and `nord piano prep`, but in drawbar they can be reached only by
knowing where to look:

- The take editor is what a WAV opens as. Nothing in the New menu says so, and **Build piano
  library…** shows only once the WAV is open.
- **New ▸ Piano library** says it "encodes one WAV per stroke". A long take picked there with no
  regions is read as a single stroke on one key, with no word that it should be detected first.
- A folder of one-note recordings, the way most sample sets come, can be prepped only by `nord piano
  prep`. Detect in drawbar sees one file at a time, so it cannot place a note's files as layers by
  level: every file's single hit is named the same layer, and the build refuses them.
- The same goes for one take per velocity layer, which `prep` handles and drawbar does not.

Trying it on a set of 50 one-note WAVs, I found no way to get from them to a library in drawbar:
import gave 50 WAV documents, each detected on its own, and no one view to check them in.

## Guide-level explanation

**New ▸ Piano project…**, whose hover reads "prepares WAVs for a piano library; copies them into a new
folder", opens a file picker, and drawbar reads the WAVs picked. **Add WAVs…** in the dialog adds more,
from any folder. A single WAV is one recording of the whole instrument, and nothing is asked. For
several, the dialog asks what they are, offering only what several WAVs can be:

```
What do you have?
( ) A few recordings: one per layer, or one per range of keys
    each a take of many notes: every note at one level, or some of the keys at every level
( ) One recording per note struck
    each WAV holds one note, struck once; its level sets its layer
( ) Finished strokes, cut and looped
    named like 060-b0-l00.wav; kept as they are, to check and clean
```

drawbar picks its best guess from what it read: finished strokes where the files are named as strokes
or already marked, one per note where each holds one hit, a few recordings where each holds many.
Choosing another reads the rows again, so a wrong guess shows at once. drawbar asks for the shape
rather than deciding it outright, because the shape tells the detectors where a gain change or a new
noise floor can begin, as RFC-0276 chose. Whether a few recordings are layers or ranges is not asked:
takes over the same notes are layers, and takes over different notes are ranges.

- **One recording**, a single WAV, is today's take: its hits found, a note's hits its layers by level.
- **A few recordings** are either one per layer, each playing every note once with the loudest
  first, or one per range of keys, each a take of its own over its notes. A note found in two
  recordings of ranges is refused with both names, not merged.
- **One recording per note** is `nord piano prep`'s folder of one-note files: each file's note from
  its pitch, its layer from its level among its note's files. Every file with a hit becomes a layer of
  its note: near-equal levels can still differ in tone, so none is dropped for its level. Where the
  files are numbered as one series and most pitches rise evenly with the number, a pitch that breaks
  the series takes the note the series puts there (a top note's hammer knock, or a low note's missing
  fundamental, is otherwise read as another note).
- **Finished strokes** are kept as they are, and can still be checked, cleaned and adjusted. Each is
  marked whole from its name when the project is created, keeping its loop.

The dialog lists each WAV with what was found, for example:

```
Name [Grand]   Category [Grand ▾]
Grand-01.wav    C1, layer 2 of 3
Grand-02.wav    no note found: left unmarked
Grand-03.wav    too quiet: left unmarked
Broken.wav      did not read: …
                                        [Add WAVs…]
```

The rows only report; nothing is fixed there. The name, prefilled from the first WAV's, names the
project's folder, and the category starts on the first WAV's own. **Create** copies the WAVs into a new
folder in the library, each with what was found marked in it and the set's shape and category stated
in its settings, and opens the project. A set whose WAVs differ in rate or channel count is refused
before Create, naming two of them.

### The project's tab

The project opens in a tab of its own, named after its folder. Opening any WAV of the project from the
library opens that tab with that WAV picked. From the top:

- **The project's row**: **Detect** over the whole set, its too-quiet limit ("Skip hits [54 dB] or less
  over noise"), **Build piano library…** and **Save all** with a count of the WAVs holding unsaved edits.
  Detect asks before it replaces hits already marked, counts "Detecting 3 of 50…" as it goes, and
  writes each WAV's new marks as an unsaved edit, so Undo takes them back.
- **The overview**: every WAV side by side, ordered by its lowest marked note and then its loudest
  layer, a quarter second apart. A WAV marking no hit sits where its name puts it when the set is named
  in sequence (after the note its name states, or after the WAV numbered before it), and otherwise at
  the end. Each is labeled with the notes it holds (`C4 l00, l01`), or its file name where it holds
  none. The overview is the take editor's own lane, so it looks and handles the same: the log or linear
  scale, Zoom in, Zoom out and Whole file, dragging and its scroll bar. It is drawn from a summary of
  each WAV's peaks read once, so the set's audio is never held whole. The picked WAV is drawn as it is
  and the others faded, and the hit open in the editor is outlined.
- **The hit editor** of the picked WAV, as the take editor shows it today. Clicking a hit in the
  overview opens it there; clicking where no hit is marks a place to add one. **←** and **→** step
  through a WAV's hits and on into the WAV before or after it.

Closing the tab with WAVs holding unsaved edits asks **Save all**, **Discard all** or **Cancel**, as a
tab edits files that have no tab of their own (#410).

What the whole set is built with is stated in each WAV once, at Create: its category, whether it is
cleaned and whether its notes decay. **Build piano library…** starts on what the WAVs state and can
change it for that build only, so a large set is never rewritten for a setting. Instrument gain is set
in the piano document after the build, as for any library.

A WAV opened on its own from the library, outside a project, is unchanged: it opens in the take editor,
and **Build piano library…** works as it does now.

One string of **New ▸ Piano library** changes. Its hover says "encodes one WAV per stroke", but it also
builds each marked hit of a take, and takes a recording nobody has marked as a single stroke on one
key, with no warning. It becomes "builds from finished strokes or marked takes; for raw recordings use
Piano project…".

## Reference-level explanation

### nord-format: a set of takes

`nord piano prep`'s set logic moves out of `nord-cli` into `nord_format::take::set`, so drawbar and the
CLI share it:

- `Shape { PerLayer, PerRange, PerNote }`; one take on its own is planned as now.
- `set::plan(count, shape, &PlanOptions, skips, read)`: for each take its `plan::Plan`, or why it did
  not read, and for a one-note take where it was placed. Each take is read through `read`, so none is
  held with the others.
- `PerLayer` and `PerNote` are what `prep` does now with several takes and with a folder.
  `PerRange` plans each take on its own, as a single take, and refuses a note two takes both name.
- `PerNote` reads the files' names: a near-equal take of one named series is kept as a layer, and a
  pitch off an evenly numbered series' line takes the line's note. Its three steps are public, so a
  caller can run them a few takes at a time: `one_note` and `struck` for each take on its own,
  `place_notes` from the hits struck alone, and `as_layer` for each take placed.
- The CLI's listing, file walking and writing stay in `nord-cli`. `prep` gains `--ranges` for
  several takes that are ranges rather than layers. `prep FOLDER` still walks its subfolders: it reads
  sources, as Create does.

### nord-format: a folder as a set

- A WAV's settings (its `npno` chunk) gain a `shape=` line: `take`, `per-layer`, `per-range`,
  `per-note` or `strokes`. Create writes it in each copy. An older build keeps the line as one it does
  not know.
- `take::folder::shape_of` says what a folder's WAVs make it: no project where none states a shape, a
  project of the shape they state, or an error naming two that state different ones. A WAV stating
  none, such as one added later, belongs to the project it sits in. Only the WAVs directly in the
  folder count.
- `take::folder::order` is the overview's order, moved down from drawbar.
- `wav::skim` reads a WAV's format, length, marks and settings from its chunk headers and the chunks
  those sit in, never its samples, so telling a folder is a project costs a few small reads per WAV.

### nord-format: detection and build

Working through real sets showed where the detectors and build fell short. These change what any take
builds into, not only a project's:

- **Loops.** Detect and Add ▸ Loop run a scored search: lengths of whole periods from 0.5 to 5 s, ends
  no later than where the note sinks to 20 dB over the floor, scored on the waveform match at the
  join, the level step and the lift, with a later start preferred, since a quieter stretch hides a
  join's faults. The build's join crossfade is 150 ms (was 30 ms). Settings were chosen by ear over
  eight listening rounds on piano, Wurlitzer and organ.
- **Key-ups in one-note files.** A recording of one note finds its key-up as a damper's fall (steeper
  than the decay before it, from well over the floor, staying down), so beating dips and hiss are not
  taken for key-offs. A hit added there gets a release only where a damper fell.
- **Note-off fade.** Each attack's note-off fade slopes by note per category, as measured vendor
  libraries do (Upright 50 to 35 from A0 to C8, Grand 35 to 26, Wurlitzer 28 to 19), in place of 32 on
  every attack.
- **Releases** are balanced against their attack only within one recording; a release recorded apart
  from its attack plays 18 dB under its note's loudest attack, as New ▸ Piano library's stroke WAVs do.

### drawbar: the project

- A project is a folder of WAVs whose settings state a shape. The browser opens one of its WAVs as the
  project's tab, a new kind of tab beside Library and Keyboard, named after the folder. Nothing new is
  written to disk.
- The overview keeps, per WAV, its peaks per 256 frames, its length and its marks: a few kilobytes,
  read from the WAV once and its audio let go. A WAV whose bytes change, as a saved edit or Detect
  changes them, has its outline read again alone.
- Detect over a project hands the WAVs to the work a batch of at most 64 MiB at a time, and each WAV
  answers with its marks and counts only. One note per WAV takes two passes: each WAV planned on its
  own for the hit it strikes, the set placed from those hits, then each WAV placed as a layer planned
  again as that layer. What it finds is what planning the whole set at once finds.
- **Build piano library…** hands every WAV that marks a stroke, as it is now, unsaved edits and all,
  to the same build as New ▸ Piano library, whose marked takes already build together. The log names
  any WAV left out.

## Drawbacks

- Copying the recordings into the library doubles their space on disk. drawbar keeps everything it
  works on in its library, and on the web there is no path to point at instead.
- Detect writes an unsaved edit into every WAV of a project, and an unsaved WAV is held whole until
  it is saved. A large project detected and left unsaved fills the 1 GiB drawbar holds. Save all,
  the close prompt and #410 keep it in sight; #399 (marks held as an edit over the saved file) would
  let such WAVs go.
- A project has no file of its own to rename, move or tag as one item; its folder is moved as a folder.

## Rationale and alternatives

This RFC first proposed a `.drawbar-piano` project file and a long view of the recordings joined end to
end. A review of four ways to keep a set (a project file, a draft library, a set kept in the library's
own records, and the folder as the set) chose the folder:

- **The project file and joined long view.** Built first. Holding a large set whole for the long
  view ran past the 1 GiB drawbar holds (450 one-note WAVs of 1 MB came to about 1.3 GB), and the file
  had to follow every rename of its WAVs. The overview gives the same single place to look while
  holding a few kilobytes per WAV.
- **A draft library**, a partly built `.npno` rebuilt on every fix. Rejected: every fix is a full
  rebuild, and a set that does not build yet has nowhere to live.
- **The set kept in the library's records** ("Sessions"). Possible later through #360's relations;
  the folder needs nothing new.
- **Settings in a set record or read back from the last build.** Rejected for now: each WAV states them
  once at Create, and Build can override them for one build, which needs neither.
- **Asking the question inside New ▸ Piano library.** Rejected: it would change a dialog that works
  for what it does today. A separate entry leaves it as it is.
- **Doing nothing** leaves drawbar's piano building usable only by those who know the CLI.

## Prior art

- RFC-0276: the take editor, Detect, `nord piano prep` and its three take shapes.
- New ▸ Sample Editor project, which copies its WAVs into a new folder.
- `nord piano prep` with a folder or several takes, which built a library from a set of organ
  recordings before this RFC.

## Unresolved questions

- Whether Detect on a project should save each WAV as it goes, relying on Undo, rather than leave an
  unsaved edit in each (#410).

## Future possibilities

- Working in place on a folder shared with a DAW, re-detecting after new takes with no import.
- Linking a built library back to the project it was built from through #360's relations, so Build
  can start on the last build's settings.
- A retake of a few notes merged into a project.
