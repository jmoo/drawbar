# Trim or build a piano

A piano library (`.npno`) can hold soft and loud strikes of each note, the sound of the
pedal, and the release when you let go.

## Trim to fit

1. Connect the instrument so drawbar can read its free piano memory.
2. Under **This computer**, right-click the piano and choose **Duplicate**. Open the
   copy and find **Trim to fit** below the keys.
3. Cut until the piano fits. Try **Pedal resonance**, **Release samples** or a
   velocity layer first.
4. Check the keys across the range you'll play. A hatched range is silent.
5. Choose **Save**, or **File ▸ Revert** to discard the cuts. Exporting or sending the
   piano saves them too, so revert first.
6. [Send the piano to the instrument](sending.md#sync).

![The demo piano drawbar-tine: its Key map with three roots, and Trim to fit with its switches and meter.](../assets/piano-key-map-light.png#gh-light-mode-only)
![The demo piano drawbar-tine: its Key map with three roots, and Trim to fit with its switches and meter.](../assets/piano-key-map-dark.png#gh-dark-mode-only)

## Change how the piano plays

| Section | What it changes |
|---|---|
| **Key map** | Drag the boundary between two recordings to give keys to the neighbor. Drag the outer edges to change the range. |
| **Playback** | **Instrument gain** sets the overall level. **Keys ring on above** sets the highest key that is damped when you let go. **Kind** sets where the instrument files the piano. |
| **Roots** | Open a row to adjust a recording's level or drop it. |
| **Per key** | Fine-tune one key, or draw a tuning change across several. |

## A new library

To build from **one WAV per stroke**, name each file like `060-b0-l00.wav`: middle C,
attack, loudest layer. [More on names](../reference/takes.md#file-names).

1. Choose **New ▸ Piano from recordings…** and drop your WAVs on the window.
2. Enter a **Name** and **Category**. For a sustained organ or pad, choose **Hybrid**
   and select **Don't decay long notes**.
3. Choose **Create**, then **Build piano library…** in the inspector's **Build** card.
   If your instrument needs 5.x, choose it under **Format**.
4. Choose **Build**. Check the key map and the roots.
5. [Choose a slot and sync](sending.md#sync).

For one long recording, or one WAV per note struck, start with
[Make a piano from a recording](recording.md).
