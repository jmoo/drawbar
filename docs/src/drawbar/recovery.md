# Recover files and edits

Start with the activity log. Click the status line at the bottom of the window
and choose **Problems** to find the file, slot or folder involved. Then find
what you see below.

| What you see | Where to look |
|---|---|
| An edit is gone, or drawbar asks which version to use | [An edit was lost or two copies disagree](#an-edit-was-lost-or-two-copies-disagree) |
| A file is missing, or has lost its tags | [A file is missing or has lost its tags](#a-file-is-missing-or-has-lost-its-tags) |
| The library is read-only or won't open | [The library is read-only or won't open](#the-library-is-read-only-or-wont-open) |
| drawbar asks whether to finish or roll back a change | [A change was interrupted](#a-change-was-interrupted) |
| A program is gone from the keyboard, and its slot shows as empty | [A program is hidden in its slot](#a-program-is-hidden-in-its-slot) |
| **Kept apart** in the sidebar | [Kept apart](#kept-apart) |
| Sounds you don't recognize, from an earlier version | [Sounds from an earlier version](#sounds-from-an-earlier-version) |

## An edit was lost or two copies disagree

drawbar keeps a draft of each unsaved edit every few seconds, even in a
read-only library. To get an edit back:

- reopen the same library on the same computer, or
- for an edit made in an instrument slot, reconnect the same instrument and open
  that slot.

After a crash, the last few seconds may be missing. If your browser asks whether
to leave after an edit, stay a moment so drawbar can finish keeping it. It also
asks while drawbar is sending to the instrument or copying from it, and while a
**New** sheet holds WAVs you picked: stay until the transfer is done, or until
you have chosen **Create**.

When a file on disk or a slot has changed since you edited it, drawbar asks
which version to use:

| Choice | What happens |
|---|---|
| **Keep my edits** or **Keep these** | Keeps your edits. Your next save can replace the changed copy. |
| **Use the file on disk**, **Use the saved file** or **Use what the slot holds** | Uses the other version and drops your edits. |
| **Keep both** | Keeps your edits as a separate file on this computer, so you can compare before deciding. If that file cannot be written, your edits stay where they were. |

![drawbar's question over the library after a file changed during an edit: “Glass Pad” has changed. Its answers are Keep my edits, Keep both and Use the file on disk.](../assets/changed-on-disk-light.png#gh-light-mode-only)
![drawbar's question over the library after a file changed during an edit: “Glass Pad” has changed. Its answers are Keep my edits, Keep both and Use the file on disk.](../assets/changed-on-disk-dark.png#gh-dark-mode-only)

<details>
<summary>An older draft found as a library opens</summary>

Read the names in the question. If drawbar finds an older draft as it opens a
library, **Use the earlier edits** restores that draft and **Keep both** puts the older
draft in a separate file.

Windows or tabs using the same library on this computer can see one another's
drafts. If both kept drafts for the same sound, the most recently kept one
appears.

</details>

## A file is missing or has lost its tags

1. If you moved the file in Finder or File Explorer, return to the drawbar
   window. drawbar looks again and usually follows the move, with the file's
   tags.
2. If the library is syncing or being restored, wait for the files to arrive
   before you remove anything.
3. A missing sound with edits can be saved to bring the file back.
4. A missing file with tags may show as lost after a restart. If you meant to
   remove it, let the entry go.

![The sidebar beside the library's list. Under This computer, Slow Strings is marked missing and still shows its tag. The list holds the other four sounds.](../assets/file-missing-light.png#gh-light-mode-only)
![The sidebar beside the library's list. Under This computer, Slow Strings is marked missing and still shows its tag. The list holds the other four sounds.](../assets/file-missing-dark.png#gh-dark-mode-only)

<details>
<summary>Two identical files, or a folder that is not fully listed</summary>

If drawbar finds two identical candidates for a moved file, it keeps the tags
with the missing entry. Check which copy you want, then move it back to its old
location or remove the extra copy.

If a folder isn't fully listed, check the activity log for the unreadable path.
A hidden file can also keep a folder from disappearing after a move. Use **View ▸
Show hidden files** or look at the folder outside drawbar. If Windows rejects a
name ending in a space or dot, rename it on the computer that made it.

</details>

## The library is read-only or won't open

Hover over the library name for the reason. Export any work you want to keep
before you close. In a read-only library, new sounds, moves and deletions last
only until you quit. If the library never opened, work in that window is
temporary.

![The pointer rests on This computer in the sidebar. A note under it gives the library's folder and the reason it is read-only: a newer drawbar changed it.](../assets/read-only-light.png#gh-light-mode-only)
![The pointer rests on This computer in the sidebar. A note under it gives the library's folder and the reason it is read-only: a newer drawbar changed it.](../assets/read-only-dark.png#gh-dark-mode-only)

| Message or circumstance | What to try |
|---|---|
| No permission to write | Restore write access, then choose the folder in **File ▸ Open recent**. |
| A newer drawbar wrote the library | Open it with a current version of drawbar. |
| A network or USB drive cannot save reliably | Copy the whole folder to a local disk and open the copy. |
| Too many windows or tabs | One library opens in at most 16 windows or tabs. Close another window using that library, then reopen the library. |
| The library stopped answering | Read the list of recent edits that reopening would lose. When ready, reopen from the prompt or **File ▸ Open recent**. |
| A browser gives drawbar no storage | Export your files before closing. Use a regular browser window or the desktop app for a lasting library. Without storage, drawbar can send only to empty slots. |

## A change was interrupted

After a crash, drawbar tries to finish its own interrupted file operation. For a
change left unfinished by another copy of drawbar, it may ask what to do:

| Choice | What happens |
|---|---|
| **Finish** | Completes the change. |
| **Roll back** | Restores the files as they were before it started. |
| **Later** | Asks again next time. |
| **Leave as is** | Stops asking about that change. |

![drawbar's question over the library: Another drawbar left “Save” unfinished. It names the file being changed, and its answers are Later, Roll back, Leave as is and Finish.](../assets/change-unfinished-light.png#gh-light-mode-only)
![drawbar's question over the library: Another drawbar left “Save” unfinished. It names the file being changed, and its answers are Later, Roll back, Leave as is and Finish.](../assets/change-unfinished-dark.png#gh-dark-mode-only)

**Edit ▸ Undo** cannot take back **Finish** or **Roll back**.

### A write to the instrument was interrupted

Look in the activity log and in your library for a file named after the slot,
such as `drawbar-rescued-1-4 (Grand).npno`. It holds the sound drawbar copied from
the slot before replacing it, and may be the only copy. Sending it back restores
the sound, under the name in parentheses when the file has one. If the library
can't take it yet, choose **Show the file** to find it, or **Later** to keep it
for a writable library. **Discard** deletes the recovery copy.

## A program is hidden in its slot

drawbar 0.14.0 and earlier, and `drawbar-cli` 0.12.0 and earlier, could rename or
send a program under a name with a dot, an underscore or another symbol in it,
such as `J.Bach` or `Mix_v2`. The keyboard then shows the slot as empty, and so
does drawbar, though the program is still there. Sending another sound to that
slot replaces it for good.

Use this when a program vanished right after you renamed it or sent it with a
symbol in its name, and you know which slot held it. The keyboard's list,
drawbar and `drawbar-cli` all show a hidden program as an empty slot. In a slot
that really is empty, the steps below make a new, empty program, which you then
have to delete.

You need [`drawbar-cli`](../drawbar-cli/instrument.md), in a version after 0.12.0.
Close drawbar first, so the command can reach the keyboard. Then give the slot a
name made of letters, numbers, spaces and hyphens. For bank 6, slot 13:

```sh
drawbar-cli program rename --hidden 6:13 "J Bach"
```

The command says what it is about to do and asks. Press Enter to cancel or type
`y` to go ahead. It then says whether your program was brought back under the new
name. If nothing was hidden there, it says that the keyboard made an empty
program with that name. Remove it with:

```sh
drawbar-cli program delete 6:13
```

For a song, use `setlist` in place of `program` in both commands.

## Kept apart

**Kept apart** in the sidebar means drawbar found changes it couldn't apply to
the shared library. It can appear:

- after restoring a backup,
- while a sync is still bringing files over, or
- when drawbar's own data was copied to a second computer or a virtual machine
  and both copies went on making changes.

Let any sync finish first. Changes that were waiting for earlier ones can then
appear on their own. For what remains:

1. Open **Kept apart** to see who made each group of changes, when, and which
   sounds are involved.
2. Choose **Take** to apply one change. A group of several also offers
   **Take all**, which applies the whole group, including changes beyond those
   listed on screen. Each change you take is a step you can undo.
3. If a file needs attention first, **Show file** helps you find it.

![Kept apart open over the library, with its row in the sidebar counting three groups. Each group says who made the changes and when, and lists each change with Take beside it. The group of two changes ends with Take all and Dismiss…, a group of one change offers Dismiss… alone, and the third is waiting for the rest of its changes to sync.](../assets/kept-apart-light.png#gh-light-mode-only)
![Kept apart open over the library, with its row in the sidebar counting three groups. Each group says who made the changes and when, and lists each change with Take beside it. The group of two changes ends with Take all and Dismiss…, a group of one change offers Dismiss… alone, and the third is waiting for the rest of its changes to sync.](../assets/kept-apart-dark.png#gh-dark-mode-only)

**Dismiss…** hides a group on every computer sharing the library. Dismissing
cannot be undone.

![The question after Dismiss…: Dismiss these changes? drawbar will not show or merge them again, on this computer or any other. Its answers are Cancel and Discard.](../assets/kept-apart-dismiss-light.png#gh-light-mode-only)
![The question after Dismiss…: Dismiss these changes? drawbar will not show or merge them again, on this computer or any other. Its answers are Cancel and Discard.](../assets/kept-apart-dismiss-dark.png#gh-dark-mode-only)

<details>
<summary>Taking a change where a sound already is, or one still waiting</summary>

If there's already a sound at that file location, taking the change applies it
there. A group that's still waiting for files to sync can only be taken or left
to wait.

</details>

## Sounds from an earlier version

drawbar brings files, folders, tags and drafts from version 0.10 and earlier into
the first library it can write. The activity log says how many sounds came in.
**Edit ▸ Undo** does not take this back, so delete the sounds you don't want.

<details>
<summary>Renamed files, unusual extensions and drafts beside sounds</summary>

Names get a number if necessary. Look under **View ▸ Show hidden files** for
unrecognized files or notes with unusual extensions. If storage was full, a
draft may appear as a separate file beside its sound.

</details>

Still missing something? [Report a problem from drawbar](help.md#report-a-problem).
