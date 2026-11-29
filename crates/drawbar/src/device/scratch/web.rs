//! The browser's files, in a folder of its private storage: the open library's own state
//! for this install, or the browser's library's where none is open. They are written by
//! drawbar's worker, since the handles that write in place exist only in a worker, and
//! read back by slices of the `File` the browser gives for them.

use std::cell::RefCell;
use std::io;
use std::rc::Rc;

use drawbar_usb::{FileSink, FileSource};
use toshokan::io::IoError;
use toshokan::web::private_dir;
use toshokan::RelPath;
use web_sys::FileSystemFileHandle;

use super::{all_taken, numbered, partial, NAMES};
use crate::store::{settle, RescueIo, Worker};

/// Where new files go, and the worker that writes there, started with the first.
#[derive(Clone, Default)]
pub struct Scratch {
    dir: Rc<RefCell<Option<RelPath>>>,
    writer: Rc<RefCell<Option<Writing>>>,
}

/// The worker that writes new files, and the folder it writes them in.
type Writing = (RelPath, Rc<Worker>);

impl Scratch {
    /// Make new files in `dir` of the private storage from now on: the open library's
    /// own state for this install, or with `None`, the browser's library's.
    pub fn keep_in(&self, dir: Option<RelPath>) {
        *self.dir.borrow_mut() = dir;
    }

    fn dir(&self) -> RelPath {
        let dir = self.dir.borrow().clone();
        dir.unwrap_or_else(|| {
            crate::store::Root::Private
                .local()
                .join(crate::store::RESCUED)
                .expect("a folder's name is one component")
        })
    }

    async fn writer(&self, dir: &RelPath) -> io::Result<Rc<Worker>> {
        if let Some((held, writer)) = &*self.writer.borrow() {
            if held == dir {
                return Ok(writer.clone());
            }
        }
        let writer = Rc::new(Worker::rescues(dir).await?);
        *self.writer.borrow_mut() = Some((dir.clone(), writer.clone()));
        Ok(writer)
    }

    /// A new file to be named `name`, never over one already there, under its partial
    /// name until [`Kept::finish`]. Every tab writes in one folder, so each holds the
    /// lock of the name it gives a file until it lets the file go.
    pub async fn create(&self, name: &str) -> io::Result<Kept> {
        let dir = self.dir();
        let writer = self.writer(&dir).await?;
        for attempt in 0..NAMES {
            let named = numbered(name, attempt);
            if !ask(&writer, RescueIo::Lock(named.clone())).await? {
                continue;
            }
            let kept = Kept {
                writer: writer.clone(),
                dir: dir.clone(),
                leaf: partial(&named),
                named,
                locked: true,
            };
            if !free(&writer, &kept.named).await? || !free(&writer, &kept.leaf).await? {
                kept.leave().await?;
                continue;
            }
            ask(&writer, RescueIo::Create(kept.leaf.clone())).await?;
            return Ok(kept);
        }
        Err(all_taken(name))
    }
}

fn failed(error: IoError) -> io::Error {
    match error {
        IoError::NotFound => io::ErrorKind::NotFound.into(),
        error => io::Error::other(error.to_string()),
    }
}

async fn ask(writer: &Worker, io: RescueIo) -> io::Result<bool> {
    writer.rescue(io).await.map_err(io::Error::other)
}

/// Whether no file is called `leaf` in the folder.
async fn free(writer: &Worker, leaf: &str) -> io::Result<bool> {
    ask(writer, RescueIo::Free(leaf.to_string())).await
}

/// One file made by [`Scratch::create`].
pub struct Kept {
    writer: Rc<Worker>,
    /// The folder of the private storage it is in.
    dir: RelPath,
    /// Its partial name until [`Kept::finish`], then its own.
    leaf: String,
    /// The name [`Kept::finish`] gives it, and of the lock that keeps another tab from
    /// deleting or taking in the file.
    named: String,
    /// Whether the lock is held.
    locked: bool,
}

impl Kept {
    /// Where the file is, in words a person can follow to it.
    pub fn place(&self) -> String {
        format!(
            "{}/{} in this browser's storage for drawbar",
            self.dir, self.leaf
        )
    }

    /// Make what was written durable.
    pub async fn close(&mut self) -> io::Result<()> {
        ask(&self.writer, RescueIo::Sync(self.leaf.clone()))
            .await
            .map(drop)
    }

    /// Give the file, closed, its own name.
    pub async fn finish(&mut self) -> io::Result<()> {
        let (from, to) = (self.leaf.clone(), self.named.clone());
        ask(&self.writer, RescueIo::Rename { from, to }).await?;
        self.leaf = self.named.clone();
        Ok(())
    }

    async fn file(&self) -> io::Result<web_sys::File> {
        let dir = private_dir(&self.dir).await.map_err(failed)?;
        let handle: FileSystemFileHandle = settle(dir.get_file_handle(&self.leaf)).await?;
        settle(handle.get_file()).await
    }

    /// The file, read from its start. It must be closed first.
    pub async fn source(&self) -> io::Result<impl FileSource> {
        Ok(crate::ondisk::Sliced::new(self.file().await?))
    }

    /// The file, as one to copy into the library from outside it. It must be closed
    /// first.
    pub async fn outside(&self) -> io::Result<crate::store::Outside> {
        self.file().await
    }

    /// Delete the file.
    pub async fn remove(self) -> io::Result<()> {
        let removed = ask(&self.writer, RescueIo::Remove(self.leaf.clone())).await;
        let left = self.leave().await;
        removed.and(left).map(drop)
    }

    /// Leave the file where it is, for any tab to take in.
    pub async fn leave(mut self) -> io::Result<()> {
        self.locked = false;
        let unlock = RescueIo::Unlock(self.named.clone());
        ask(&self.writer, unlock).await.map(drop)
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        if !self.locked {
            return;
        }
        let (writer, unlock) = (self.writer.clone(), RescueIo::Unlock(self.named.clone()));
        wasm_bindgen_futures::spawn_local(async move {
            let _ = writer.rescue(unlock).await;
        });
    }
}

impl FileSink for Kept {
    async fn write_at(&mut self, offset: u64, buf: &[u8]) -> io::Result<()> {
        let write = RescueIo::Write {
            name: self.leaf.clone(),
            offset,
            bytes: buf.to_vec(),
        };
        ask(&self.writer, write).await.map(drop)
    }
}
