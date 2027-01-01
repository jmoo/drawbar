# What is supported

drawbar has been run on an Electro 5, an Electro 7 and a Stage 4.

## Files

| What you have | What you can do |
|---|---|
| Electro 5 programs, live slots, songs and settings | View, edit and transfer. Tested on an Electro 5. |
| Electro 7 programs, live slots and settings | View and edit; programs have been sent to an Electro 7. Sending a live slot fails. |
| Stage 4 programs, live slots and presets | View and edit. Untested. |
| Stage 2 and 3 programs and live slots, and Stage 3 presets | View and edit. Untested. |
| Sample instruments (`.nsmp`, `.nsmp3`, `.nsmp4`) | Edit, transfer and build. Built v3 and v4 files are untested. |
| Piano libraries (`.npno`) | Trim, edit and build from WAVs. Built and trimmed pianos have been played on an Electro 5. |
| Electro 5 bundles (`.ne5pbundle`, `.ne5tbundle`) | Import and export. |
| Other recognized Nord files | Keep and copy. |

## USB

| Instrument | Confirmed on hardware |
|---|---|
| Electro 5 | Reading and writing, from macOS, Linux and the browser. Moving, deleting, renaming, duplicating and selecting slots, from macOS. |
| Electro 7 | Reading and writing programs, and sending settings and small pianos, from Windows. |
| Stage 4 | Connecting and listing storage, from Windows. No file has been read or written. |
| Other models | Untested. |

## Sample generations

An instrument plays one generation of sample, and drawbar sends it no other.

| Generation | Instruments |
|---|---|
| v2 (`.nsmp`) | Electro 3, 4 and 5, Piano 2 and 3, Stage 2, Wave |
| v3 (`.nsmp3`) | Electro 6, Piano 4, Stage 3, Wave 2 |
| v4 (`.nsmp4`) | Electro 7, Piano 5, Stage 4 |

Nord Sound Manager converts older samples for newer instruments.

## The library in the browser

| Browser | USB | Folder on disk |
|---|---|---|
| Chrome or Edge | Yes | Yes |
| Brave | Yes | With `brave://flags/#file-system-access-api` enabled |
| Firefox | No | No |
| Safari | No | No |

Safari can clear the library after seven days of use without a visit, unless
drawbar.app is on the Home Screen. Other browsers may clear it when space is low.
[Keep a copy](../drawbar/folders.md#keeping-a-copy-in-the-browser).
