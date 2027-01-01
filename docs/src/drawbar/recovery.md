# Recover files and edits

Click the status line and choose **Problems** to find the file or slot involved.

## An edit was lost or two copies disagree

drawbar keeps drafts of unsaved edits. To get one back, reopen the same library on
the same computer. For an edit to an instrument slot, reconnect the instrument and
open that slot.

When a file or slot has changed since you edited it, drawbar asks which to use:

- **Keep mine**: your next save can replace the changed copy.
- **Take theirs**: drops your edits.
- **Keep both**: keeps your edits as a separate file.

![The question about a changed file.](../assets/changed-on-disk-light.png#gh-light-mode-only)
![The question about a changed file.](../assets/changed-on-disk-dark.png#gh-dark-mode-only)

## A file is missing or has lost its tags

1. If you moved the file, return to the drawbar window so it can look again.
2. If the library is syncing, wait for the files to arrive before you remove
   anything.
3. To recreate a missing sound that has unsaved edits, save it.
4. If there are two identical copies, move the right one back to its old location.

![Slow Strings marked missing.](../assets/file-missing-light.png#gh-light-mode-only)
![Slow Strings marked missing.](../assets/file-missing-dark.png#gh-dark-mode-only)

## The library is read-only or won't open

Hover over the library name for the reason. New sounds, moves and deletions last
only until you quit, so export what you want to keep.

![A read-only library.](../assets/read-only-light.png#gh-light-mode-only)
![A read-only library.](../assets/read-only-dark.png#gh-dark-mode-only)

- **No permission to write:** restore write access, then reopen the folder.
- **A newer drawbar wrote the library:** update drawbar.
- **A drive cannot save reliably:** copy the folder to a local disk and open the copy.
- **The library stopped answering:** read which edits would be lost, then reopen it.
- **A browser gives drawbar no storage:** export your files, then use a regular window or
  the desktop app.

## A change was interrupted

If drawbar asks, **Finish** completes the change, and **Roll back** restores the files
as they were.

![The question about an unfinished save.](../assets/change-unfinished-light.png#gh-light-mode-only)
![The question about an unfinished save.](../assets/change-unfinished-dark.png#gh-dark-mode-only)

**Edit ▸ Undo** cannot take back **Finish** or **Roll back**.

### A write to the instrument was interrupted

Look in your library for a file such as `drawbar-rescued-1-4 (Grand).npno`, and send
it back to restore the sound. If drawbar asks about it instead, choose **Show the
file**, or **Later** to keep it for a writable library. **Discard** can delete the only
copy.

## A program is hidden in its slot

A program or song given a name with a symbol in it, such as `J.Bach`, can vanish
from the instrument's list. Sending another sound to its slot replaces it for good.
Close drawbar and rename the slot with
[`drawbar-cli`](../drawbar-cli/instrument.md):

```sh
drawbar-cli program rename --hidden 6:13 "J Bach"
```

For a song, use `setlist`. If nothing was hidden, this makes an empty program:
remove it with `drawbar-cli program delete 6:13`.

## Kept apart

**Kept apart** in the sidebar holds changes drawbar couldn't apply to the library.

1. Let any sync finish. Some changes then apply on their own.
2. Open **Kept apart** and choose **Take** to apply one change, or **Take all** for its group.

**Dismiss…** hides a group on every computer sharing the library, and cannot be
undone.

![Kept apart with three groups of changes.](../assets/kept-apart-light.png#gh-light-mode-only)
![Kept apart with three groups of changes.](../assets/kept-apart-dark.png#gh-dark-mode-only)
