# Make a sample instrument

A sample instrument spreads a few recordings across the keys. Each recording covers
a range of keys, its *zone*. The zone's *root key* is the note you recorded.

## Start with WAV files

1. Prepare one WAV per recorded note, mono or stereo, in **16-bit PCM at 44.1 kHz**.
2. Choose **New ▸ Sample Editor project (.nsmpproj)…** and select the WAVs. Name
   the project and set each root key.
3. Choose **Create**. drawbar makes a folder holding the project and copies of its
   WAVs; keep them together.
4. Open the project and shape the zones (see below).
5. Choose **Build → .nsmp** at the top. The build is v2:
   [check that your instrument plays it](../getting-started/support.md#sample-generations).
6. [Send the instrument](sending.md#sync), and play the keys on either side of each
   zone boundary.

Keep the project for future changes. It also opens in Nord Sample Editor.

| To change | Do this in the project |
|---|---|
| Which keys a zone covers | Drag a zone edge on the **Key map**. |
| Root, trim, loop or crossfade | Open the zone's row in **Source strokes**. |
| The WAV a zone plays | Change its **Source file** in the same row. |

## Open an existing project

Use **File ▸ Open folder…** on the folder that holds the project and its WAVs. If
the WAVs live beside the project folder, open their common parent.

If the build button says WAVs are missing, hover over it to see which. Correct the
**Source file** path in each affected zone.

## Edit a finished sample instrument

You can change a `.nsmp`, `.nsmp3` or `.nsmp4` file without the original WAVs. To
keep the original, right-click it and choose **Duplicate**, then open the copy.

- **Move a boundary.** Drag the edge of a band above the keys. A hatched range is
  silent.
- **Work on one recording.** Open its zone row for the root, top note and level.
- **Balance keys.** In a v2 instrument, **Per key** sets level and tuning. Drag
  across a lane, or use its table for one key.

Choose **Save** to keep the changes, or **Export…** for a copy.
