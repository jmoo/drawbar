# What is supported

The Nord Electro 5 is the instrument used to develop and test drawbar.
You can also edit files from several Stage models on your computer. Use the
tables below to check your file, your USB connection and your browser separately.

## Files

| What you have | What you can do |
|---|---|
| Electro 5 programs, live slots, songs and settings | View, edit and transfer. Tested on the Electro 5. |
| Stage 2, 3 and 4 programs and live slots, and Stage 3 and 4 presets | View and edit. Support comes from documentation and specimen files. These edits have yet to be tested on the instruments. |
| Electro 7 programs, live slots and settings | View and edit in the app, where programs and live slots are laid out like the panel, or with `drawbar-cli inspect` and `drawbar-cli edit`. Start a new one from **New** in the app; a new program has every section off and almost every control at zero, with the pitch stick on and bending two semitones, and new settings are nearly all at zero. New live slots are not offered while the instrument refuses them. Where the program shares its delay, compressor or reverb amount between the sections, changing one section's changes all three, as on the instrument. The piano and sample a program plays, and the version a file states, are shown but cannot be changed. Most controls were placed by measuring one Electro 7 at OS 1.14; the rest come from specimen files. Most values show as stored numbers, and most selectors' positions have no names yet. Programs, new ones included, have been edited and sent to an Electro 7. Sending a live slot fails for now, and new settings are untested on the instrument. |
| Sample instruments (`.nsmp`, `.nsmp3`, `.nsmp4`) | Edit zones and transfer. The app builds v2 files from WAVs or Sample Editor projects. V2 playback has been tested. Files encoded as v3 or v4 have not been played on an instrument. |
| Piano libraries (`.npno`) | Trim, rename, tune, map keys and build from WAVs, including loops. The CLI can also split libraries. [Hardware playback results](#piano-libraries) |
| Electro 5 program and song bundles (`.ne5pbundle`, `.ne5tbundle`) | Import and export uncompressed bundles in the form Nord Sound Manager writes. Sound Manager opens drawbar's bundles and sends them to the instrument. Bundles from the instrument match those made by drawbar-cli. Sending a drawbar-built piano or sample *inside* a bundle remains untested. |
| Other recognized Nord files | Keep and copy the original file byte for byte. Editing depends on the format. |

WAV recordings, Sample Editor projects and text notes can live alongside your
sounds. Build a project into a sample instrument before sending it to a slot.
Notes stay on the computer.

## USB

| Instrument | Confirmed on hardware |
|---|---|
| Electro 5 | Reading and writing programs, set lists, live slots, settings, samples and pianos from macOS, Linux and the browser. Moving, deleting, renaming, duplicating and selecting slots from macOS. The [write safeguards](../drawbar/instrument.md#safety) have also been tested here. |
| Electro 7 | Reading and writing programs, and sending settings and small pianos, from Windows. Writing a live slot fails. |
| Stage 4 | Connected and listed storage from Windows. File reads and writes on this model remain untested. |
| Other models | No USB connection has been tested. |

Windows builds pass the protocol tests and have written to an Electro 7.
Writing to a model other than the Electro 5 follows what the Electro 5 does and
is mostly untried, so the app and the CLI warn before such a write. They do not
warn for programs, settings and pianos sent to an Electro 7.

Another model's folders show what it keeps in them: the Stage 4's organ, piano
and synth presets get folders of their own. A storage folder drawbar doesn't
recognize, such as the Stage 4's piano pedal sounds, appears under the
instrument's own name and is read-only.

## Sample generations

An instrument plays one generation of sample instrument. drawbar and
`drawbar-cli` send it no other.

| Generation | Instruments |
|---|---|
| v2 (`.nsmp`) | Electro 3, 4 and 5, Piano 2 and 3, Stage 2, Wave |
| v3 (`.nsmp3`) | Electro 6, Piano 4, Stage 3, Wave 2 |
| v4 (`.nsmp4`) | Electro 7, Piano 5, Stage 4 |

The table follows Nord's compatibility lists. Nord does not list the Electro 7,
which is treated as the Stage 4 is. Only the Electro 5 has been tested. A Grand,
Grand 2 or Piano 6 is not checked. Nord Sound Manager converts an older sample
for a newer instrument.

## The library in the browser

All of these recent desktop browsers can open files and keep a library for
drawbar.app. Choose a browser by what else you want to connect.

| Browser | Nord over USB | Folder on disk |
|---|---|---|
| Chrome or Edge | Yes | Yes |
| Brave | Yes | With setting enabled |
| Firefox | No | No |
| Safari | No | No |

To open a folder in Brave, enable `brave://flags/#file-system-access-api`.
Outside Chrome, moving a file in that folder copies it, which takes longer for
a large one.

In Safari, seven days of Safari use without a visit to drawbar.app can clear
the site's library, unless drawbar.app is added to the Home Screen. The Home
Screen app has storage of its own. Other browsers may clear site data when space is low unless they have
granted persistent storage. [Back up the library or move it to another browser](../drawbar/backup.md#keeping-a-copy-in-the-browser).

## Piano libraries

On an Electro 5 running OS 2.04, both 5.x and 6.x piano libraries play. Trimmed
and newly built libraries have played in mono and stereo across their covered
keys.

- **Touch.** The displayed velocity ranges are for the Electro 5. A newly built
  6.x library switched layers within two velocity steps of the predicted
  values. Layer levels followed their trims.
- **Sustain.** Mono and stereo WAV loops sustained at their original and
  transposed pitches on the Electro 5. Held notes and loops faded at the rates
  set by the library kind and loop fade. Hand-built loops of the same layout
  also sustained on a Stage 4. Loops found and crossfaded as drawbar does now
  have not been played on hardware.
- **Release.** At key-up, a built grand's lowest notes fell 40 dB in 321 ms, middle
  C in 181 ms and C6 in 114 ms, the same in every take. Judging by those times,
  the fade most kinds are built with takes about 40 ms, an electric piano's about
  a tenth of a second, and a release's about a second. Uprights and Wurlitzers are
  built with the fades their kind's vendor libraries hold, longest in the bass,
  and grands with slower ones than a vendor grand's. Release playback followed
  the note's level at key-up, about 35 dB below it in the 6.x test. Releases in
  WAVs of their own kept their recorded balance, and played about 3.4 dB further
  under their attacks than their trims set.

Some values were chosen by ear rather than measured. On an Electro 7: how slowly a
built electric piano or grand fades at key-up, and how far releases with no attack
in the same WAV sit under their attacks. On sample sets, not on hardware: where a
file holding one note is cut at its key-up, how long a loop is and where it is
placed, its crossfade, and how near the floor it may end.

Renamed or retuned pianos, remapped keys and narrowed key ranges have yet to
be played on hardware. [Trim or build a piano](../drawbar/pianos.md).

## What "tested" means

File tests check whether reading and writing preserves the original bytes.
Listening tests answer a different question: how the keyboard actually plays
those bytes. The hardware results above describe what has been tried.
[How the project tests files and instruments](../reference/testing.md).
