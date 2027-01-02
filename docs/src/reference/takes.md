# Takes

How `drawbar-cli piano prep` reads a recorded take, and how `drawbar-cli piano build` turns a
take's regions into strokes. [Make a piano from a recording](../drawbar/recording.md)
and [Work with samples and pianos](../drawbar-cli/libraries.md#building-from-a-recorded-take)
say how to use them.

## Finding the strokes

`prep` measures the take's floor with its mains hum taken out. It finds every hit
and names its note. Given a note list, the whole take is matched to it at once, in
the list's order: each hit plays the same note as the hit before it or a later one,
and the notes are chosen so that the pitches fit them best overall. A pitch read an
octave off can still find its note, each octave counting as 2 semitones, and the
listing warns of it. It also warns of a hit whose pitch is off its note's, as one
played out of order is, and of a listed note no hit was kept for.

With no list, a hit is named by its own pitch, and a note read an octave off the notes
played either side of it is put back in line.

By level, a note's hits within `--min-layer-gap` dB of a louder one are dropped, and
the rest are spread evenly in dB. With `--order played`, the first hits played are
kept, the first the loudest.

A take's floor is the level a tenth of its 10 ms frames are under. A one-note file of
a folder holds its note for most of its length, so its floor is read on its rest
instead: of the half seconds after its loudest frame, the quietest by median whose
halves, read two frames together (a cycle of 50 Hz hum), lie within 1 dB of each
other, at least 10 dB under the loudest, mostly not
digital silence, and with nothing 6 dB quieter after it, so a fade, zero padding, a
slow decay or a plateau of the release is not taken for it. Nor is a half second that
still sounds the note: most of the note's first four harmonics peaking 6 dB over the
bands beside them, as a slow tail cut before it reaches the hiss does and hiss does
not. Only its loudest hit counts, and it starts with a hit where it is cut at the
strike, standing 15 dB over its rest where it has one. A file with no rest has no
floor to read: it is not held to the too-quiet limit, and the build finds no noise in
it and builds it as recorded. A file of noise alone is as level as a held note, so it
is taken for one. `prep` notes in each file it writes that its floor is read this
way, and the build reads its noise the same way before cleaning it.

A folder's hits are sorted by pitch before their notes are named, so a stretched
note has its neighbors to go by. Each keeps the octave its pitch was read in.

A hit standing less than the
[`--min-snr`](../drawbar-cli/libraries.md#building-from-a-recorded-take) limit over the
floor is left out: leveled with the others, its hiss would come up with it. Each kept
hit becomes an attack, from its strike to its key-up, and a release from the key-up.
A key-off that stands clear of neither the quiet before its hit nor the floor gets no
release. In a file holding one note, which may simply ring on into the floor, a fall
is a key-up only where it is twice as steep as the note's own decay, falls at least
20 dB in 0.2 s, or as steeply where the file ends sooner, starts 20 dB over the floor
and within 45 dB of the note's loudest, and stays down, coming within 20 dB of the floor
within 1.5 s. A beating note's dip, a high note dying into the floor, a piano's fast
first decay and a fade a sample set ends its notes with are not key-ups.

## Sustain

Each attack's sustain is found on the attack as the build cleans it. A note still
sounding at its key-up is looped. The loop is half a second to 5 seconds, a whole
number of the note's periods, ending within a quarter-second of the latest it may: 150
ms before the key-up, or where the note sinks to 20 dB over the floor. Of those, it is
the one whose end best matches its start, with the least jump in level at the join,
starting as late as it can, where the note has decayed and the join is heard least.
The listing warns where the match is under 0.5.

A note that dies into the floor before its key-up, and would finish fading before
it, gets a fade region instead. The fade starts where the note came within 20 dB of
the floor, and the attack ends where the fade reaches silence. A loop in the noise of
a dying note clicked, so a dying note is never looped. An attack with no room for a
loop, too short to hold one or sinking to 20 dB over the floor before one fits, fades
out before its key-up, from where it came within 20 dB of the floor, or from halfway
along where the note never gets that close.

A file holding one note that dies away to its end, with no rest after it and no
key-up, and ends at least 50 dB under its loudest within 4 seconds of its strike,
plays whole, as recorded: no loop, no fade and no release. A steel drum, marimba or
bell can die away within such a file, where a loop would start early and hold a
stretch whose tone is still changing. Where `--max-seconds` cuts such a note short,
it loops or fades like any other. A note damped at least 0.3 seconds after its
strike keeps its key-up and release where its file runs on a tenth of a second past
the damper, however short the file.

## Regions

An attack is labeled `060-b0-v00`, a release `060-b2-v00`, and a fade
`060-b0-v00-fade`, where `v00` is the layer value. A region labeled any other way,
or a loop that crosses a region's end, is refused. So is a fade that does not end
with its attack, or that names a release or a looped attack.

A take at another rate is resampled to 35,002 Hz at its own bit depth, and the
regions are placed on the resampled audio. Its other chunks are kept as they were,
and a `smpl` chunk keeps its unity note and sampler data.

## Cleaning

The take's mains hum is found and followed as its frequency wanders, and its hiss is
measured in its quietest stretch. Where hum is found, each stroke loses everything
under 0.7 times its root's fundamental, which takes the hum and the action's knock
with it. A note below F4 also has its strongest hum lines notched where they lie
clear of the note's own partials. Where no hum is found, what lies under the note,
such as a piano's hammer knock, is kept, less any rumble under 15 Hz. As the note dies, a low-pass
follows its top end down, so the hiss above it goes too, while the strike keeps all
its treble. Nothing is touched where the note stands over the hiss. A take where
neither hum nor hiss is found is left as recorded.

## Shaping

Each attack fades in over 0.3 ms, and each release over 5 ms, fading out over its
last 40 ms. A loop has the decay across it evened out, so its end meets its start,
and its last 150 ms are crossfaded into the audio before its start, reaching back no
further than 50 ms after the strike, but 30 ms at least where the audio before the
loop allows. A loop found by `prep` starts late enough for the
whole crossfade. A fade follows
the note's own decay as it slows, down to 70 dB under its peak, and the attack then
loops on 100 ms of silence.

Each region is dithered to 16 bits: rounded after adding a little noise, so the
quietest part of a decay turns to a steady hiss rather than distortion. Silence
stays silent.

## Levels

A format 6 library plays each stroke at the level of its root's loudest layer,
whatever the stroke's own level, and each root at the level of its loudest layer's
audio. So before rounding, `build` brings each region of a take to a peak of
-13 dBFS, measured on the audio it plays: up to its loop's end, where it loops. The
soft layers keep their detail above the 16-bit steps, and a note recorded quieter
plays as loud as the others. Releases with no attack of their
root and layer in the same WAV, such as releases in WAVs of their own, are the
exception: one gain brings the loudest of them to -13 dBFS and keeps the others at
their recorded balance with it. A folder of one WAV per stroke is brought to the same
peak, each WAV as a region is, so WAVs normalized near full scale play no louder than
a take. The library grows, because
louder audio takes more bits to code.

Such a library also reaches all 88 keys where it can. The lowest root's strokes are
pitched down, and the highest's up, by at most 12 semitones, to roots that reach A0
and C8.

A release from a take plays at its recorded level under its own attack, the region
of its root at its layer in the same WAV, both measured once cleaned. It is lifted by
at most 24 dB toward 14 dB under the attack, so a quiet key-off stays quiet without
being lost. A release with no such attack, such as one in a WAV of its own, or one
from a directory of WAVs, keeps its recorded level against the others like it. They
share one trim, which puts the median of them 5.5 dB under their roots' loudest
attacks. Each recorded release counts once, not again where it is pitched to a root
beyond the take.

A format 5 library plays each stroke's audio at its own level, so nothing is raised.

## Layers, trims and loops

A layer value is 0 for the hardest strike and grows for softer ones, the opposite
way to MIDI velocity. A name such as `v20` gives the value itself. In format 6,
layers named `l00`, `l01`, … are spread evenly from 0 to a softest value of 20 for
each layer below the loudest, kept between 50 and 100: two layers are 0 and 50,
three are 0, 25 and 50, and four are 0, 20, 40 and 60. In format 5 they take a fifth
of these values.

The layers `prep` makes are 0 and 40 for two, 0, 20 and 70 for three, 0, 22, 50 and
85 for four, 0, 12, 30, 55 and 85 for five, and evenly 0 to 100 for more. It writes
them as `v` names, for format 6. A format 5 build takes a `v` name as given too, and
refuses a value over 40.

A format 6 library trims in tenths of a decibel and can also boost a stroke, by up
to about 10.8 dB together with the instrument gain. A format 5 library trims in
whole decibels and cannot boost. Format 6 plays softer layers a little louder as
the kind's own pianos have them, up to 6 dB for a Wurlitzer. When
a soft layer needs more boost than the instrument gives at its gain, the whole
library is turned down to fit. A release that needs more just plays quieter.
A format 5 library trims each attack and resonance stroke 3 dB more than its
layer's value states, and each release stroke 12 dB.

Audio after a loop's end is not used, and the loop's last four samples are replaced
by the four just before its start, which a seamless loop already has. A loop is
exact in a WAV at 35,002 Hz. At any other rate its ends move to the nearest frame of
the resampled audio.

### Which layer a key plays

A velocity reaches a point on format 6's layer scale, where a format 5 value counts
five times. In a library drawbar builds, each layer starts halfway between its value
and the next louder layer's, rounded up, and a key plays the softest layer its
velocity reaches. Each row below gives, for one KBD Touch setting, the highest
velocity that reaches each point. [What is supported](../getting-started/support.md#piano-libraries) says
which instrument the velocities are for.

| KBD Touch / scale | 0 | 10 | 20 | 30 | 40 | 50 | 60 | 70 | 80 | 90 | 100 |
|---|---|---|---|---|---|---|---|---|---|---|---|
| 0 | 127 | 107 | 105 | 99 | 93 | 85 | 79 | 73 | 67 | 61 | 57 |
| 1 | 127 | 111 | 105 | 99 | 93 | 83 | 75 | 67 | 61 | 55 | 51 |
| 2 | 127 | 105 | 99 | 91 | 83 | 75 | 67 | 61 | 55 | 51 | 47 |
| 3 | 127 | 97 | 91 | 83 | 75 | 67 | 61 | 55 | 51 | 47 | 43 |

No velocity reaches past 200. Three layers at 0, 25 and 50 start at 13 and 38, so
at KBD Touch 0 the loudest plays velocities 107 to 127, the middle 95 to 106, and
the softest 1 to 94. The scale is not linear in velocity: the softest layer plays
most of the velocity range.

## Sessions

A folder is a session when at least one WAV directly in it states a shape
(`shape=` in its settings) and every WAV that states one states the same. Its
WAVs are the ones that state it. A setting or value written by a later version
counts as not stated, and is kept when the WAV is saved; **Add** replaces a shape
it does not know with the session's. A build refuses a WAV that states a cleaning,
decay, floor or shape it does not know, and names the WAV and the value. **New ▸ Piano from recordings…**, **Add** and
`drawbar-cli piano prep` write the shape, with the category and, for one note
per WAV, the one-note floor. **New** also writes whether held notes decay
(`decays=`). The session's tab and the Build sheet start **Sustained sound
(organ, pad)** selected where a WAV states `decays=off` and none states `on`. The tab
never writes it back. As a library opens, drawbar reads each WAV's headers and
settings, not its audio, to find the sessions.

File names are read by **New** and `drawbar-cli piano prep`, to propose each
WAV's note: where every name ends in a note name, before any take number such as
`_4`, `_v2` or `_rr1`, that note, the row flagged where the pitch reads another;
where the names number the notes in order, a pitch that strays from the
series is put back on it; and finished strokes are named as their stroke.

With one note per WAV, **New**, **Detect** and `prep` also read stroke names. A WAV named
as a key-off (`060-b2-v00`) is never a layer: **New** and **Detect** mark it as that
key-off over the whole file, and `prep` leaves it out. Where every WAV is named as
an attack (`060-b0-l01`, `060-b0-v30`) or a key-off, the names place the set,
not the levels: each WAV is the note and layer its name states, with its loops
and releases still found, and its layer value is the one a build gives that
name, `l` spread over the note's layers as in a format 6 library.
A set whose names mix `l` and `v` on one note, or name one layer twice,
is refused, as the build would refuse it. One WAV named otherwise and the levels
place the set. After that, notes come from the hits. The overview orders WAVs by
the lowest note they mark, then its loudest layer; WAVs marking none come last,
in folder order.

**Detect** plans every WAV of the session but marks only those with no hits.
Marked WAVs keep their hits; an unmarked WAV becomes another layer of their
notes, placed by its level, or by its name as above. With one note per WAV a
marked WAV counts as the note it marks; with one WAV per layer each WAV's level is
measured first. A new layer takes a value between its louder and softer
neighbors, or 0 where it is the note's loudest. Where no value is free, every
layer of that note takes a new one in loudness order, which changes only the
marked WAVs' labels. Where a note's marked layers are named by index, its new
layers are too, in loudness order. A new layer's key-off is named as its attack,
unless the note's marked key-offs use the other form; then it takes theirs, in
loudness order among them. Finished strokes are marked as their names say.
**Detect again** runs on the selected WAV alone, and clears its hits where it
finds none.

**Detect** and **Add** write each changed WAV's marks and settings into its file
at once, rewriting the chunks around its audio, as one change that one **Undo**
takes back. Where one of those WAVs holds unsaved edits, is being saved or moved,
or changed on disk, nothing is written, and the WAVs are named under the
session's buttons. Where the library stops answering before the write is done,
its WAVs are named as possibly not written, and read again.

A build reads each WAV three times, one at a time: its marks, which are checked
for strokes two WAVs share before anything else is read; its strokes measured,
which sets every stroke's layer value, gain and release balance; and its strokes
cut and coded. It keeps only the coded strokes between WAVs.
