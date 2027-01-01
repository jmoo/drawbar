# Files and edits

`drawbar-cli` inspects files, makes the same edit across several patches, and copies
sounds to and from an instrument. [Install drawbar-cli](../getting-started/install.md#the-drawbar-cli-command)
first. Add `--help` to any command for its options.

## Try it without an instrument

```sh
drawbar-cli program edit --set center_panel.gain=64 -o practice.ne5p
drawbar-cli inspect practice.ne5p
drawbar-cli verify practice.ne5p
```

The first command makes a new program. `inspect` describes it, and `verify` checks that
it reads and writes back unchanged.

## Slots

A slot address is `BANK:SLOT`, as on the panel: `drawbar-cli program get 7:4` reads bank
7, slot 4.

## Output

Results go to standard output, and warnings and questions to standard error. At a
question, Enter cancels. In a script, `--yes` answers in advance. `--color=always` and
`--color=never` control color.

## Edit a file

```sh
drawbar-cli edit practice.ne5p --fields
drawbar-cli edit practice.ne5p --set center_panel.gain=96 --dry-run
drawbar-cli edit practice.ne5p --set center_panel.gain=96 -o louder.ne5p
```

`--fields` lists the names and values the file accepts; add `--json` for a script.
`--dry-run` shows what would change. Without `-o`, the edit replaces the file after
asking. Repeat `--set` to change several fields.

`edit` also takes songs, sample instruments and Sample Editor projects:

```sh
drawbar-cli setlist edit song.ne5t --set slot1=2:5 --set slot4=8:50 -o revised.ne5t
drawbar-cli edit pad.nsmp --set zone1.top_note=C4 -o lower-pad.nsmp
```

Note names use C4 for middle C. Pianos have
[commands of their own](libraries.md#pianos).

## Edit an instrument slot

```sh
drawbar-cli live edit 1:2 --set center_panel.gain=96 --dry-run
drawbar-cli settings edit 1:1 --set fine_tune=0 --dry-run
```

Remove `--dry-run` to write the change. Store unsaved panel changes before you write
settings: the write reloads the selected program.

## Find the piano or sample a program needs

```sh
drawbar-cli program deps 7:4
```

Given a slot, `deps` names them. Given a file, it prints only their IDs.

## Bundles

```sh
drawbar-cli bundle get program 7:4 7:5 -o gig.ne5pbundle
drawbar-cli bundle get setlist 1:2 -o set.ne5tbundle
drawbar-cli bundle unpack gig.ne5pbundle -o gig
drawbar-cli bundle pack gig -o revised.ne5pbundle
```

`get` reads programs or songs with the sounds they play. Read its warnings for a piano
or sample it couldn't find. Keep the `meta.xml` file that `unpack` writes if you will
pack the folder again.
