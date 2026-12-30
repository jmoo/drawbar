# RFC-0427: A folder of recordings is a piano session

- Start date: 2026-12-29
- Authors: jmoo
- RFC PR: [jmoo/drawbar#427](https://github.com/jmoo/drawbar/pull/427)
- Tracking issue: none; the RFC PR implements it

## Summary

A *session* is a folder of WAVs that drawbar opens, checks and builds into a piano library together.
The folder is the session: each WAV states in its own settings what kind of set it belongs to, and
there is no session file. **New ▸ Piano from recordings…** makes one, and is the only way to start a
piano. The session opens in a tab of its own, with every WAV in an overview above the picked WAV's
take editor. A **Build** card builds the library, and rebuilds it over the same file. Notes and layers
come from the audio, or from the file names where the names state them. It builds on two earlier
RFCs, RFC-0276 and the unmerged RFC-0351, and amends some of RFC-0276's rules; both are under Prior
art.

## Motivation

RFC-0276 made one long recording the document, with a take editor over it. Many recordings of an
instrument are not one file. They come as one WAV per note struck, one per velocity layer, or one per
range of keys. For those:

- Detect saw one file at a time, so it could not place a note's files as layers. Every one-note file's
  hit was given the same layer, and the build refused them.
- `drawbar-cli piano prep` could place a folder, but nothing in the app could.
- **New ▸ Piano library** read a raw recording as one finished stroke on one key, without a warning.
- Nothing showed the whole set, and nothing built a library again after a mark was fixed.

The constraints:

- **The WAV stays the record.** RFC-0276 keeps marks in standard chunks and adds no format.
- **A set can be larger than memory**, above all in the browser.
- **The files belong to the user.** A folder can be renamed, moved, copied or synced outside drawbar.
- **Detectors are heuristics.** What they get wrong has to be easy to see and to fix.

## Guide-level explanation

**New ▸ Piano from recordings…** opens a sheet, and WAVs are dropped on it or chosen. drawbar guesses
how to read them, and **Read as** changes the guess: layers or key ranges, one note per WAV, or
finished strokes. A single WAV is one recording of the whole instrument. Each row says what was found,
such as `C3, layer 2 of 3`, and with one note per WAV the note can be set by hand. **Create** copies the
WAVs into a new folder, marked. The originals are never written.

The session's tab is named after its folder. **Detect** marks every WAV that has no hits and leaves the
others' hits alone. **Detect again** reads the picked WAV over. The overview shows the WAVs in order of
note and then layer, and clicking a hit opens it in the editor below. Fixes by hand are unsaved edits
until **Save all**. Closing the tab with unsaved WAVs offers **Save all**, **Discard all** and
**Cancel**.

The **Build** card is first in the dock. On a WAV it lists the libraries built from it, each with
**Rebuild**, and holds **Build piano library…**. On a library it lists the WAVs it was built from. The
choices in the build sheet hold for that build. The library is saved in the session's folder.

A WAV copied into the folder later joins at once where it already states the session's shape. One that
states no shape joins only when the user chooses **Add**.

## Reference-level explanation

### What makes a session

- A WAV's private `npno` chunk holds a line `shape=`, one of `take`, `per-layer`, `per-range`,
  `per-note` and `strokes`. Create, Add and `drawbar-cli piano prep` write it.
- A folder is a session when at least one WAV directly in it states a shape and all that state one
  agree. Its WAVs are the ones that state it. Where two disagree the folder is not a session, and
  opening it says which.
- Sessions are found as a library opens, from the WAVs' chunk headers and settings, not their audio.
  Nothing about a session is kept in the app's storage or as an entity of the library.
- The chunk also holds the set's category (`kind=`), whether held notes decay (`decays=`), whether the
  audio is cleaned (`clean=`), and whether the floor is read as a one-note file's (`floor=`).

### Reading notes and layers

With one note per WAV, notes and layers come from the first of these that fits the set:

1. **Stroke names.** Where every WAV is named as an attack (`060-b0-l01`, `060-b0-v30`) or a key-off
   (`060-b2-l00`), each attack is the note and layer its name states. Its layer value is the one
   `piano build` gives that name. New and Detect mark a key-off over its whole file, and `prep` leaves
   it out. A set that mixes `l` and `v` on one note, or names one layer twice, is refused.
2. **Note names.** Where every name ends in a note, before any take number (`Ivy-C3.wav`,
   `Ivy-C3_v2.wav`), New and `prep` take that note, and layers come from level. A row whose pitch
   reads another note says so.
3. **Pitch and level**, as in RFC-0276. Where the names number the notes in order, a pitch that strays
   from the series is put back on it.

A note set by hand in New wins over all three. Once a WAV holds hits, its notes are read from them and
not from its name.

Pitch alone is not enough: at the top of a piano it can read the hammer's knock, and at the bottom the
fundamental can be missing.

### Detect

- Detect plans the unmarked WAVs around the marked ones. A new layer takes a value between its
  neighbors' values. Where none is free, every layer of that note takes a new value in loudness order,
  which renames layers in marked WAVs but moves none of their marks.
- It writes all the changed WAVs as one change, so one Undo takes it back. If any of those WAVs has
  unsaved edits or changed on disk, nothing is written and the WAVs are named.
- It reads the session in batches, adding WAVs until a batch holds 64 MiB or more, so a batch can pass
  64 MiB by up to its last WAV. The overview keeps a summary of each WAV's peaks.

### Build and Rebuild

- A build reads each WAV three times, one WAV at a time: its marks, its strokes' levels, then the
  strokes to code. No WAV's audio is held past its turn.
- The library records its WAVs through RFC-0360's `built from` relation, in the change that saves it.
- Rebuild keeps the library's name, format, category and gain, and saves over the same file as one
  change. Where the library's folder is a session that still holds a WAV the library was built from,
  it reads the session again, so marked WAVs added since are built too. Otherwise it builds only from
  the library's own WAVs that are still here, and refuses where none is, even if the folder holds
  marked replacements. It also refuses while the library has unsaved edits.

### Changes to RFC-0276

RFC-0276 stands except for these rules. Some reached `master` in earlier pull requests; they are listed
so the changes are in one place.

| RFC-0276 | This RFC |
|---|---|
| File names of one-note takes are not read | They are read, as above |
| A one-note WAV near the level of a louder one is left out | It is kept as a layer where the two are named as one series |
| New ▸ Piano library builds from WAVs or marked takes | New makes a session. The build starts from the **Build** card, for a single WAV too |
| The `npno` chunk holds the category and whether to clean | It also holds the shape, the decay choice and how the floor is read |
| A key-up is the steepest fall of at least 10 dB | In a one-note file, it must also be twice as steep as the note's own decay, fall 20 dB in 0.2 s, start within 45 dB of the loudest and come within 20 dB of the floor within 1.5 s |
| A note either loops or fades | A one-note file that ends within 4 seconds of its strike, at least 50 dB under its loudest, with no rest after the note and no key-up, plays whole, with neither |
| A loop is about 500 ms, with a 30 ms crossfade | A loop is 0.5 to 5 s, with a 150 ms crossfade |
| Every stroke is high-passed at 0.7 of its fundamental | Only where hum is found. Elsewhere only rumble under 15 Hz goes, so a hammer's knock is kept |
| A release is lifted by at most 12 dB toward 14 dB under its attack | By at most 24 dB |
| A release from a directory of WAVs has a fixed trim | Such releases share one trim, with their median 5.5 dB under their attacks |
| Only a take's regions are brought to one peak | In format 6, the strokes of a folder of WAVs are too |

`docs/src/reference/takes.md` holds the current rules in full.

## Drawbacks

- Copying the recordings doubles their space on disk.
- A session has no record of its own, so an editor that drops the `npno` chunk takes that WAV out of
  the session.
- Reading names adds rules. A set named in a way drawbar half understands can be placed wrongly, and
  New's rows are where that shows.
- In format 6, building an existing folder of finished strokes again changes its level and the balance
  between its notes.

Known limits:

- Detect advances only while the session's tab is shown.
- Marks made from `l` names hold format 6 layer values, so a set prepared from them and then built as
  format 5 is refused. The same files built directly as format 5 build.
- New reads a single WAV named as a finished stroke as a raw take.
- A hit added by hand to a WAV named as a stroke can take a layer the build refuses, or one out of
  order, until it is renamed. The editor refuses mixing `l` and `v` on one note only within one WAV.
  Across WAVs, the build refuses it.
- In a one-note file, a key-up is missed where most of its fall lies in the last 50 ms. Hum is not
  heard in a file with less than a second of rest.
- The hum filters were heard on a Stage 4 (RFC-0276). Finding hum in a one-note file, which this RFC
  adds, has not been confirmed on an instrument.

## Rationale and alternatives

- **RFC-0351 as proposed.** Most of it is built here; Prior art says where this departs and why.
- **A project file.** RFC-0351's first draft had one. It has to follow every rename of its WAVs, and it
  repeats what they can state.
- **A session kept in the library's records.** It would not go with a folder copied outside drawbar,
  and `piano prep` could not make one.
- **The app's own storage.** A prototype kept its list of projects there. The list neither synced nor
  followed a folder that moved.
- **Calling it a project.** Nord Sample Editor projects already have that name in drawbar, and they are
  files.
- **Doing nothing** leaves sets of recordings to people who use the command line.

## Prior art

### RFC-0276: Build piano libraries from a recorded take

By mikesprad, merged as [#276](https://github.com/jmoo/drawbar/pull/276).

This takes from it the WAV as the record, with marks in standard chunks and settings in the `npno`
chunk; the detectors and the build rules; the take editor, which is the lower half of the session's
tab; the three shapes a take comes in; and `drawbar-cli piano prep`, which already placed a folder of
one-note files.

It departs in the rules listed under Changes to RFC-0276. The largest are that file names are read, and
that the unit the app works on is a set of WAVs and not only one.

### RFC-0351: A piano library from recordings

By mikesprad, proposed in [#351](https://github.com/jmoo/drawbar/pull/351) and not merged.

This takes from it the central choice, that the folder is the set and each WAV states its shape, with
no file for the set. It also takes Create's copies, the tab named after the folder, the overview over
the hit editor, the prompt when the tab closes, the planning of a set in `take::set`, the numbered
series, and the batches that keep a large set out of memory.

It departs here:

| RFC-0351 | This RFC | Why |
|---|---|---|
| **New ▸ Piano project…** beside an unchanged **New ▸ Piano library** | One entry; finished strokes are one of its readings | Two entries ask the user to know the difference before starting, and the old one still read a raw take as one stroke |
| Detect covers the whole set and asks before it replaces marks | Detect marks only WAVs with no hits; **Detect again** redoes one | A fix made by hand is never at risk |
| Detect leaves an unsaved edit in each WAV | Detect writes the files at once, as one change | Unsaved WAVs could fill memory, and one Undo takes it all back |
| A WAV that states no shape belongs to the folder it is in | It joins on **Add** | A stray file is not built by surprise |
| File names place a WAV by number, or as a finished stroke | They also place one-note sets by note name and by stroke name | Pitch misreads the ends of the keyboard |
| Linking a library back to its recordings is later work | The **Build** card lists both ways and has **Rebuild** | Fixing a mark after hearing it on the keyboard is the usual loop |
| "Project" | "Session" | The name was taken |

### Others

- RFC-0360 (Relations between files), which `built from` uses.
- New ▸ Sample Editor project, which also copies its WAVs into a new folder.
- Published sample sets, which name files by note, by number or by stroke.

## Unresolved questions

- Whether `l` and `v` layers of one note should be refused across a session's WAVs as they are edited,
  rather than when it is built.
- What layer a hit added to a WAV named as a stroke should take where the session's marks use the other
  form.

## Future possibilities

- Detect that goes on while another tab is shown.
- Recording a few notes of a session again, with the new WAVs taking the old ones' places.
