# 🎚️ drawbar

**Read, edit and move the sounds on your Nord keyboard.** In your browser, from
your terminal, or from your own code.

[**Open drawbar**](https://drawbar.app/) · [User guide](docs/src/introduction.md) · [What is supported](docs/src/getting-started/support.md)

![drawbar's whole window with an instrument attached. On the left, This computer holds the Demo sounds folder and three programs with Sunday Organ selected, and the instrument's Pianos folder is open below it. In the center, the program Sunday Organ is open on Keyboard & split and Organ, with the split on at C3, the lower part playing piano and the B3 drawbars of Preset 1 at 88 8600 035. On the right, the inspector shows Selection, Tags, Plays and Room.](docs/src/assets/screenshot-light.png#gh-light-mode-only)
![drawbar's whole window with an instrument attached. On the left, This computer holds the Demo sounds folder and three programs with Sunday Organ selected, and the instrument's Pianos folder is open below it. In the center, the program Sunday Organ is open on Keyboard & split and Organ, with the split on at C3, the lower part playing piano and the B3 drawbars of Preset 1 at 88 8600 035. On the right, the inspector shows Selection, Tags, Plays and Room.](docs/src/assets/screenshot.png#gh-dark-mode-only)

> ⚠️ **Alpha.** Back up your instrument and your files first.
> [What is supported](docs/src/getting-started/support.md) lists what has been
> tested on hardware.

## What's here

| | | |
|---|---|---|
| 🎚️ | [drawbar](crates/drawbar/README.md) | Browse the sounds on your computer and your instrument side by side, edit them, and send them back. Browser or desktop. |
| 🛠️ | [drawbar-cli](crates/drawbar-cli/README.md) | `drawbar-cli`, the same from a terminal. |
| 🎹 | [drawbar-format](crates/drawbar-format/README.md) | Library for reading and writing Nord files, byte for byte. |
| 🔌 | [drawbar-usb](crates/drawbar-usb/README.md) | Library for talking to a Nord over USB. |
| 📚 | [toshokan](crates/toshokan/README.md) | Library for keeping tags and history beside a folder of real files, in Dropbox, iCloud or any synced folder. |
| 🧬 | [drawbar-bits-derive](crates/drawbar-bits-derive/README.md) | The macro behind drawbar-format's layouts. |

## Try it

Open [drawbar.app](https://drawbar.app/) in Chrome, Edge, Safari, Firefox, or Brave.
Or, with [Nix](https://nixos.org/download/):

```sh
nix run github:jmoo/drawbar#drawbar              # the desktop app
nix run github:jmoo/drawbar#drawbar-cli -- --help   # the drawbar-cli command
```

Download drawbar for [Windows](https://drawbar.app/download/windows),
[macOS](https://drawbar.app/download/macos) or
[Linux](https://drawbar.app/download/linux), and `drawbar-cli` for
[Windows](https://drawbar.app/download/drawbar-cli-windows) or Linux
([x86-64](https://drawbar.app/download/drawbar-cli-linux-x86_64),
[ARM64](https://drawbar.app/download/drawbar-cli-linux-aarch64)).

The [user guide](docs/src/introduction.md) covers both. Developers will find the
file formats, the USB protocol and
[how to build from source](docs/src/reference/building.md) in its Reference
section, and the house rules in [CONTRIBUTING.md](CONTRIBUTING.md).

## Community

Other projects that work with Nord files and instruments, including the ones
drawbar's Stage support builds on, are listed under
[Community](docs/src/community.md).

## Disclaimer

Not affiliated with, authorized, or endorsed by Clavia DMI AB
(https://www.nordkeyboards.com). "Nord", "Clavia", and "Electro" are trademarks
of Clavia DMI AB, used here only to identify the hardware these formats come
from. Committed fixtures are self-generated files and protocol captures.
Proprietary sound libraries and firmware are not distributed here.
