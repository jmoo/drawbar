//! What the keeper asks of a library's storage itself, outside toshokan's intents:
//! listings and reads of the folder, and this install's own files in the local root.

use std::io;

use toshokan::asynch::Fs;
use toshokan::io::{IoError, Kind, Meta, Range, Reply, Root};
use toshokan::{Identify as _, Identity, Io, RelPath};

use super::keys::Contents;
use super::Stat;

/// How much of a file one read asks for.
pub const CHUNK: u64 = 4 << 20;

/// `error` as the app tells it.
pub fn failed(error: IoError) -> io::Error {
    match error {
        IoError::NotFound => io::ErrorKind::NotFound.into(),
        IoError::AlreadyExists => io::ErrorKind::AlreadyExists.into(),
        IoError::Denied => io::Error::new(io::ErrorKind::PermissionDenied, error.to_string()),
        error => io::Error::other(error.to_string()),
    }
}

/// The kinds of I/O error toshokan has words of its own for, which the app says in
/// those words rather than the system's.
fn named(kind: io::ErrorKind) -> Option<IoError> {
    match kind {
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
            Some(IoError::Denied)
        }
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => Some(IoError::NoSpace),
        _ => None,
    }
}

/// What `error` says to the user: toshokan's words for a kind it names, and the error's
/// own otherwise.
pub fn said(error: &io::Error) -> String {
    named(error.kind()).map_or_else(|| error.to_string(), |named| named.to_string())
}

/// An error of `kind`, in toshokan's words where it names the kind, and in `fallback`
/// otherwise.
#[cfg(any(target_arch = "wasm32", test))]
pub fn plain(kind: io::ErrorKind, fallback: impl FnOnce() -> String) -> io::Error {
    io::Error::new(
        kind,
        named(kind).map_or_else(fallback, |named| named.to_string()),
    )
}

async fn ask<F: Fs>(fs: &F, io: Io) -> io::Result<Reply> {
    fs.perform(io).await.map_err(failed)
}

fn wrong() -> io::Error {
    io::Error::other("the storage gave the wrong reply")
}

/// What is at `path`, file or directory.
pub async fn meta<F: Fs>(fs: &F, root: Root, path: &RelPath) -> io::Result<Option<Meta>> {
    let path = path.clone();
    match ask(fs, Io::Stat { root, path }).await? {
        Reply::Stat(meta) => Ok(meta),
        _ => Err(wrong()),
    }
}

/// The file at `path` in the folder, as a listing finds it; `None` where no file is.
pub async fn stat<F: Fs>(fs: &F, path: &RelPath) -> io::Result<Option<Stat>> {
    Ok(file(meta(fs, Root::Folder, path).await?))
}

/// What a stat found, where it found a file.
pub fn file(meta: Option<Meta>) -> Option<Stat> {
    meta.filter(|meta| meta.kind == Kind::File)
        .map(|meta| Stat {
            len: meta.len,
            modified: meta.modified,
        })
}

/// At most `len` bytes of the file at `path` from `offset`.
pub async fn read<F: Fs>(fs: &F, root: Root, path: &RelPath, range: Range) -> io::Result<Vec<u8>> {
    let path = path.clone();
    match ask(fs, Io::Read { root, path, range }).await? {
        Reply::Bytes(bytes) => Ok(bytes),
        _ => Err(wrong()),
    }
}

/// The entries of the directory `dir`, each with what a stat finds.
pub async fn list<F: Fs>(fs: &F, root: Root, dir: &RelPath) -> io::Result<Vec<(String, Meta)>> {
    let dir = dir.clone();
    match ask(fs, Io::ListStat { root, dir }).await? {
        Reply::ListedStat(entries) => Ok(entries),
        _ => Err(wrong()),
    }
}

/// The identity of the folder's file at `path`, `len` bytes long, read through `read` by
/// the ranges the library takes it by.
pub async fn identity(
    path: &RelPath,
    len: u64,
    mut read: impl AsyncFnMut(Range) -> io::Result<Vec<u8>>,
) -> io::Result<Identity> {
    let mut digest = Contents.digest(path, len);
    for range in Contents.ranges(path, len) {
        let mut at = range.offset;
        let end = range.offset + range.len;
        while at < end {
            let len = CHUNK.min(end - at);
            let bytes = read(Range { offset: at, len }).await?;
            if bytes.len() as u64 != len {
                return Err(io::Error::other("the file changed while it was read"));
            }
            digest.update(&bytes);
            at += len;
        }
    }
    Ok(digest.finish())
}

