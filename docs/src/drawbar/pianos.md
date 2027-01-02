# Trim or build a piano

A piano library (`.npno`) can hold several recordings of each note: soft and
loud strikes, the sound of the pedal, and the release when you lift your
finger. This page covers fitting a large piano into your keyboard's memory and
building a new one from WAVs.

## Trim to fit

When a piano is too large for your keyboard, choose which recordings are worth
the space for the part you'll play.

1. Connect the instrument so drawbar can read its free piano memory.
2. Under **This computer**, right-click the piano and choose **Duplicate**.
   Open the copy and find **Trim to fit** below the keys.
3. Compare the size kept with the space available, and cut until it fits.
   **Fit** makes the smallest cut that frees enough space.
4. Check the keys across the range you'll play, especially at its ends. A
   hatched range is silent. You can switch a cut back on while you try others.
5. When the meter says the piano fits, choose **Save**. Use **Export…** if you
   also want the smaller file elsewhere.
6. [Send the piano to the keyboard](sending.md#sync).

Until the piano fits, it can't be sent, and **Send to…** reads as a
warning such as `Won't fit · 70 MB over`.

| If you play | Try cutting |
|---|---|
| Piano with the right hand only, in a split | **Keys**, narrowed to that range |
| The full keyboard | **Pedal resonance**, **Release samples** or a velocity layer |

Saving, exporting or queuing a piano can write the cuts into its file. To
discard trial cuts, choose **File ▸ Revert** before any of those.

![The demo piano drawbar-tine with no instrument connected, cropped to its Key map and Trim to fit. Three roots span the keys. Below, the Loudest layer and Keys switches sit beside the meter of what is kept.](../assets/piano-key-map-light.png#gh-light-mode-only)
![The demo piano drawbar-tine with no instrument connected, cropped to its Key map and Trim to fit. Three roots span the keys. Below, the Loudest layer and Keys switches sit beside the meter of what is kept.](../assets/piano-key-map-dark.png#gh-dark-mode-only)

<details>
<summary>Cut single layers in Velocity layers</summary>

Each lane is a layer and each segment a recorded note, or *root*. Click a
segment to drop that layer for just that root.

The velocity ranges shown assume the program's **KBD Touch** is at 0.

</details>

## Change how the piano plays

| Section | What it changes |
|---|---|
| **Key map** | Drag the boundary between two roots to give keys to the neighbor. Drag the outer edges to change the range. |
| **Playback** | **Instrument gain** sets the overall level. **Keys ring on above** sets the highest key that is damped when you let go. **Category** changes where the keyboard files the piano. |
| **Roots** | Open a row to adjust a recording's level or drop that root. |
| **Per key** | Fine-tune one key, or draw a tuning change across several. |

<details>
<summary>Level steps in format 5.x and 6.x</summary>

Format 6.x adjusts a root's level in tenths of a decibel and can boost it.
Format 5.x trims in whole decibels.

</details>

## A new library

To build from **one WAV per stroke**, named like `060-b0-l00.wav` for middle C,
attack, loudest layer:

1. Choose **New ▸ Piano from recordings…** and drop your WAVs on the window, or
   choose **Choose WAVs…**. drawbar reads them as **Already cut (060-b0-l00.wav)**.
2. Enter a **Name** and **Category**. For a sustained organ or pad, select
   **Sustained sound (organ, pad)**; for a piano, leave it clear so the sound fades
   as you hold the key. Then choose **Create**. drawbar copies the WAVs into a
   new folder, the session, each marked as the stroke its name says, and opens
   it.
3. Choose **Build piano library…** in the inspector's **Build** card. For a
   sustained organ or pad, choose **Hybrid**.
4. Choose **Build**. Check the key map and the roots.
5. [Choose a slot and sync](sending.md#sync).

For one long recording, or one WAV per note struck, start with
[Make a piano from a recording](recording.md).

<details>
<summary>Loops and releases</summary>

A loop marked in an attack WAV repeats while you hold the key. Audio after the
loop end is left out. With **Sustained sound (organ, pad)**, the note keeps its
recorded decay and the loop holds steady.

A release WAV plays when you lift the key, at the level the note has reached
by then. Release WAVs cannot loop.

</details>

<details>
<summary>Format</summary>

A new library uses format 6.x. If your keyboard needs 5.x, choose it under
**Format** when you build.

</details>

[See which builds and edits have been played on hardware](../getting-started/support.md#piano-libraries).
