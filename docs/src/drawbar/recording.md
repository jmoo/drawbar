# Make a piano from a recording

Record yourself playing single notes into one WAV, and drawbar turns it into a
piano library. It finds the notes, lets you check where each starts, loops and
ends, and builds a file the keyboard plays. If each stroke is already a WAV of
its own, [build from finished strokes](pianos.md#a-new-library) instead.

The whole recording is the *take*. Each strike in it is a *hit*.

Recorded each note, or each velocity layer, as a WAV of its own? Make a
[session](#a-folder-of-recordings) of them instead: drawbar checks them all at
once.

## Try the practice take

<a class="button" href="../assets/tine-take.wav" download>Download the practice WAV</a>

It holds three notes from drawbar's demo electric piano, with a little quiet
before the first strike.

1. Drop the file on drawbar and double-click **tine-take** under
   **This computer**.
2. Choose **Detect**. Look for **E3**, **E5** and **E7** over the waveform.
3. Select **E3** and try **Loop wrap** to hear where the held note repeats.
4. Select **E5**. That note dies away quickly enough to get a fade.

You can [build a piano](#build-and-try-the-piano) from these marks or adjust
them first.

## Record and find the notes

1. Start recording with three to five seconds of quiet, so drawbar can hear
   the background noise.
2. Leave headroom. A peak around −6 dB on your recorder is a good start.
3. Play one note at a time and let it die away. For changes in touch, strike
   the same note softly and firmly, with space between strikes.
4. Drop the WAV on drawbar and double-click it under **This computer**. The
   top waveform shows the whole take. **Play** plays it.
5. Choose **Detect**. A box appears around each hit, labeled with its note and
   layer, such as **C4 v22**. The message above the waveform says how many
   hits were marked or skipped.

**Detect** replaces any marks already in the take. Each hit of a note becomes
one of its layers, ordered by level.

<details>
<summary>Quiet notes are missing</summary>

Lower **Skip hits … or less over noise** and choose **Detect** again. Listen
for hiss: bringing a quiet recording up can bring its noise up too. For one
missed note, add it by hand (see below).

</details>

## Check a hit by ear

![The practice take, tine-take.wav, in the WAV editor after Detect, with hit E3 selected. The take's waveform on top marks E3, E5 and E7. The close-up below shows E3's attack, the loop's two markers inside it and the release after it, above Play original, Play hit, Loop wrap and Release.](../assets/take-editor-light.png#gh-light-mode-only)
![The practice take, tine-take.wav, in the WAV editor after Detect, with hit E3 selected. The take's waveform on top marks E3, E5 and E7. The close-up below shows E3's attack, the loop's two markers inside it and the release after it, above Play original, Play hit, Loop wrap and Release.](../assets/take-editor-dark.png#gh-dark-mode-only)

Click a box in the top waveform to see that hit below. The **attack** starts
when you strike the note, the **loop** repeats while you hold the key, and the
**release** sounds when you lift it.

| To hear… | Use |
|---|---|
| The passage as recorded | **Play original** |
| The note held and released | Hold **Play hit**, then let go. A quick click plays it once. The release follows the note's level when you let go, so after a long note it is faint. |
| Whether a loop clicks where it repeats | **Loop wrap**. Click again to stop. |
| Only the sound of lifting the key | **Release** |

The fades you hear are close to the instrument's, not exact.

<details>
<summary>Moving around and seeing quiet sounds</summary>

The left and right arrows below the hit step to its neighbors. If the release
is hard to see, **+** beside the waveform makes quiet sounds taller and **−**
takes it back. These buttons change only the view.

</details>

## Correct a note or loop

- **A note starts late or runs into the next sound.** Drag its start or end
  marker in the lower waveform. **Zoom in** gives a closer view; drag the
  waveform sideways to move along it. **Whole hit** shows both ends again.
- **A loop clicks.** Choose **Loop** to zoom to the join, then move its
  markers while listening with **Loop wrap**. Markers snap to nearby points
  where the waveform crosses zero. Hold Alt to place one exactly.
- **A note was missed.** Click the strike in the upper waveform and choose
  **Add ▸ Hit**. In a WAV named as a stroke, such as `105-b0-l04.wav`, the hit
  takes the note and layer its name gives.
- **A note is mislabeled.** Above the lower waveform, type its **Note**, such
  as `D4`, or its **Layer**, such as `30`, then leave the box. Layer 00 is the
  loudest; a `v` or `l` before the number sets its kind. A red name is invalid
  or already taken, and stays typed, so you can change the other box to free it.
  Escape cancels both.
- **A note needs a loop or release.** Select the hit, choose **Add ▸ Loop** or
  **Add ▸ Release**, and adjust the markers.
- **A WAV holds only a key-off.** In a WAV with no hits, select nothing and
  choose **Add ▸ Release**: the whole WAV becomes the key-off of the note its
  name gives, such as `Ivy-060-b2-l00.wav` or `Ivy-C4.wav`.
- **A short note should die away rather than hold.** Select the hit and choose
  **Add ▸ Fade**, then drag where the fade starts. A hit loops or fades, never
  both: delete its loop to add a fade, or its fade to add a loop.

**Delete** removes a hit, loop, fade or release mark. The recording stays intact.

## Build and try the piano

1. Choose the take's **Category**. It sets the new piano's playback defaults.
2. Leave **Clean audio** on to reduce hum and hiss, or turn it off to keep the
   recorded sound. A long take can take a few seconds to analyze.
3. Choose **Build piano library…** in the inspector's **Build** card. It uses
   the current marks, unsaved edits included. Check the name, **Category**,
   **Clean audio**, **Sustained sound (organ, pad)**, **Gain** and **Format**, then
   choose **Build**. These choices hold for this build only.
4. The piano is saved beside the WAV and opens in a new tab. To fix a cut or
   loop after you have played it on the keyboard, adjust the mark in the WAV
   tab and choose **Rebuild** beside the piano in the WAV's **Build** card.
   Rebuild builds the piano again from the WAVs it was built from and replaces
   it. It keeps the piano's name, format, **Category** and **Gain**, as set in
   the piano editor too; other edits saved there are replaced. **Clean audio**
   and **Sustained sound (organ, pad)** start from the WAVs again.
   If the session in the piano's folder still has at least one of the WAVs the
   piano was built from, Rebuild uses the session as it is now, so a WAV that
   has gained hits or joined since is built too. If you have replaced all of
   those WAVs, build a new piano instead.
   Save or revert unsaved edits first. One **Undo** puts the old piano back.
   The piano's own **Build** card lists its WAVs and has **Rebuild** too. A WAV
   deleted since is marked missing and left out.
5. In the WAV tab, choose **Save** to keep the marks and the cleaning choice
   for next time.
6. [Trim or send the piano](pianos.md#trim-to-fit).

## A folder of recordings

A *session* is a folder of WAVs that drawbar opens, checks and builds together:
one WAV per note struck, one per velocity layer, one per range of keys, or
finished strokes.

![The Piano from recordings sheet over eighteen one-strike WAVs, Ivy-soft, Ivy-mid and Ivy-loud of C3, D#3, F#3, A3, C4 and A4, the soft D#3 and F#3 struck at -50 dBFS. Name reads Ivy, Category Grand, Skip hits 54 dB and Read as One note per WAV. Each row shows its file, its note and what was found, such as C3, layer 3 of 3; the soft D#3 and F#3 rows read too quiet, left unmarked. The foot says 18 WAVs, 2 too quiet for Skip hits, beside Cancel and Create.](../assets/new-piano-sheet-light.png#gh-light-mode-only)
![The Piano from recordings sheet over eighteen one-strike WAVs, Ivy-soft, Ivy-mid and Ivy-loud of C3, D#3, F#3, A3, C4 and A4, the soft D#3 and F#3 struck at -50 dBFS. Name reads Ivy, Category Grand, Skip hits 54 dB and Read as One note per WAV. Each row shows its file, its note and what was found, such as C3, layer 3 of 3; the soft D#3 and F#3 rows read too quiet, left unmarked. The foot says 18 WAVs, 2 too quiet for Skip hits, beside Cancel and Create.](../assets/new-piano-sheet-dark.png#gh-dark-mode-only)

1. Choose **New ▸ Piano from recordings…**, then drop the WAVs on the window or choose
   **Choose WAVs…**. **Add WAVs…** adds more, from another folder, and the
   cross at the end of a row leaves that WAV out.
2. Check **Read as**. drawbar guesses from the files; choosing another reads
   them again. Each row says what was found, such as **C1, layer 2 of 3**. With
   one recording per layer, the recordings are ranked by their measured level,
   whatever their order or names, so files normalized to one peak cannot be told
   apart: correct their layers in the session. With one recording per note, each
   row also shows its note: drawbar takes it from the file names where they name
   notes (`Ivy-C3.wav`), else from the pitch, put back in order where the names
   number the notes. Where every file is named as a stroke, such as
   `Ivy-060-b0-v30.wav` or `Ivy-060-b0-l01.wav`, its note and layer come from its
   name, not its level, and a layer means what it means in
   [finished strokes](pianos.md#a-new-library). A file named as a key-off, such
   as `Ivy-060-b2-l00.wav`, is that key-off over the whole file. Change a wrong
   note there, a WAV too quiet to mark included. **pitch reads …** marks a row
   whose pitch sounds like another note. Lower **Skip hits** to mark quieter WAVs.
3. Name the session, choose its **Category**, select **Sustained sound
   (organ, pad)** for an organ or other steady sound, and choose **Create**. drawbar
   copies the WAVs into a new folder, which is the session, and writes both
   choices into the copies. The originals are never changed.
4. The session opens in its own tab: every WAV side by side in note order, and
   the selected hit below it. A release in a WAV of its own is named as one,
   such as "C4 l00 release". WAVs with no hits come last. Zoom and scroll as in
   a take. From here on, drawbar reads notes from the hits, not the file names.
5. Choose **Detect** at the top to find the notes, layers, loops and releases
   of every WAV that has no hits yet. WAVs with hits stay as they are, and a
   new WAV of their note becomes another layer of it, placed by its level, or
   by its name where every WAV is named as a stroke. The
   button counts the WAVs as it goes. To find one WAV's hits again, select it
   and choose **Detect again**; where it finds none, the WAV's hits are cleared.
   Detect writes what it finds into the files at once, and one **Undo** puts
   them all back. A WAV it would change must be saved or reverted first:
   drawbar names it under the buttons.
6. Click a hit to check it below, as in
   [Check a hit by ear](#check-a-hit-by-ear), and fix it as in
   [Correct a note or loop](#correct-a-note-or-loop): **Add** and **Delete**
   work on the selected WAV's hits, loops, fades and releases. Click where no
   hit is to add one there. The left and right arrows step through the hits and
   on to the next WAV.
7. **Sustained sound (organ, pad)** at the top starts as the WAVs say. Change it to
   hear the hits the other way with **Play hit**; **Loop wrap** plays the loop
   at one level either way. It holds while the tab is open and is never
   written into the WAVs.
8. Choose **Save all** to keep your fixes, then **Build piano library…** in
   the **Build** card. **Sustained sound (organ, pad)** starts as the session's tab
   has it, and the other choices from what the WAVs say. They work as for a
   [single take](#build-and-try-the-piano). The piano is saved in the
   session's folder; the sheet names any WAV left out for having no hits.
   While two WAVs mark the same note and layer, a red line above the overview
   names them, and the build stops on them.

![The session Ivy, made from the same eighteen WAVs, open in its tab after Detect, with Ivy-loud-C3 picked. The overview across the top labels each WAV's hit, from C3 v00 to A4 v70, the two quiet WAVs last and unmarked. Below it, Ivy-loud-C3's hit C3, layer 00 shows its attack, loop and release. The Build card tops the dock with Build piano library….](../assets/session-tab-light.png#gh-light-mode-only)
![The session Ivy, made from the same eighteen WAVs, open in its tab after Detect, with Ivy-loud-C3 picked. The overview across the top labels each WAV's hit, from C3 v00 to A4 v70, the two quiet WAVs last and unmarked. Below it, Ivy-loud-C3's hit C3, layer 00 shows its attack, loop and release. The Build card tops the dock with Build piano library….](../assets/session-tab-dark.png#gh-dark-mode-only)

![The dock beside Ivy-mid-C4 in the session Ivy, after the library Ivy was built from it. The Build card, first in the dock, lists Ivy with Rebuild, then Build piano library…; Selection and Tags follow.](../assets/build-card-light.png#gh-light-mode-only)
![The dock beside Ivy-mid-C4 in the session Ivy, after the library Ivy was built from it. The Build card, first in the dock, lists Ivy with Rebuild, then Build piano library…; Selection and Tags follow.](../assets/build-card-dark.png#gh-dark-mode-only)

To open the session again, open it under **Sessions** or open any of its WAVs
under **This computer**. Closing its tab with unsaved WAVs asks whether to save
or discard them.

A WAV you copy into the session's folder later joins straight away if it is
already set up for the same kind of session, such as one copied from another
session. A new recording joins when you choose **Add** beside **N WAVs aren't in
the session**, which writes the session's kind into its file. A folder whose WAVs were made for different
kinds of session is not a session; opening it says which two disagree.

## Adjust a WAV's level

The WAV editor also works on its own.

1. Set **Gain** and check the clipping message.
2. Choose **Apply gain**.
3. Choose **Save**. The audio is written at its new level, in the WAV's
   original sample format.

Gain is relative to the last save: applying 10 dB and then 12 dB raises the
level by 12 dB. Set 0 dB to return to the saved level.

<details>
<summary>WAVs the editor opens</summary>

The editor reads uncompressed 8-, 16-, 24- and 32-bit PCM and 32- or 64-bit
floating-point WAVs, at 8 kHz or more. In the browser, a WAV can be at most
120 MB; for larger ones use the
[desktop app](../getting-started/install.md#on-the-desktop). A marked take can
be built from any of these. The
[sample instrument builder](samples.md#start-with-wav-files) has its own
requirements.

</details>

For how drawbar reads a take, see [Takes](../reference/takes.md).
