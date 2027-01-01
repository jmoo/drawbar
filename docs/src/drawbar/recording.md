# Make a piano from a recording

Record yourself playing single notes into one WAV, and drawbar turns it into a piano
library. If each stroke is already a WAV of its own,
[build from finished strokes](pianos.md#a-new-library).

## Try the practice take

<a class="button" href="../assets/tine-take.wav" download>Download the practice WAV</a>

1. Drop the file on drawbar and double-click **tine-take** under **This computer**.
2. Choose **Detect**. Look for **E3**, **E5** and **E7** over the waveform.
3. Select **E3** and try **Loop wrap** to hear where the held note repeats.

You can [build a piano](#build-and-try-the-piano) from these marks.

## Record and find the notes

1. Start recording with three to five seconds of quiet.
2. Play one note at a time, peaking around −6 dB, and let it die away. For changes in
   touch, strike the same note softly and firmly.
3. Drop the WAV on drawbar and double-click it under **This computer**. In the browser
   a WAV can be at most 120 MB.
4. Choose **Detect**. It marks each strike as a *hit*, and replaces any marks already
   there.

If quiet notes are missing, lower **Skip hits … or less over noise** and choose
**Detect** again.

## Check a hit by ear

![The practice take after Detect, with the hit E3 selected.](../assets/take-editor-light.png#gh-light-mode-only)
![The practice take after Detect, with the hit E3 selected.](../assets/take-editor-dark.png#gh-dark-mode-only)

Click a box in the top waveform to see that hit below. The **loop** repeats while you
hold the key, and the **release** sounds when you lift it.

| To hear… | Use |
|---|---|
| The passage as recorded | **Play original** |
| The note held and released | Hold **Play hit**, then let go. |
| Whether a loop clicks where it repeats | **Loop wrap** |
| Only the sound of lifting the key | **Release** |

## Correct a note or loop

- **A note starts late or runs into the next sound.** Drag its start or end marker in
  the lower waveform.
- **A loop clicks.** Choose **Loop** to zoom to the join, then move its markers while
  listening with **Loop wrap**. Hold Alt to place one exactly.
- **A note was missed.** Click the strike in the upper waveform and choose
  **Add ▸ Hit**.
- **A note is mislabeled.** Type its **Note**, such as `D4`, or its **Layer**. Layer 00
  is the loudest.
- **A note needs a loop or release.** Select the hit, choose **Add ▸ Loop** or
  **Add ▸ Release**, and adjust the markers.
- **A short note should die away rather than hold.** Delete its loop, choose
  **Add ▸ Fade**, then drag where the fade starts.

**Delete** removes a mark. The recording stays intact.

## Build and try the piano

1. Choose the take's **Category**.
2. Leave **Clean audio** on to reduce hum and hiss.
3. Choose **Build piano library…** in the inspector's **Build** card, then **Build**.
4. To fix a cut after playing it, adjust the mark and choose **Rebuild**. Rebuild
   replaces the piano; one **Undo** puts it back.
5. In the WAV tab, choose **Save** to keep the marks.
6. [Trim or send the piano](pianos.md#trim-to-fit).

## A folder of recordings

A *session* is a folder of WAVs that drawbar checks and builds together: one WAV per
note, per velocity layer or per range of keys.

![The Piano from recordings sheet, set to One note per WAV.](../assets/new-piano-sheet-light.png#gh-light-mode-only)
![The Piano from recordings sheet, set to One note per WAV.](../assets/new-piano-sheet-dark.png#gh-dark-mode-only)

1. Choose **New ▸ Piano from recordings…**, then drop the WAVs on the window.
2. Check **Read as** and each row's note; change a wrong one.
3. Name the session, choose its **Category**, and choose **Create**. drawbar copies the
   WAVs into a new folder.
4. In the session's tab, choose **Detect** to mark the WAVs that have no hits. One
   **Undo** takes it back.
5. Click a hit to [check it](#check-a-hit-by-ear) and [correct it](#correct-a-note-or-loop).
6. Choose **Save all**, then **Build piano library…** in the **Build** card. The sheet
   names any WAV left out.

![The session Ivy after Detect, with a C3 selected.](../assets/session-tab-light.png#gh-light-mode-only)
![The session Ivy after Detect, with a C3 selected.](../assets/session-tab-dark.png#gh-dark-mode-only)

To open the session again, choose it under **Sessions**. To add a recording later, copy
it into the session's folder and choose **Add** in the session.

## Adjust a WAV's level

1. Set **Gain** and check the clipping message.
2. Choose **Apply gain**.
3. Choose **Save**.

Gain is relative to the last save. Set 0 dB to return to it.

For how drawbar reads a take, see [Takes](../reference/takes.md).
