# Your instrument

Connect a Nord over USB to see its sounds beside the files on your computer.

## Safety

Make a full backup in Nord Sound Manager before you change anything on the
instrument. [See what has been tested](../getting-started/support.md#usb).

## Connecting

1. Close Nord Sound Manager so it releases the USB connection.
2. Turn the instrument on and connect it to the computer by USB.
3. Choose **Connect instrument…** at the top of drawbar. In a browser, select your
   instrument in the device picker.
4. Look for your instrument's name on the left, below **This computer**.

If it doesn't appear, check [browser USB support](../getting-started/support.md#the-library-in-the-browser)
or [USB permissions on Linux](../getting-started/install.md#connecting-on-linux).

## Folders and slots

The instrument has a folder for each kind of sound it holds, such as **Programs**.
Expand a folder and a bank to see its slots. **7:4** means bank 7, slot 4, as on
the panel.

To read a folder again, right-click it and choose **Read this folder again**. A
folder drawbar doesn't recognize is read-only.

## Work with a slot

Right-click a slot for its actions.

| Action | What it does | Changes the instrument |
|---|---|---|
| **Open**, or double-click | Opens the slot's own copy for editing | At once, when you save |
| **Copy to this computer** | [Copies the sound](sending.md#copy-a-sound-to-this-computer) into your library | No |
| **Load on instrument** | Selects the slot on the panel | No |
| **Rename**, **Duplicate** | Renames the slot, or copies it to the first empty slot | At once |
| **Delete…** | Removes the sound after you confirm. There is no undo. | At once |
| Drag onto another slot in the same folder | Swaps the two slots | At once |

A sound you drag from **This computer** onto a slot waits until you
[sync](sending.md#sync).

drawbar keeps a program or song name to 16 letters, numbers, spaces and hyphens. The
instrument keeps one piano or sample of each name.

Live slots and settings are written with no recovery copy. For other sounds, if a write
fails and the old sound can't be put back,
[recover it](recovery.md#a-write-to-the-instrument-was-interrupted).