/// Remove the file at `path`; none there is success.
pub async fn remove<F: Fs>(fs: &F, root: Root, path: &RelPath) -> io::Result<()> {
    let path = path.clone();
    match fs.perform(Io::Remove { root, path }).await {
        Ok(_) | Err(IoError::NotFound) => Ok(()),
        Err(error) => Err(failed(error)),
    }
}

/// Make what was written at `path` durable, where the storage can.
pub async fn sync<F: Fs>(fs: &F, root: Root, path: &RelPath) -> io::Result<()> {
    if !fs.capabilities(root).fsync {
        return Ok(());
    }
    let path = path.clone();
    ask(fs, Io::Sync { root, path }).await.map(drop)
}

/// The name [`create`] writes a file under before it moves it to its own.
pub const STAGED: &str = ".next";

/// Keep `bytes` as a new file at `path`, where nothing is: written whole under a name
/// [`STAGED`] ends, then moved to its own, so the file is whole wherever it is found.
pub async fn create<F: Fs>(fs: &F, root: Root, path: &RelPath, bytes: Vec<u8>) -> io::Result<()> {
    let dir = path.parent().expect("a file has a parent");
    let name = path.name().expect("a file has a name");
    let staged = dir
        .join(&format!("{name}{STAGED}"))
        .expect("a name with a suffix is one component");
    let made = Io::MakeDir {
        root,
        path: dir.clone(),
    };
    ask(fs, made).await?;
    let create = Io::Create {
        root,
        path: staged.clone(),
        bytes,
    };
    ask(fs, create).await?;
    sync(fs, root, &staged).await?;
    let rename = Io::Rename {
        root,
        from: staged,
        to: path.clone(),
    };
    ask(fs, rename).await?;
    sync(fs, root, &dir).await
}

/// The whole file at `path`; `None` where no file is. A file that ends before the length
/// stated for it is an [`io::ErrorKind::UnexpectedEof`].
pub async fn read_whole<F: Fs>(fs: &F, root: Root, path: &RelPath) -> io::Result<Option<Vec<u8>>> {
    let Some(meta) = meta(fs, root, path).await? else {
        return Ok(None);
    };
    if meta.kind != Kind::File {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    while (bytes.len() as u64) < meta.len {
        let offset = bytes.len() as u64;
        let len = CHUNK.min(meta.len - offset);
        let read = read(fs, root, path, Range { offset, len }).await?;
        if read.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                format!("{path} ended before the {} bytes stated for it", meta.len),
            ));
        }
        bytes.extend_from_slice(&read);
    }
    Ok(Some(bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Storage that says each file is a byte longer than it holds, as when it shrinks
    /// after it is stated.
    struct Shrinking(toshokan::MemDisk);

    impl Fs for Shrinking {
        fn capabilities(&self, root: Root) -> toshokan::io::Capabilities {
            Fs::capabilities(&self.0, root)
        }

        async fn perform(&self, io: Io) -> toshokan::io::IoResult {
            match Fs::perform(&self.0, io).await {
                Ok(Reply::Stat(Some(meta))) if meta.kind == Kind::File => {
                    let len = meta.len + 1;
                    Ok(Reply::Stat(Some(Meta { len, ..meta })))
                }
                replied => replied,
            }
        }
    }

    #[test]
    fn a_volume_that_will_not_be_written_is_said_in_toshokans_words() {
        let denied = IoError::Denied.to_string();
        for kind in [
            io::ErrorKind::PermissionDenied,
            io::ErrorKind::ReadOnlyFilesystem,
        ] {
            assert_eq!(said(&io::Error::from(kind)), denied, "{kind:?}");
        }
        let full = io::Error::from(io::ErrorKind::StorageFull);
        assert_eq!(said(&full), IoError::NoSpace.to_string());
        let other = io::Error::other("the disk went away");
        assert_eq!(said(&other), "the disk went away");
    }

    #[test]
    fn a_file_shorter_than_it_was_stated_is_not_read_as_whole() {
        let fs = Shrinking(toshokan::MemDisk::new());
        let path = RelPath::new("kept").unwrap();
        drawbar_usb::block_on(create(&fs, Root::Local, &path, b"kept".to_vec())).unwrap();
        let read = drawbar_usb::block_on(read_whole(&fs, Root::Local, &path));
        let e = read.expect_err("a short file is not whole");
        assert_eq!(e.kind(), io::ErrorKind::UnexpectedEof, "{e}");
    }
}
