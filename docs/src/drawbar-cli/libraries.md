# Work with samples and pianos

## Samples

For one recording of middle C:

```sh
drawbar-cli sample encode c4.wav --root-key C4 -o marimba.nsmp
```

For several, make a Sample Editor project and build it:

```sh
drawbar-cli sample project new --zone c3.wav=C3 --zone c4.wav=C4 --name Marimba -o marimba.nsmpproj
drawbar-cli sample build marimba.nsmpproj -o marimba.nsmp
```

Use 16-bit PCM WAVs at 44.1 kHz. Both commands write v2; for
[another generation](../getting-started/support.md#sample-generations), add
`--generation 3` or `--generation 4`, and `--unverified`.

## Pianos

```sh
drawbar-cli piano inspect grand.npno --keys
drawbar-cli piano trim grand.npno --drop-bank release --layers 3 -o small.npno
drawbar-cli piano split grand.npno --at C4 -o halves/
drawbar-cli piano edit grand.npno --name "My Grand" --tune C4=-2c -o tuned.npno
```

`inspect` lists the recordings a library holds, and any silent keys. `trim` makes it
smaller, and `edit` renames, retunes or remaps it.

## Building a piano library

Put your 16-bit WAVs in one folder, one per stroke, with names like `060-b0-l00.wav`:

| Part | Meaning |
|---|---|
| `060` | MIDI root note. 60 is middle C. |
| `b0` | 0 for the attack, 1 for pedal resonance, 2 for release. |
| `l00` | Loudest layer. Use `l01`, `l02` and so on for softer strikes. |

```sh
drawbar-cli piano build strokes/ --kind mallet --name Marimba -o marimba.npno
```

Use `--format 5` for an instrument that needs the older format. A loop marked in an
attack WAV repeats while its key is held. For pads and organs, use
`--kind hybrid --no-decay`.

## Building from a recorded take

[Record a take](../drawbar/recording.md#record-and-find-the-notes), or
<a href="../assets/tine-take.wav" download>download the practice WAV</a>.

```sh
drawbar-cli piano prep take.wav -o regions.wav
drawbar-cli piano build regions.wav --kind wurlitzer --name Wurli -o wurli.npno
```

`prep` marks the notes in a copy. You can
[check its marks in drawbar](../drawbar/recording.md#check-a-hit-by-ear) before building.

| If the listing shows… | Try |
|---|---|
| A pitch assigned to the wrong note | List the notes you played, in order: `--notes B1,D2,F#2,A2`. |
| Too many nearly identical layers | Limit them with `--layers`, or raise `--min-layer-gap`. |
| A good quiet hit was skipped | Lower `--min-snr` to keep quieter hits. |
| A stray hit or an overlong release | Use `--skip` with the hit's number, or set `--release-seconds`. |

**One take per layer.** Give the takes loudest first.

```sh
drawbar-cli piano prep loud.wav medium.wav soft.wav -o regions/
```

**One take per range.** Record each range of keys at every level, and add `--ranges`.

```sh
drawbar-cli piano prep low.wav middle.wav high.wav --ranges -o regions/
```

**A folder of one-note recordings.** `prep` prints how it read each file and the build
command. [How names are read](../reference/takes.md#sessions).

```sh
drawbar-cli piano prep "Upright Piano/" -o regions/
```
