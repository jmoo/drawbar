# Work with an instrument

Make a full backup with Nord Sound Manager before writing to the keyboard.
Close Sound Manager to release the USB connection. On Linux, check the
[USB permission rule](../getting-started/install.md#connecting-on-linux).
[See which instruments have been tested](../getting-started/support.md#usb).

## Read a program onto your computer

```sh
drawbar-cli device status
drawbar-cli program list
drawbar-cli program get 7:4 -o patch.ne5p
```

`status` shows what the instrument holds. `--json` prints it as a JSON array
with one object per class, for scripts.
Choose an occupied address from `list` in place of `7:4`. Without `-o`,
`get` prints a summary. With it, you have a file you can [inspect](files.md)
or [edit](editing.md) independently of the keyboard.

Use `drawbar-cli device info` to identify the attached instrument, or `drawbar-cli device
geometry` for its banks and slot counts. To see what's currently selected on
the panel, run `drawbar-cli program focus`.

## Before anything changes

For example, to send an edited file back to bank 7, slot 4:

```sh
drawbar-cli program put louder.ne5p 7:4
```

Read the destination and the name of the current occupant when prompted. Press
Enter to cancel or type `y` to continue. The slot takes its new name from the
file. A recovery copy with a name in parentheses, such as
`drawbar-rescued-7-50 (Grand).ne5p`, gives the slot that name. Use `--yes` to
answer in advance when scripting a write.

A program or set list slot takes a name of up to 16 letters, numbers, spaces and
hyphens. `put` and `rename` swap anything else for a hyphen or leave it out, and
say so: `J.Bach` becomes `J-Bach`.

`rename` stops at a slot listed as empty. If a program vanished from the slot
after it was given a name with a symbol in it, `rename --hidden` can
[bring it back](../drawbar/recovery.md#a-program-is-hidden-in-its-slot). If the
slot really was empty, the keyboard makes an empty program there. The command
then says so and fails, and `drawbar-cli program delete` removes it.

## Organize slots

| Task | Example | Effect |
|---|---|---|
| Load a program | `drawbar-cli program select 2:12` | Selects it on the panel. |
| Move a program | `drawbar-cli program move 8:13 7:16` | Swaps the two slots. The command lists songs that follow the move. |
| Copy to a second slot | `drawbar-cli program duplicate 7:2 7:3` | Replaces the destination if occupied. |
| Rename a program | `drawbar-cli program rename 6:13 "Warm Pad"` | Changes the name shown on the keyboard. |
| Delete programs | `drawbar-cli program delete 7:50 7:49` | Removes the sounds from those slots. |

Use `get` and `put` with `sample`, `piano` or `setlist` to transfer those
sounds. For a song and all its dependencies, [read a bundle](files.md#bundles).
`live` provides `get`, `info`, `deps` and `edit`. For `settings`, use `get`,
`info` or `edit`.

## What a write does

`put` refuses a file of another kind, such as a piano given to `program put`,
and a sample of a
[generation the instrument does not play](../getting-started/support.md#sample-generations).
Nothing is sent or deleted.

Before replacing an occupied program, song, sample or piano, `drawbar-cli` checks the
input and saves the old sound to the working directory. To choose a different
recovery folder, use `--rescue-dir DIR` or set `DRAWBAR_RESCUE_DIR`. The folder
must allow hard links. If `drawbar-cli` can't save the recovery copy, it leaves the
slot alone.

If the write fails, `drawbar-cli` tries to restore the old sound. After a successful
write or restore, it removes the recovery file. If both fail, or the command
was interrupted, look for a file such as `drawbar-rescued-7-50 (Grand).ne5p`. Use
it with `drawbar-cli program put` to restore the sound to the intended slot. A
`.partial` file means the recovery copy was unfinished and the slot hadn't yet
been changed. You can delete it. Live slots and settings are written in place.

If the next command says the instrument answered out of step or refused the
request after an interrupted session, run `drawbar-cli device recover` and try again.
