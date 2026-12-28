# Takes

How `drawbar-cli piano prep` reads a recorded take, and how `drawbar-cli piano build` turns a
take's regions into strokes. [Make a piano from a recording](../drawbar/recording.md)
and [Work with samples and pianos](../drawbar-cli/libraries.md#building-from-a-recorded-take)
say how to use them.

## Finding the strokes

`prep` measures the take's floor with its mains hum taken out. It finds every hit
and names its note. Given a note list, a hit goes to the next note in the list whose
pitch is nearest. With none, a hit is named by its own pitch, and a note read an
octave off the notes played either side of it is put back in line. By level, a
note's hits within `--min-layer-gap` dB of a louder one are dropped, and the rest are
spread evenly in dB. With `--order played`, the first hits played are kept, the
first the loudest.

A take's floor is the level a tenth of its 10 ms frames are under. A one-note file of
a folder holds its note for most of its length, so its floor is read on its rest
instead: of the half seconds after its loudest frame, the quietest by median whose
halves lie within 1 dB of each other, at least 10 dB under the loudest, mostly not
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
is a key-up only where it is twice as steep as the note's own decay, starts 20 dB over
the floor, and stays down: a beating note's dip and a high note dying into the floor
are not.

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
measured in its quietest stretch. Each stroke then loses everything under 0.7 times
its root's fundamental, which takes the hum and the action's knock with it. A note
below F4 also has its strongest hum lines notched where they lie clear of the note's
own partials. As the note dies, a low-pass follows its top end down, so the hiss
above it goes too, while the strike keeps all its treble. Nothing is touched where
the note stands over the hiss.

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
-13 dBFS. The soft layers keep their detail above the 16-bit steps, and
a note recorded quieter plays as loud as the others. Releases with no attack of their
root and layer in the same WAV, such as releases in WAVs of their own, are the
exception: one gain brings the loudest of them to -13 dBFS and keeps the others at
their recorded balance with it. The library grows, because
louder audio takes more bits to code.

Such a library also reaches all 88 keys where it can. The lowest root's strokes are
pitched down, and the highest's up, by at most 12 semitones, to roots that reach A0
and C8.

A release from a take plays at its recorded level under its own attack, the region
of its root at its layer in the same WAV, both measured once cleaned. It is lifted by
at most 12 dB toward 14 dB under the attack, so a quiet key-off stays quiet without
being lost. A release with no such attack, such as one in a WAV of its own, or one
from a directory of WAVs, keeps its recorded level against the others like it. They
share one trim, which puts the median of them 10.5 dB under their roots' loudest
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

The layers `prep` sorts hits into by level are 0 and 40 for two, 0, 20 and 70 for
three, 0, 22, 50 and 85 for four, 0, 12, 30, 55 and 85 for five, and evenly 0 to 100
for more. It writes them as `v` names, for format 6. A format 5 build takes a `v` name
as given too, and refuses a value over 40.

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
