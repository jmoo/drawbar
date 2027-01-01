# Library data model

drawbar keeps This computer as a folder of real files, so the folder can be
synced. This page describes what is stored where, how a change is made, and how
drawbar stays in step with sync and with other programs. What a user sees of it
is on [Folders, sync and backup](../drawbar/folders.md) and
[Recover files and edits](../drawbar/recovery.md).

The code is in `crates/drawbar/src`: `store/` holds the library on disk,
`workspace.rs` the assets in memory, and `ondisk.rs` the files read by range.
Every change to the files, and everything drawbar keeps about them, goes
through [toshokan](https://github.com/jmoo/drawbar/tree/master/crates/toshokan),
whose crate documentation says what it guarantees when sync goes wrong. Its
[protocol](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md)
has the rules this page relies on, and its
[format](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/format.md)
the bytes. The designs are
[the per-writer library store](https://github.com/jmoo/drawbar/blob/master/rfc/0271-per-writer-library-store.md)
and [links and sync](https://github.com/jmoo/drawbar/blob/master/rfc/0325-links-and-sync.md).

## What lives where

| What | Desktop | Browser |
|---|---|---|
| Library files | The library folder | The private file system's root, or a picked folder |
| Tags, origins, links, Built from, each drawbar's log, staging and trash | `.drawbar/library/` in the library | `.drawbar/library/` in the library |
| Unsaved edits, identities, rescued slot contents | `libraries/<hash>/` beside `app.ron` | `.drawbar/local/private/` or `.drawbar/local/picked-<id>/` of the private file system |
| Theme, panels and other preferences | eframe's store: `app.ron` in drawbar's data folder | eframe's store, in local storage |
| Recent libraries | eframe's store | |
| Recent picked folders | | IndexedDB, as folder handles |

On the desktop the default library is `library` in drawbar's data folder; the
paths are on [Where your library lives](../drawbar/folders.md#where-your-library-lives).
In the browser it is the root of the origin private file system. A preference is
never kept in a library, and a library is never kept in preferences.

```text
<library>/
  .drawbar/
    library/                toshokan's root
      writers.2/<writer>/   one drawbar's log, staging, pending changes and trash
  Grand.npno
  Cello/c3.wav
```

## What the library keeps

A library is a folder tree. A folder in the sidebar is a directory, an asset is
a file, and a move is a rename.

What a file cannot say lives in `.drawbar/library/`: an asset's tags, where it
came from, the slot it is linked to on each instrument,
the WAVs a piano library was built from, and the library's list of tags. toshokan
keeps these as facts about entities. An entity exists only for a file with something to say, so a library of untouched
files keeps nothing about them.

A link names a instrument by its model and serial number. One that reports no serial
number is named by its model and its kind, a number the instrument reports.

A link stored without a kind may be any instrument's of its model, until a instrument whose slot
holds what the link knows takes it. The browser app cannot read the kind, so it uses the
links of any instrument of the model. Where a library has links for several kinds, Sync is off
there, no send is placed, and no link is made or changed.

A link also records the checksums its file and its slot have shared, newest first. A file
has one link per instrument
([The link](https://github.com/jmoo/drawbar/blob/master/rfc/0325-links-and-sync.md#the-link)).

A piano library keeps the WAVs it was built from under `built from`, each by its entity and
its file name at the build. The entity follows the WAV through renames and moves; the name is
shown only once the WAV is gone. WAVs from outside the library are not listed.

toshokan binds each entity to its file by path. Where the file moved, it finds
the file by its identity: a BLAKE3 hash of its length and bytes. A Nord file's
identity reads only its header and its checksum, so a large piano library costs
a small read. [Binding](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#binding)
has the rules.

The `.drawbar` folder is made at the first change, so a folder opened and looked
at stays as it was. A scan leaves out the `.drawbar` folder and every other name that
starts with a dot.

Every name drawbar makes follows the strictest rules of macOS, Windows and
Linux, so a library can move between them. Two names in one folder collide when
they differ only in case or Unicode normalization (`store/names.rs`).

Losing `.drawbar/` loses the tags, the origins, the links, Built from and the trash
that undo needs.

## What this install keeps

What only this install needs is kept in drawbar's own data, never in the
library, in a folder for each library. On the desktop that folder is named by a
hash of the library's path, so a library moved or renamed gets a new one. In the
browser it is named by the id drawbar gives a picked folder, which a folder
picked again keeps only while it is on the recent list. It holds toshokan's local
root, which names the writers this install owns and remembers the identities its
scans read. It also holds the unsaved edits, and `rescued/` for a slot's former
occupant. Losing it loses the unsaved edits and any rescued occupant not yet taken
into the library.

drawbar keeps each unsaved edit every few seconds and at exit, so a crash loses only the
edits made since. An asset's edit is kept with the identity of the file it was made over. A
view of a slot has no file, so its edit is kept by its slot, with the hash of the bytes it
was opened over. An edit of a piano or sample instrument resting in its file is kept as the
edit itself, and made again over the file at the next open. The latest keep of an edit wins,
so the windows and tabs of one install share edits without locks (`store/unsaved.rs`).

Before a write to the instrument replaces a slot's occupant, drawbar reads the
occupant into `rescued/` and puts it back if the write fails
([Writing over a slot](usb-protocol.md#writing-over-a-slot)). A file still there
once the instrument is idle, or at the next open, may be the slot's only copy.
drawbar moves it into the library under the slot's name, and undo does not take that
back. While the library cannot be written, the file stays where it is, and drawbar
asks about it.

A rescued occupant survives a power cut on the desktop, not in the browser. After
drawbar.app is deployed again, a browser can refuse a send that would replace an
occupant until the page is reloaded.

## How a change works

Every change the user makes to the files or the facts is an intent. An intent is one undo
step, and one gesture is one intent, such as dropping ten files. toshokan checks each file
the intent touches against what drawbar last knew of it, stages the new bytes, records the
change as pending, moves the bytes it displaces to the writer's trash, and logs what it did.
A crash or a failed write leaves each path holding its old bytes or its new ones
([File effects and pending records](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#file-effects-and-pending-records)).

Undo reaches only the intents made since the library was opened. It is refused where the same
thing was changed since, or a file no longer holds what the intent left there
([Undo and redo](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#undo-and-redo)).
drawbar lets go of a step the library refuses, so the next undo reaches the one before.

The trash holds what a delete or a save displaced since the library was opened, for undo and
nothing else. drawbar keeps the newest items up to 1 GiB, and Undo stops at the first change
whose item was emptied. Closing the library empties it
([Trash](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#trash)).

The app never waits on the disk. `Store` turns the user's changes into intents and sends them
to a backend: a thread on the desktop, a worker in the browser. Answers come back as events,
and the store projects each new view of the library onto the workspace. A fact shows once its
intent has committed.

## Sync and several drawbars

Every running drawbar writes as a writer of its own: it appends to its own log
under `writers.2/`, and toshokan merges every writer's log to the same state,
whatever order a sync client delivers them in
([Writers](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#writers)).

Several drawbars can use one library at once without error: two windows, two
tabs, or two computers that sync the folder. The windows and tabs of one install
share its local root. A tab and the desktop app on one folder are two installs,
as two computers are.

A drawbar sees the others' changes when it reads their logs again: when its
window comes back into focus, before a send to the instrument, and after a
failure that may mean the folder changed.

Two drawbars can each make an entity of one file before either sees the other's, as when both
tag it while a sync is paused.
[Binding](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#binding)
says which keeps the file. A drawbar that can write joins the pair: that entity gains the
tags, links, Built from and origin it lacks, and the other is deleted. A join is no step of
Undo.

A change this install left unfinished, after a crash or in a window since closed, is finished
without asking. One another install left is asked about once it has stood unmoved for five
seconds: finish it, roll it back, or leave it
([Recovery](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#recovery)).

A library opens read-only when its folder cannot be written, or when a newer build wrote
something this one cannot follow
([Compatibility](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/format.md#compatibility)).
It turns read-only until it is opened again when a change it began cannot be finished, or its
folder keeps failing to make a write durable. Another drawbar on the folder never makes it
read-only. Changes in a read-only library are held in memory only, except edits, which this
install keeps as unsaved edits.

What a reader shows comes from the files in the folder, so a restore from a backup, or a sync
still delivering files, changes what it shows at the next read. Another writer's file that
cannot be read, as one a sync client keeps only online, counts as not delivered yet.

## Changes made outside drawbar

A rescan lists every file by name, length and time, and reads a file's identity
only where that decides which file is an entity's, so an asset renamed or moved
outside drawbar keeps its tags, its links and its origin
([Binding](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#binding)).
A file with no entity is known by its path alone, so its rename reads as one file gone and
another arrived.

Where several files could each be an entity's moved file, or one file several entities', none
is bound, and drawbar says so once in the activity log.

A file that is gone, and that no new file matches, leaves the list if it held nothing
precious. One with tags, an unsaved edit, a slot it came off or a place in the send queue
stays, marked missing, and saving it writes the file anew.

A file changed on disk under an unsaved edit becomes the new baseline, and the
edit stays over it. The user then chooses which to keep
([Resolving conflicting edits](../drawbar/recovery.md#an-edit-was-lost-or-two-copies-disagree)).
A send waits for its rescan, and goes
ahead only if nothing it would send changed on disk.

## Kept apart

**Kept apart** lists what toshokan cannot place in a writer's single history: the branches of
a history that two installs went on from, each from one copy of drawbar's own data, and
entries whose predecessor has not synced yet.
[Kept apart](../drawbar/recovery.md#kept-apart) says what the user does, and
[Runs](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#runs) how
toshokan finds them.

## In the browser

The library is kept by a dedicated worker, started from drawbar's own bundle.
It runs the same code as the desktop's backend thread, over toshokan's browser
executor: sync access handles in the private file system, and writable streams
in a picked folder. The page reads files itself, from the folder's handles,
so a file's bytes cross to the worker only to be written.

Other differences:

- A picked folder may be written by other programs. It is also rescanned when
  its tab is shown or focused, every minute while it is in view, and where
  Chromium's `FileSystemObserver` reports a change.
- A browser's rename can replace a file another program makes at the
  destination between toshokan's check that it is free and the move.
- Where a browser cannot rename files in a picked folder, every move copies the
  file and removes the old one.
- A folder handle can be kept only in IndexedDB, and it comes back without its
  permission. The browser asks again when the folder is reopened.
- The first write asks the browser to keep the storage
  (`navigator.storage.persist()`). Where the browser gives the page no storage,
  the library lasts until the tab closes.
- **Export library** is a ZIP of every file of the folder, `.drawbar/library/`
  among them, but not `.drawbar/local/` or Chromium's `.crswap` files
  (`store/copy.rs`, `store/web.rs`). **Import library…** refuses unless the folder
  holds no file outside `.drawbar/local/`, and takes back what it wrote if any
  entry fails. The library then opens as a new writer over the copied history.

[Browsers](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#browsers)
has what each browser can do.

## How reads stay cheap

Opening reads the logs and shows the assets they name, with their tags, at once.
A scan of every file follows. It costs one listing request per folder, and a
file's kind comes from its extension, so the scan reads no file's contents
except for an identity it needs.

A listed asset holds only its name, length and time until something needs its
contents. drawbar reads it when an act needs it, a tab shows it, the user
selects it, or its row is drawn with nothing known of it, most needed first.
After the listing, files with tags or a slot they came off are also read in the
background, so they match their slots on the instrument before anything shows
them.

A WAV's row needs nothing but its name. As a library opens, drawbar reads each WAV's headers
and settings in the background, not its audio, to find the sessions. It reads a whole WAV only
when it is opened, acted on or built from, or for its identity when it is first tagged. When a
tagged file has gone missing, toshokan reads every file of the same length whose identity it
does not know yet, to find where it moved.

A piano library or sample instrument is never held whole. It rests in its file,
indexed and read by range ([Large libraries](file-formats.md#large-libraries)).
A send reads it a transfer chunk at a time.

The assets hold at most 1 GiB of a library's files whole, and a resting file
counts for nothing. When a read would not fit, drawbar lets go of clean assets,
least recently needed first, and keeps a summary of each for its row. A view, an
unsaved asset, and one open, selected or waiting to be sent are never let go of.
