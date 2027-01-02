# Takes

How `drawbar-cli piano prep` reads a recorded take, and how `drawbar-cli piano build`
turns a take's regions into strokes. [Make a piano from a recording](../drawbar/recording.md) and
[Work with samples and pianos](../drawbar-cli/libraries.md#building-from-a-recorded-take)
say how to use them.

The reasons and thresholds are in two RFCs:
[Build piano libraries from a recorded take](https://github.com/jmoo/drawbar/blob/master/rfc/0276-piano-from-take.md)
and [Piano sessions](https://github.com/jmoo/drawbar/blob/master/rfc/0427-piano-sessions.md),
which amends it.

## File names

A WAV of one stroke is named like `060-b0-l00.wav`:

| Part | Meaning |
|---|---|
| `060` | MIDI root note. 60 is middle C. |
| `b0` | Bank: 0 for the attack, 1 for pedal resonance, 2 for release. |
| `l00` | Loudest layer. `l01` and up are softer. `v12` gives a layer value instead. |

## Finding the strokes

`prep` measures the take's noise floor with its mains hum taken out, finds every hit,
and names its note.

- **With no note list**, a hit is named by its own pitch. A pitch read an octave off the
  notes played either side of it is put back in line.
- **With `--notes`**, the whole take is matched to the list at once, in the list's order.
  Each hit plays the same note as the hit before it or a later one. The listing warns of
  a pitch that is off its note's, and of a listed note no hit was kept for.

By level, a note's hits within `--min-layer-gap` dB of a louder one are dropped, and the
rest are spread evenly in dB. With `--order played`, the first hits played are kept, the
first as the loudest.

A hit standing less than `--min-snr` dB over the floor is left out: leveled with the
others, its hiss would come up with it. Each kept hit becomes an attack, from its strike
to its key-up, and a release from the key-up. A key-off too quiet to stand clear of the
noise gets no release.

### Files that hold one note

Such a file holds its note for most of its length, so its floor is read on the quiet
after the note. A file with no such rest has no floor to read: it is never too quiet, and
is built as recorded. `prep` notes in each file that its floor is read this way.

Only the file's loudest hit counts. Because a note may ring on into the floor, a fall is a
key-up only where it is much steeper than the note's own decay and stays down. The
[RFC](https://github.com/jmoo/drawbar/blob/master/rfc/0427-piano-sessions.md#changes-to-rfc-0276)
has the limits.

## Sustain

| The note | Gets |
|---|---|
| Still sounds at its key-up | A loop |
| Dies into the floor before its key-up | A fade |
| Has no room for a loop | A fade before its key-up |
| Fills a one-note file with no rest, key-up or cut, ending within 4 seconds of its strike and at least 50 dB under its loudest | Neither: it plays whole, with no release |

A loop is half a second to 5 seconds, a whole number of the note's periods. It ends
within a quarter-second of the latest it may: 150 ms before the key-up, or where the note
sinks to 20 dB over the floor. Among those, `prep` takes the one whose end best matches
its start. The listing warns where the match is under 0.5.

A fade starts where the note came within 20 dB of the floor, or halfway along where it
never gets that close. The attack ends where the fade reaches silence. Where
`--max-seconds` cuts a note short, it loops or fades like any other.

## Regions

An attack is labeled `060-b0-v00`, a release `060-b2-v00`, and a fade `060-b0-v00-fade`,
where `v00` is the layer value. A build refuses:

- a region labeled any other way;
- a loop that crosses a region's end;
- a fade that does not end with its attack, or that names a release or a looped attack.

A take at another rate is resampled to 35,002 Hz at its own bit depth, and the regions are
placed on the resampled audio. Its other chunks are kept, and a `smpl` chunk keeps its
unity note and sampler data.

## Cleaning

- **Hum.** Where mains hum is found, each stroke loses everything under 0.7 times its
  root's fundamental, the action's knock included. A note below F4 also has its strongest
  hum lines notched where they lie clear of its partials. Where no hum is found, only
  rumble under 15 Hz goes, so a piano's hammer knock is kept.
- **Hiss.** As the note dies, a low-pass follows its top end down, so the hiss above it
  goes too. The strike keeps all its treble.

A take where neither is found is left as recorded.

## Shaping

Each attack fades in over 0.3 ms. Each release fades in over 5 ms and out over its last
40 ms.

A loop has the decay across it evened out, and its last 150 ms are crossfaded into the
audio before its start. The crossfade is shorter, down to 30 ms, where a loop starts close
to the strike.

A fade follows the note's own decay as it slows, down to 70 dB under its peak, and the
attack then loops on 100 ms of silence.

Each region is dithered to 16 bits, so the quietest part of a decay turns to a steady hiss
rather than distortion. Silence stays silent.

## Levels

A format 6 library plays each stroke at the level of its root's loudest layer, whatever the
stroke's own level, and each root at the level of its loudest layer's audio. So `build` brings each region to a peak of
-13 dBFS, measured on the audio it plays. A note recorded quieter plays as loud as the
others, and soft layers keep their detail above the 16-bit steps. A folder of one WAV per
stroke is brought to the same peak.

Releases keep a balance instead:

- **With an attack in the same WAV**, a release plays at its recorded level under that
  attack. It is lifted by at most 24 dB toward 14 dB under it, so a quiet key-off is not
  lost.
- **With none**, such as one in a WAV of its own, a release keeps its recorded level
  against the others like it. They share one trim, which puts their median 5.5 dB under
  their roots' loudest attacks.

A format 6 library also reaches all 88 keys where it can. The lowest root's strokes are
pitched down, and the highest's up, by at most 12 semitones.

A format 5 library plays each stroke's audio at its own level, so nothing is raised.

## Layers, trims and loops

A layer value is 0 for the hardest strike and grows for softer ones, the opposite way to
MIDI velocity. Names such as `l00` and `l01` are spread by the
build:

| Layers | `l` names in format 6 | Values `prep` writes |
|---|---|---|
| 2 | 0, 50 | 0, 40 |
| 3 | 0, 25, 50 | 0, 20, 70 |
| 4 | 0, 20, 40, 60 | 0, 22, 50, 85 |
| 5 | 0, 20, 40, 60, 80 | 0, 12, 30, 55, 85 |
| More | Evenly to 100 | Evenly to 100 |

In format 5, `l` names take a fifth of these values. A format 5 build takes a `v` name as
given, and refuses a value over 40.

| | Format 6 | Format 5 |
|---|---|---|
| Trims | Tenths of a decibel | Whole decibels |
| Boost | Up to about 10.8 dB, instrument gain included | None |
| Attack and resonance | Softer layers play a little louder, as the kind's own pianos have them | 3 dB more trim than the layer's value states |
| Release | Balanced as above | 12 dB more trim |

When a soft layer needs more boost than the instrument gives, the whole library is turned
down to fit. A release that needs more just plays quieter.

Audio after a loop's end is not used. The loop's last four samples are replaced by the four
just before its start, which a seamless loop already has. A looped stroke at any
rate but 35,002 Hz is retuned by under half a cent, so that its loop is a whole number of
frames once resampled. Each layer is retuned on its own.

### Which layer a key plays

In a library drawbar builds, each layer starts halfway between its value and the next
louder layer's, rounded up, and a key plays the softest layer its velocity reaches. This
is the highest velocity that reaches each layer value, measured on an Electro 5:

| KBD Touch / value | 0 | 10 | 20 | 30 | 40 | 50 | 60 | 70 | 80 | 90 | 100 |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 127 | 107 | 105 | 99 | 93 | 85 | 79 | 73 | 67 | 61 | 57 |
| 1 | 127 | 111 | 105 | 99 | 93 | 83 | 75 | 67 | 61 | 55 | 51 |
| 2 | 127 | 105 | 99 | 91 | 83 | 75 | 67 | 61 | 55 | 51 | 47 |
| 3 | 127 | 97 | 91 | 83 | 75 | 67 | 61 | 55 | 51 | 47 | 43 |

Three layers at 0, 25 and 50 start at 13 and 38. At KBD Touch 0 the loudest plays from
about velocity 107 up, the middle from about 95, and the softest below that. The full
scale is in
[`velocity.rs`](https://github.com/jmoo/drawbar/blob/master/crates/drawbar-format/src/formats/ne5/velocity.rs).

## Sessions

A folder is a session when at least one WAV directly in it states a shape (`shape=` in its
settings) and every WAV that states one states the same. Its WAVs are the ones that state
it. **New ▸ Piano from recordings…**, **Add** and `drawbar-cli piano prep` write the shape
and the category. **New** also writes whether held notes decay (`decays=`). A build refuses
a WAV that states a setting it does not know, and names it.

With one note per WAV, the first of these that fits the set places it:

1. **Stroke names.** Every WAV is named as an attack (`060-b0-l01`, `060-b0-v30`) or a
   key-off (`060-b2-l00`). Each is the note and layer its name states. A key-off is marked
   over the whole file, and `prep` leaves it out. A set whose names mix `l` and `v` on one
   note, or name one layer twice, is refused.
2. **Note names.** Every name ends in a note, before any take number such as `_4`, `_v2` or
   `_rr1`, as `Ivy-C3.wav` does. Layers come from level. The row says where the pitch reads
   another note.
3. **Pitch and level.** Where the names number the notes in order, a pitch that strays from
   the series is put back on it.

Two files of one note close in level are both kept where they are named as one series, such
as `_rr1` and `_rr2`. Otherwise `prep` leaves the quieter out. Once a WAV has hits, its
notes come from them and not from its name.

**Detect** marks only the WAVs with no hits. Each becomes another layer of its note, with a
value between its louder and softer neighbors. Where no value is free, every layer of that
note takes a new one in loudness order, which changes the marked WAVs' labels and not their
marks. **Detect again** runs on the selected WAV alone, and clears its hits where it finds
none.

**Detect** and **Add** write every changed WAV as one change, which one **Undo** takes back.
Where one of those WAVs holds unsaved edits or changed on disk, nothing is written, and the
WAVs are named.

A build reads the WAVs one at a time and keeps only the coded strokes between them.
