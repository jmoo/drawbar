# Library data model

drawbar keeps This computer as a folder of real files, so the folder can be
synced. This page describes what is stored where, how a change is made, and how
drawbar stays in step with sync and with other programs. What a user sees of it
is on [Back up or move your library](../drawbar/backup.md) and
[Recover files and edits](../drawbar/recovery.md).

The code is in `crates/drawbar/src`: `store/` holds the library on disk,
`workspace.rs` the assets in memory, and `ondisk.rs` the files read by range.
Every change to the files, and everything drawbar keeps about them, goes
through [toshokan](https://github.com/jmoo/drawbar/tree/master/crates/toshokan),
whose crate documentation says what it guarantees when sync goes wrong. Its
[protocol](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md)
has the rules this page relies on, and its
[format](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/format.md)
the bytes.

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
paths are on [Back up or move your library](../drawbar/backup.md#where-your-library-lives).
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
a file, and a move is a rename. Any folder can be opened as a library.

What a file cannot say lives in `.drawbar/library/`: an asset's tags, where it
came from (New, a slot, or a rescue), the slot it is linked to on each keyboard,
the WAVs a piano library was built from, and the library's list of tags. toshokan keeps these as facts about entities. An
entity exists only for a file with something to say, so a library of untouched
files keeps nothing about them.

A link names a keyboard by its model and serial number. One that reports no serial
number is named by its model and its kind, a number the instrument reports.

A link stored without a kind may be any keyboard's of its model. Once a keyboard's
slots are read, it takes each such link whose slot holds a version the link knows,
or a piano or sample of the length it knows, and the link is stored with its kind.
The others stay as they are, and so does a file kept off a keyboard.

The browser app cannot read the kind, so it uses the links of any keyboard of the
model. Where a library has links for several kinds, Sync is off there, no send is
placed, and no link is made or changed.

A link also records the checksums its file and its slot have shared, newest first.
The library keeps it as it was made under `links`, and what it holds since its file
and slot agreed again under `links agreed`. A file has one link per keyboard. Where
two drawbars each left one, every drawbar shows the same one, and the next change to
the file's link on that keyboard leaves at most one.

A piano library keeps the WAVs it was built from under `built from`, each by its
entity and its file name at the build. The entity follows the WAV through renames
and moves; the name is shown only once the WAV is gone. Building again keeps one
member for each WAV still used, adds new ones and drops the rest. A save that cannot
name every WAV it was built from is refused; the WAVs it could not name are left out,
the log says which, and the save is made again. WAVs from outside the library are
not listed.

toshokan binds each entity to its file by path. Where the file moved, it finds
the file by its identity: a BLAKE3 hash of its length and bytes. A Nord file's
identity reads only its header and its checksum, so a large piano library costs
a small read. Which extensions read that way is fixed with the format, since a
change would make every tagged file of that kind look changed outside drawbar: a
Nord format added since is read whole. [Binding](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#binding)
has the rules.

The `.drawbar` folder is made at the first change, so a folder opened and looked
at stays as it was. A scan leaves out the `.drawbar` folder and every other name that
starts with a dot.

Every name drawbar makes follows the strictest rules of macOS, Windows and
Linux, so a library can move between them. Two names in one folder collide when
they differ only in case or Unicode normalization (`store/names.rs`).

Losing `.drawbar/` loses the tags, the origins, the links, Built from and the trash
that undo needs.
Every other file stays as it was.

## What this install keeps

What only this install needs is kept in drawbar's own data, never in the
library, in a folder for each library. On the desktop that folder is named by a
hash of the library's path, so a library moved or renamed gets a new one. In the
browser it is named by the id drawbar gives a picked folder, which a folder
picked again keeps only while it is on the recent list. It holds toshokan's local
root, which names the writers this install owns and remembers the identities its
scans read. It also holds the unsaved edits, and `rescued/` for a slot's former
occupant. Losing it loses the unsaved edits and any rescued occupant not yet taken
into the library. The next change then writes as a new writer.

drawbar keeps each unsaved edit every few seconds and at exit, so a crash loses
only the edits made since the last keep. An asset's edit is kept with the
identity of the file it was made over. A view of a slot has no file, so its
edit is kept by its slot, with the hash of the bytes it was opened over. An edit
of a piano or sample instrument resting in its file is kept as the edit itself,
and made again over the file at the next open. So is the plan of a piano library
held in memory that its bytes do not hold yet, where the body it edits is the one
in its file. Each keep is a new file that never changes, and the latest keep of
an edit wins, so the windows and tabs of one install share edits without locks
(`store/unsaved.rs`). An edit kept by a later version in a form this one does not
read is reported, and stays on disk until this version keeps an edit of the same
asset. A library that cannot be written keeps its unsaved edits
the same way.

Before a write to the instrument replaces a slot's occupant, drawbar reads the
occupant into `rescued/` and puts it back if the write fails
([Writing over a slot](usb-protocol.md#writing-over-a-slot)). A file still there
once the instrument is idle, or at the next open, may be the slot's only copy.
drawbar copies it into the library under the slot's name, as a change undo does
not take back, since the copy is then the only one, and deletes it. While the
library cannot be written, the file stays where it is, and drawbar asks about it.

A rescued occupant survives a power cut only where drawbar can sync its folder
to disk: on macOS, Linux and Windows, not in the browser. In the browser,
the worker that writes the file loads from the bundle the page loaded, so after
drawbar.app is deployed again, a send that would replace an occupant can be
refused until the page is reloaded.

## The list an earlier version kept

drawbar 0.10 and earlier kept This computer in eframe's store, under
`drawbar.this_computer`, `drawbar.folders` and `drawbar.tags`: each asset's name,
origin and bytes, base64-encoded, and the folders and tags by asset id
(`store/older.rs`). At the first open of a library that may be written, once its
files are listed and no change of drawbar's own waits to be finished, drawbar
takes that list in as one intent, which no undo takes back: a directory for each
folder, a new file for each asset holding its saved bytes, its tags and its slot
origin, and the tag names. A file name is free in its folder and takes the
extension its bytes call for; bytes that do not decode are written as they are.
An unsaved edit is held over its new file and kept as any unsaved edit is.

The same intent adds the BLAKE3 hash of the three keys' text to the library's
`taken in` set, so a list is taken in once. The keys stay as they were, so
drawbar 0.10 run again finds its list, and a list it changes since has another
hash and is taken in again. `drawbar.taking_in` and `drawbar.taken_in` record
the take-in's progress in eframe's store, so that a launch that stops partway
puts the unsaved edits back at most once (`Store::take_in`). A take-in that
fails is tried again at the next launch. A key whose version line this build
does not know leaves the whole list unread.

## How a change works

Every change the user makes to the files or the facts is an intent. An intent is
one undo step, and one gesture is one intent, such as dropping ten files or
making a tag and putting it on assets. Before anything is written, toshokan
checks each file the intent touches against what drawbar last knew of it: its
identity where drawbar has read or written the file, and its length and time
otherwise.

toshokan then stages the new bytes, records the change as pending, moves the
bytes it displaces to the writer's trash, and logs what it did, so a crash or a
failed write leaves each path holding its old bytes or its new ones
([File effects and pending records](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#file-effects-and-pending-records)).
drawbar never reads a file whole to write it: a copy, or an edit
of a resting file, streams a chunk at a time.

Undo reaches only the intents made since the library was opened. It is refused where the same thing
was changed since
([Undo and redo](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#undo-and-redo)),
and where a file no longer holds what the intent left there. drawbar lets go of
a step the library refuses, so the next undo reaches the one before. A step
that fails because the folder could not be read or written, or the library is
read-only, stays, except a redo that a change made since has ended.
An intent too large for one log entry is refused before it writes anything.

The trash holds what a delete or a save displaced since the library was opened,
for undo and nothing else. After each change drawbar keeps those items, newest
first, up to 1 GiB, and empties the rest. The Edit menu stops at the first
change whose item was emptied. Closing the library empties the trash, and so
does opening one that can be written, once any unfinished change is settled
([Trash](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#trash)).

The app never waits on the disk. `Store` turns the user's changes into intents
and sends them to a backend: a thread on the desktop, a worker in the browser.
Answers come back as events, and the store projects each new view of the
library onto the workspace. A fact shows once its intent has committed.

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
failure that may mean the folder changed. A tab tells the library's other tabs
of each change it commits, and they read it at once.

Two drawbars can each make an entity of one file before either sees the other's,
as when both tag it while a sync is paused.
[Binding](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#binding)
says which keeps the file. A drawbar that can write joins each such pair: the
entity that keeps the file gains the tags, the links, Built from and the origin it
lacks, and the other is deleted. It first commits what both hold under `links agreed`
onto the one that stays, then the join, and neither is a step of Undo. A read-only drawbar
writes nothing and shows the tags of both on the file. Taking a tag off the file
takes it off both. A drawbar that writes to the deleted entity before it reads the
join shows that entity again, with no file; the next scan joins it again into the
entity its join named, where that one has the lower id. Until then, and on a drawbar
that only reads, what it holds shows on that entity.

A change another drawbar left unfinished is settled
([File effects and pending records](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#file-effects-and-pending-records)).
One this install left, after a crash or in a window since closed, is finished
without asking. One another install left is asked about: finish it, roll it
back, or leave it. One of this install's own that can no longer be finished,
since a file it moves is gone or was changed since the change checked it, is
asked about too: roll it back or leave it. Its writer stops writing, so a new
one goes on, and Undo starts again. Settling a change is no step of Undo.
drawbar asks only once the change has stood unmoved for five seconds, since a
drawbar in a browser tab may still be making it.

A library opens read-only when its folder cannot be written, when this writer's
log holds an entry of a kind or with an operation a newer build added, or when
the folder holds a newer layout of the `.drawbar` folder beside this one. What
may change between versions without that, and what may not, is in
[Compatibility](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/format.md#compatibility).
It turns read-only until it is opened again when a change it began cannot be
finished, as when another program put a file where the change puts one; opening
it again tries once more. It also turns read-only until it is opened again when
its folder keeps failing to make a write durable
([Writers](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#writers)).
Another drawbar on the folder never makes it read-only. Changes in a read-only library
are held in memory only, except edits, unsaved or saved there, which this
install's own state keeps as unsaved edits.

A reader keeps nothing between opens: what it shows comes from the files in the
folder, so a restore from a backup, or a sync still delivering files, changes
what it shows at the next read
([Recover files and edits](../drawbar/recovery.md#a-file-is-missing-or-has-lost-its-tags)).
A file of another writer that cannot be read, as one a sync client keeps only
online, counts as not delivered yet, and no unfinished change is offered to
settle until it is read. One of the reader's own writer stops the library
opening.

## Changes made outside drawbar

A rescan lists every file by name, length and time, and reads a file's identity
only where that decides which file is an entity's, so an asset renamed or moved
outside drawbar keeps its tags, its links and its origin
([Binding](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#binding)).
A file with no entity is known by its path alone, so its rename reads as one file
gone and another arrived, with nothing lost.

Where several files could each be an entity's moved file, or one file several
entities', none is bound, and drawbar says so once in the activity log.

A file that is gone, and that no new file matches, leaves the list if it held
nothing precious. One with tags, an unsaved edit, a slot it came off or a place
in the send queue stays, marked missing, and saving it writes the file anew.
After a restart, an entity with tags whose file is gone shows as a lost row
until the user forgets it.

A file changed on disk under an unsaved edit becomes the new baseline, and the
edit stays over it. The user then chooses which to keep
([Resolving conflicting edits](../drawbar/recovery.md#an-edit-was-lost-or-two-copies-disagree)).
An edit held over a resting piano or sample instrument is made again over the
new file. Where it no longer applies, it stays unsaved and refuses to be saved
until it is edited again or reverted. A send waits for its rescan, and goes
ahead only if nothing it would send changed on disk.

## Kept apart

**Kept apart** lists what toshokan cannot place in a writer's single history.
Most of it is runs: the branches of a writer's history after two installs went
on from one copy of drawbar's own data, each as a new writer. The rest is gaps,
entries whose predecessor has not synced yet, merged once it arrives, and
unplaced lines of an older copy of a log segment, as a sync client or a backup
leaves.
[Kept apart](../drawbar/recovery.md#kept-apart) says what the user sees and
does, and [Runs](https://github.com/jmoo/drawbar/blob/master/crates/toshokan/spec/protocol.md#runs)
how toshokan finds them.

## In the browser

The library is kept by a dedicated worker, started from drawbar's own bundle.
It runs the same code as the desktop's backend thread, over toshokan's browser
executor: sync access handles in the private file system, and writable streams
in a picked folder. Nothing needs shared memory, so the page needs no
cross-origin isolation. The page reads files itself, from the folder's handles,
so a file's bytes cross to the worker only to be written.

Other differences:

- A picked folder may be written by other programs. It is also rescanned when
  its tab is shown or focused, every minute while it is in view, and where
  Chromium's `FileSystemObserver` reports a change.
- A browser's rename can replace a file another program makes at the
  destination between toshokan's check that it is free and the move.
- Where a browser cannot rename files in a picked folder, every move copies the
  file and removes the old one
  ([What is supported](../getting-started/support.md#the-library-in-the-browser)).
- A folder handle can be kept only in IndexedDB, and it comes back without its
  permission. The browser asks again when the folder is chosen in **File ▸ Open
  recent**.
- The first write asks the browser to keep the storage
  (`navigator.storage.persist()`). Where the browser gives the page no storage,
  the library lasts until the tab closes.
- **Export library** is a ZIP of every file of the folder, `.drawbar/library/`
  among them, but not `.drawbar/local/` or Chromium's `.crswap` files
  (`store/copy.rs`, `store/web.rs`). **Import library…** runs in the worker before the library
  opens, refuses unless the folder holds no file outside `.drawbar/local/`, and
  takes back what it wrote if any entry fails. The library then opens as a new
  writer over the copied history, as it would over a restored backup.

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

A WAV is known from its name alone: its row needs nothing from its contents,
and it never matches a slot. So drawbar reads one only when it is opened, acted
on or built from, never for its row, a selection or the background. toshokan
reads a WAV whole for its identity when it is first tagged or built from. When a tagged file
has gone missing, toshokan reads every file of the same length whose identity
it does not know yet, to find where it moved.

A piano library or sample instrument is never held whole. It rests in its file,
indexed and read by range ([Large libraries](file-formats.md#large-libraries)).
Its checksum is checked in one streaming pass once something needs the verdict,
as opening or sending it does. A send reads it a transfer chunk at a time.

The assets hold at most 1 GiB of a library's files whole, and a resting file
counts for nothing. When a read would not fit, drawbar lets go of clean assets,
least recently needed first. An asset let go of keeps a summary of its read, so
its row still draws as it did and still matches its slot. A view, an unsaved
asset, and one open, selected or waiting to be sent are never let go of. A read
that cannot fit even then is tried again once room can be made, except a WAV's.
Any asset whose read failed is read again when it is next opened or acted on,
and a WAV also when a project that plays it is built.
