# Folders, sync and backup

On the desktop your library is a folder of ordinary files. In a browser it lives in the browser's storage unless you open
a folder.

## Opening another folder

1. Choose **File ▸ Open folder…**.
2. Select the folder. Its files become **This computer**, and a save writes to the
   file in that folder.

To return to a library, choose it from **File ▸ Open recent**. A browser may ask for
access again. [Browsers that can open a folder](../getting-started/support.md#the-library-in-the-browser).

Save before you move the folder.

## Share a folder between computers

1. Save your edits, then move the [library folder](#where-your-library-lives) into a
   folder that Dropbox, OneDrive, iCloud Drive or another service syncs.
2. Make sure the service syncs the hidden `.drawbar` folder too. It holds your tags
   and slot links.
3. On each computer, choose **File ▸ Open folder…** and select that folder.

After a change on one computer, wait for the sync to finish, then return to the
drawbar window on the other. Unsaved edits stay on the computer where you made them.

A file another program writes at the same moment drawbar saves can be lost.

## Where your library lives

On the desktop, choose **File ▸ Show library folder**. Back up the whole folder,
including the hidden `.drawbar` folder. The default locations are:

| System | Library folder |
|---|---|
| macOS | `~/Library/Application Support/drawbar/library` |
| Windows | `%LOCALAPPDATA%\drawbar\library` |
| Linux | `~/.local/share/drawbar/library` |

In a browser, clearing site data deletes the library: export it first.

## Keeping a copy in the browser

1. Save the files whose names show a `*`.
2. Choose **File ▸ Export library**. Leave the library as it is until the ZIP has
   downloaded.

## Restoring a copy

1. Open drawbar in the browser you are restoring to. Its library must be empty,
   including hidden files.
2. Close other drawbar tabs in that browser.
3. Choose **File ▸ Import library…** and select the ZIP. If the import stops partway,
   import the same ZIP again.

You can also unzip the copy and [open the folder](#opening-another-folder).

## Hidden files

Files drawbar doesn't open, such as a PDF, can stay beside your sounds. To see
them, choose **View ▸ Show hidden files**.
