# drawbar-cli

**Your instrument from the terminal.** `drawbar-cli` inspects, edits and moves the sounds in
Nord files and on a connected instrument, with output you can pipe and commands
you can script.

```sh
drawbar-cli inspect patch.ne5p                    # what is in a file
drawbar-cli program get 7:4 -o patch.ne5p         # copy bank 7, slot 4 off the instrument
drawbar-cli program edit patch.ne5p --set center_panel.gain=96 -o louder.ne5p
drawbar-cli program put louder.ne5p 7:4 --yes     # and send it back
drawbar-cli piano build strokes/ --name Marimba -o marimba.npno   # a piano library from WAVs
drawbar-cli bundle get setlist 1:2 -o b3.ne5tbundle   # a song with everything it plays
```

Anything that changes the instrument says what it is about to replace and asks
first. `--yes` answers in advance, for scripts. Data goes to stdout and everything
else to stderr.

```sh
cargo install drawbar-cli
nix run github:jmoo/drawbar#drawbar-cli -- --help
```

Or download `drawbar-cli` for [Windows](https://drawbar.app/download/drawbar-cli-windows) or
Linux ([x86-64](https://drawbar.app/download/drawbar-cli-linux-x86_64),
[ARM64](https://drawbar.app/download/drawbar-cli-linux-aarch64)).

The [guide](../../docs/src/drawbar-cli/overview.md) covers every command, and
[What is supported](../../docs/src/getting-started/support.md) says what has been
tested on an instrument. This is alpha software: back up first.
[Building from source](../../docs/src/reference/building.md) covers a checkout.

## Disclaimer

Not affiliated with, authorized, or endorsed by Clavia DMI AB. "Nord", "Clavia",
and "Electro" are trademarks of Clavia DMI AB, used here only to identify the
hardware these formats come from.
