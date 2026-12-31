# Copy and send sounds

Copy a sound from the keyboard to work on it on your computer, then sync it
back when you're ready. Nothing is written to the instrument until you sync, so
you can check every sound, and which way it goes, first.

## Copy a sound to this computer

1. Right-click an occupied slot and choose **Copy to this computer**, or drag
   it onto **This computer**. Select several slots to copy them together.
2. Find the copy under **This computer** and double-click it to edit.

The copy is linked to the slot it came from. Saving it writes the file and
nothing on the instrument; **Sync** writes it to that slot. Opening the slot
itself is different: **Save** there writes the slot at once. If the slot holds
another sound by then, **Save** writes nothing and the log says so.

To copy programs or songs with the sounds they depend on, [export a bundle](bundles.md).

## Sync

A file is linked to a slot once you copy it from that slot or send it there.
**Link to** and **Unlink** in a row's menu change a link. Sync compares each
linked file with its slot.

1. To put a file on a slot it isn't linked to, place it there first:

   | Start from | Do this |
   |---|---|
   | A file under **This computer** | Drag it onto a slot in the matching instrument folder. |
   | An open document | Choose **Send to…** in its header. |
   | A row in **Library** | Choose **Send to…** in its menu. |

   Choose an empty slot to keep the sound already there. **Send to…** starts on
   the slot the file came from, on a slot holding the same sound, or on an empty
   slot. A piano starts in a bank for its kind, such as **Upright**, where the
   keyboard has one. So does a piano Sync sends along with a program that plays
   it.

   The keyboard keeps one piano or sample of each name. **Send to…** starts one
   on the slot that already has its name, so a new version replaces the old one.
   It never starts on a slot holding a different name, even the slot the file
   came from. If no slot is free, the file isn't added to Sync, and the status
   line at the bottom of the window says so. To replace what a slot holds, drag
   the file onto it.
2. Click **Sync** in the top bar, or choose **Instrument ▸ Sync…**. The button
   counts the sounds that differ. drawbar reads the keyboard and lists each
   one: `↑` writes a sound to the keyboard, and `↓` brings one to this
   computer. The list opens by itself when a keyboard you connect has changes
   of its own.

   ![The top of drawbar's window with an instrument attached and This computer selected. The top bar's Sync button reads Sync 3. In the Library, Encore pad is marked !, Friday organ ↑ and Tine split ↓, each beside its slot in bank 8. Bright EQ matches its slot and Soft comp has no slot. To sync 2 and Needs attention 1 sit above the list and in the sidebar.](../assets/sync-library-light.png#gh-light-mode-only)
   ![The top of drawbar's window with an instrument attached and This computer selected. The top bar's Sync button reads Sync 3. In the Library, Encore pad is marked !, Friday organ ↑ and Tine split ↓, each beside its slot in bank 8. Bright EQ matches its slot and Soft comp has no slot. To sync 2 and Needs attention 1 sit above the list and in the sidebar.](../assets/sync-library-dark.png#gh-dark-mode-only)
3. Check each row. The lit arrow is the way it goes. Click the other arrow to
   turn it, or the lit one to leave that sound out. A `!` row has none lit
   until you pick.

   ![The Sync list for the same three programs. Encore pad, both changed, is selected with neither arrow lit, and a table beside it compares Effect 1 rate and Effect 2 rate on this computer and on the keyboard. Friday organ, newer here, has ↑ lit. Tine split, newer on the keyboard, has ↓ lit. Not now and Sync 2 are at the bottom.](../assets/sync-list-light.png#gh-light-mode-only)
   ![The Sync list for the same three programs. Encore pad, both changed, is selected with neither arrow lit, and a table beside it compares Effect 1 rate and Effect 2 rate on this computer and on the keyboard. Friday organ, newer here, has ↑ lit. Tine split, newer on the keyboard, has ↓ lit. Not now and Sync 2 are at the bottom.](../assets/sync-list-dark.png#gh-dark-mode-only)
4. Store any unsaved changes on the keyboard's panel. Writing settings or the
   slot you're playing reloads the panel, and drawbar warns you before writing
   settings.
5. Choose **Sync**.
6. Load the program on the keyboard to hear it. **Load on instrument** in a
   document's header plays the version now in the slot.

**Edit ▸ Undo** puts back a file Sync brought in. **Undo** in the activity log
does too, and puts back a link Sync moved or removed, or one drawbar made on its
own. A write to the keyboard has no undo.

If you change a file back to an earlier version and its slot still holds what
you last synced, the next Sync lights `↑` for it. If the slot has changed too,
check the row: it can light `↓` or wait for your pick. If it's the slot you put
back to an earlier version, and not the file, the row waits for your pick too.

**Edit ▸ Undo** of a file Sync brought in works the same way: the next Sync
lights `↑`, and choosing **Sync** writes your file over the keyboard's version.
That can't be undone. If you made that version on the panel, it may be the only
copy, so click `↓` to keep it.

### If you have two keyboards

Two keyboards can share a USB name, such as an Electro 7 61 and an Electro 7 HP. The
desktop app keeps separate links for each. The browser app can't tell which one is
attached, so for a library linked to both, Sync is off there and nothing can be placed
on a slot.

Other pairs look the same to drawbar, such as two of exactly the same model that
report no serial number. They share one set of links, so your files are compared
with whichever one is connected. Say you sync new versions of your programs to
one, then connect the other, which still has the old ones. The Sync list opens
by itself with no arrow lit for those programs, and nothing happens to them
until you choose.

Click `↑` to send the new version to this keyboard, or `↓` to bring the old one
back to this computer, then choose **Sync**. Each program needs its own click.
Choosing once settles it: drawbar asks again only if the file or its slot
changes, or if you connect a keyboard that still holds the other version.

## When a sync stops

If the instrument refuses a transfer, the activity log says why, and the list
opens again on what is left. A sound that changed on disk is not sent until
you have looked at it.

Disconnecting keeps the sounds you placed on a slot. Check them again after
reconnecting.
