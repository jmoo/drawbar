# Work with an instrument

[Back up the instrument](../drawbar/instrument.md#safety) before you write to it. Close
Nord Sound Manager to release the USB connection. On Linux, check the
[USB permission rule](../getting-started/install.md#connecting-on-linux).

## Read a program onto your computer

```sh
drawbar-cli device status
drawbar-cli program list
drawbar-cli program get 7:4 -o patch.ne5p
```

`status` shows what the instrument holds. `device info` identifies it, and
`device geometry` lists its banks and slot counts.

## Before anything changes

```sh
drawbar-cli program put louder.ne5p 7:4
```

Read the destination and what it holds now. Press Enter to cancel or type `y` to
continue. The slot takes its name from the file.

`drawbar-cli` keeps a program or set list name to 16 letters, numbers, spaces and
hyphens: `J.Bach` becomes `J-Bach`.

## Organize slots

| Task | Example | Effect |
|---|---|---|
| Load a program | `drawbar-cli program select 2:12` | Selects it on the panel. |
| Move a program | `drawbar-cli program move 8:13 7:16` | Swaps the two slots. |
| Copy to a second slot | `drawbar-cli program duplicate 7:2 7:3` | Replaces what the destination holds. |
| Rename a program | `drawbar-cli program rename 6:13 "Warm Pad"` | Changes its name on the instrument. |
| Delete programs | `drawbar-cli program delete 7:50 7:49` | Removes the sounds from those slots. |

Use `get` and `put` with `sample`, `piano` or `setlist` to transfer those sounds.

## What a write does

Before replacing a program, song, piano or sample, `drawbar-cli` saves the old sound in
the working directory, or the folder `--rescue-dir` or `DRAWBAR_RESCUE_DIR` names. If the
write fails and cannot be undone, the file `drawbar-rescued-…` there holds it. Send it back with `put`.
Live slots and settings are written with no copy kept. [How a slot is replaced](../reference/usb-protocol.md#writing-over-a-slot).

If a command says the instrument answered out of step after an interruption, run
`drawbar-cli device recover` and try again.
