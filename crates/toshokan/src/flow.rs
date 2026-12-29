//! Operations written as continuations: each request carries the code that
//! consumes its result, so a sequence of requests reads as a sequence.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::rc::Rc;

use crate::env::Identify;
use crate::error::{Error, Result};
use crate::ids::Identity;
use crate::io::{
    DirEntry, Io, IoError, IoResult, Kind, Lock, Meta, Operation, Range, Reply, Root, Step, Task,
    CHUNK,
};
use crate::path::RelPath;

type Then<'a, T> = Box<dyn FnOnce(IoResult) -> Flow<'a, T> + 'a>;

/// A request and what follows it, or the result.
pub(crate) enum Flow<'a, T> {
    Io(Io, Then<'a, T>),
    Done(T),
}

pub(crate) type Fallible<'a, T> = Flow<'a, Result<T>>;

/// The files that could not be read, with why.
pub(crate) type Unread = Vec<(RelPath, Error)>;

impl<'a, T: 'a> Flow<'a, T> {
    pub(crate) fn io(io: Io, then: impl FnOnce(IoResult) -> Self + 'a) -> Self {
        Self::Io(io, Box::new(then))
    }

    pub(crate) fn then<U: 'a>(self, next: impl FnOnce(T) -> Flow<'a, U> + 'a) -> Flow<'a, U> {
        match self {
            Self::Done(value) => next(value),
            Self::Io(io, then) => Flow::Io(io, Box::new(move |result| then(result).then(next))),
        }
    }

    pub(crate) fn task(self) -> Task<'a, T> {
        Task::new(Running::Ready(self))
    }
}

impl<'a, T: 'a> Flow<'a, Result<T>> {
    /// Continues with the value, or ends with the error.
    pub(crate) fn and_then<U: 'a>(
        self,
        next: impl FnOnce(T) -> Fallible<'a, U> + 'a,
    ) -> Fallible<'a, U> {
        self.then(|result| match result {
            Ok(value) => next(value),
            Err(error) => Flow::Done(Err(error)),
        })
    }

    pub(crate) fn map_ok<U: 'a>(self, f: impl FnOnce(T) -> U + 'a) -> Fallible<'a, U> {
        self.and_then(|value| ok(f(value)))
    }
}

pub(crate) fn ok<'a, T>(value: T) -> Fallible<'a, T> {
    Flow::Done(Ok(value))
}

/// Runs a task as part of a flow.
pub(crate) fn run<'a, T: 'a>(task: Task<'a, T>) -> Flow<'a, T> {
    drive(task, None)
}

fn drive<'a, T: 'a>(mut task: Task<'a, T>, result: Option<IoResult>) -> Flow<'a, T> {
    match task.resume(result) {
        Step::Done(value) => Flow::Done(value),
        Step::Io(io) => Flow::io(io, move |result| drive(task, Some(result))),
    }
}

enum Running<'a, T> {
    Ready(Flow<'a, T>),
    Waiting(Then<'a, T>),
    Finished,
}

impl<T> Operation for Running<'_, T> {
    type Output = T;

    fn resume(&mut self, result: Option<IoResult>) -> Step<T> {
        let flow = match (std::mem::replace(self, Self::Finished), result) {
            (Self::Ready(flow), None) => flow,
            (Self::Waiting(then), Some(result)) => then(result),
            _ => panic!("an operation was resumed out of turn"),
        };
        match flow {
            Flow::Io(io, then) => {
                *self = Self::Waiting(then);
                Step::Io(io)
            }
            Flow::Done(value) => Step::Done(value),
        }
    }
}

/// Folds `items` in order. Items that make no request do not deepen the stack.
pub(crate) fn fold<'a, I, A, F>(mut items: I, mut acc: A, mut f: F) -> Fallible<'a, A>
where
    I: Iterator + 'a,
    A: 'a,
    F: FnMut(A, I::Item) -> Fallible<'a, A> + 'a,
{
    loop {
        let Some(item) = items.next() else {
            return ok(acc);
        };
        match f(acc, item) {
            Flow::Done(Ok(next)) => acc = next,
            Flow::Done(Err(error)) => return Flow::Done(Err(error)),
            flow => return flow.and_then(move |acc| fold(items, acc, f)),
        }
    }
}

pub(crate) fn each<'a, I, F>(items: I, mut f: F) -> Fallible<'a, ()>
where
    I: Iterator + 'a,
    F: FnMut(I::Item) -> Fallible<'a, ()> + 'a,
{
    fold(items, (), move |(), item| f(item))
}

/// `io` with its result as it came.
pub(crate) fn attempt<'a>(io: Io) -> Flow<'a, IoResult> {
    Flow::io(io, Flow::Done)
}

fn ask<'a, T: 'a>(io: Io, pick: fn(Reply) -> Option<T>) -> Fallible<'a, T> {
    let (root, path) = (io.root(), io.path().clone());
    Flow::io(io, move |result| {
        let picked = result.and_then(|reply| {
            pick(reply).ok_or_else(|| IoError::Other("the backend gave the wrong reply".into()))
        });
        Flow::Done(picked.map_err(|error| Error::Io { root, path, error }))
    })
}

/// A mutating request, failing the flow with its error.
pub(crate) fn act<'a>(io: Io) -> Fallible<'a, ()> {
    ask(io, |reply| matches!(reply, Reply::Done).then_some(()))
}

pub(crate) fn stat<'a>(root: Root, path: &RelPath) -> Fallible<'a, Option<Meta>> {
    let io = Io::Stat {
        root,
        path: path.clone(),
    };
    ask(io, |reply| match reply {
        Reply::Stat(meta) => Some(meta),
        _ => None,
    })
}

/// Whether every name of `path`, which is there, is spelled as its directory lists it:
/// a volume that ignores case finds a file by another spelling of its name too.
pub(crate) fn spelled<'a>(root: Root, path: RelPath) -> Fallible<'a, bool> {
    spelled_in(root, path, Listings::default()).map_ok(|(exactly, _)| exactly)
}

/// The names each directory listed so far holds.
pub(crate) type Listings = BTreeMap<RelPath, BTreeSet<String>>;

/// [`spelled`], listing only the directories `listings` does not hold, with
/// `listings` given back holding them too.
pub(crate) fn spelled_in<'a>(
    root: Root,
    path: RelPath,
    listings: Listings,
) -> Fallible<'a, (bool, Listings)> {
    let prefixes: Vec<RelPath> = std::iter::successors(Some(path), RelPath::parent)
        .take_while(|prefix| !prefix.is_root())
        .collect();
    fold(
        prefixes.into_iter(),
        (true, listings),
        move |(exactly, mut listings), prefix| {
            let parent = prefix.parent().expect("a name has a directory");
            let name = prefix.name().expect("a prefix is not the root").to_owned();
            if !exactly {
                return ok((false, listings));
            }
            if let Some(names) = listings.get(&parent) {
                return ok((names.contains(&name), listings));
            }
            list(root, &parent).map_ok(move |entries| {
                let names: BTreeSet<String> = entries.into_iter().map(|entry| entry.name).collect();
                let exactly = names.contains(&name);
                listings.insert(parent, names);
                (exactly, listings)
            })
        },
    )
}

pub(crate) fn read<'a>(root: Root, path: &RelPath, range: Range) -> Fallible<'a, Vec<u8>> {
    let io = Io::Read {
        root,
        path: path.clone(),
        range,
    };
    ask(io, |reply| match reply {
        Reply::Bytes(bytes) => Some(bytes),
        _ => None,
    })
}

/// A directory's entries; none when it does not exist.
pub(crate) fn list<'a>(root: Root, dir: &RelPath) -> Fallible<'a, Vec<DirEntry>> {
    list_there(root, dir).map_ok(Option::unwrap_or_default)
}

/// A directory's entries; `None` when it does not exist.
pub(crate) fn list_there<'a>(root: Root, dir: &RelPath) -> Fallible<'a, Option<Vec<DirEntry>>> {
    let failed = Io::List {
        root,
        dir: dir.clone(),
    };
    attempt(failed.clone()).then(move |result| match result {
        Ok(Reply::Listed(entries)) => ok(Some(entries)),
        Err(IoError::NotFound) => ok(None),
        Err(error) => Flow::Done(Err(failed.failed(error))),
        Ok(_) => Flow::Done(Err(
            failed.failed(IoError::Other("the backend gave the wrong reply".into()))
        )),
    })
}

/// A directory's entries with what is at each; none when it does not exist.
pub(crate) fn list_stat<'a>(root: Root, dir: &RelPath) -> Fallible<'a, Vec<(String, Meta)>> {
    let failed = Io::ListStat {
        root,
        dir: dir.clone(),
    };
    attempt(failed.clone()).then(move |result| match result {
        Ok(Reply::ListedStat(entries)) => ok(entries),
        Err(IoError::NotFound) => ok(Vec::new()),
        Err(error) => Flow::Done(Err(failed.failed(error))),
        Ok(_) => Flow::Done(Err(
            failed.failed(IoError::Other("the backend gave the wrong reply".into()))
        )),
    })
}

/// The most bytes one [`Io::ReadMany`] asks for, unless one read alone asks for
/// more.
const MANY: u64 = 64 * CHUNK;

/// The most bytes one read of a long file asks for: what a browser's page copies
/// from its worker at once.
const PIECE: u64 = 16 * CHUNK;

/// The bytes of each of `reads`, in order; `None` where no file is there, and the
/// error of each read that failed in its place. The reads go in as few
/// [`Io::ReadMany`] requests as [`MANY`] allows.
pub(crate) fn read_each<'a>(
    root: Root,
    reads: Vec<(RelPath, Range)>,
) -> Fallible<'a, Vec<Result<Option<Vec<u8>>>>> {
    let mut batches: Vec<Vec<(RelPath, Range)>> = Vec::new();
    let mut asked = 0u64;
    for read in reads {
        let len = read.1.len;
        match batches.last_mut() {
            Some(batch) if asked.saturating_add(len) <= MANY => {
                asked += len;
                batch.push(read);
            }
            _ => {
                asked = len;
                batches.push(vec![read]);
            }
        }
    }
    fold(batches.into_iter(), Vec::new(), move |mut all, reads| {
        let paths: Vec<RelPath> = reads.iter().map(|(path, _)| path.clone()).collect();
        let io = Io::ReadMany { root, reads };
        attempt(io.clone()).then(move |result| {
            let read = match result {
                Ok(Reply::ReadMany(read)) if read.len() == paths.len() => read,
                Ok(_) => {
                    let wrong = IoError::Other("the backend gave the wrong reply".into());
                    return Flow::Done(Err(io.failed(wrong)));
                }
                Err(error) => return Flow::Done(Err(io.failed(error))),
            };
            let read = paths.into_iter().zip(read).map(|(path, read)| match read {
                Ok(bytes) => Ok(Some(bytes)),
                Err(IoError::NotFound) => Ok(None),
                Err(error) => Err(Error::Io { root, path, error }),
            });
            all.extend(read);
            ok(all)
        })
    })
}

pub(crate) fn sync<'a>(root: Root, path: &RelPath) -> Fallible<'a, ()> {
    act(Io::Sync {
        root,
        path: path.clone(),
    })
}

/// Syncs the directory holding `path`.
pub(crate) fn sync_parent<'a>(root: Root, path: &RelPath) -> Fallible<'a, ()> {
    sync(root, &path.parent().unwrap_or_default())
}

/// Moves `from` to `to`, where nothing is, and makes both directories durable,
/// the destination's first, so the source's name is gone only once the
/// destination's is durable. `to` is checked first, so a backend whose renames
/// may replace replaces only what appears between the check and the rename.
pub(crate) fn rename<'a>(root: Root, from: &RelPath, to: &RelPath) -> Fallible<'a, ()> {
    rename_all(root, vec![(from.clone(), to.clone())])
}

/// Moves each of `moves` as [`rename`] does, all of them out of one directory and
/// into one directory, then syncs the destination's directory and the source's
/// once for all of them. A move that fails stops the rest and fails the run, once
/// the moves before it are synced.
pub(crate) fn rename_all<'a>(root: Root, moves: Vec<(RelPath, RelPath)>) -> Fallible<'a, ()> {
    let Some((from, to)) = moves.first() else {
        return ok(());
    };
    let from_dir = from.parent().unwrap_or_default();
    let to_dir = to.parent().unwrap_or_default();
    ensure_dir(root, &to_dir)
        .and_then(move |()| {
            fold(
                moves.into_iter(),
                (0, None),
                move |(moved, failed): (usize, Option<Error>), (from, to)| {
                    if failed.is_some() {
                        return ok((moved, failed));
                    }
                    move_to_absent(root, from, to).then(move |result| match result {
                        Ok(()) => ok((moved + 1, None)),
                        Err(error) => ok((moved, Some(error))),
                    })
                },
            )
        })
        .and_then(move |(moved, failed)| {
            let synced = match moved {
                0 => ok(()),
                _ => sync(root, &to_dir).and_then(move |()| match from_dir == to_dir {
                    true => ok(()),
                    false => sync(root, &from_dir),
                }),
            };
            synced.and_then(move |()| Flow::Done(failed.map_or(Ok(()), Err)))
        })
}

fn move_to_absent<'a>(root: Root, from: RelPath, to: RelPath) -> Fallible<'a, ()> {
    stat(root, &to).and_then(move |found| {
        let io = Io::Rename { root, from, to };
        match found {
            Some(_) => Flow::Done(Err(io.failed(IoError::AlreadyExists))),
            None => act(io),
        }
    })
}

/// Removes the file at `path` and makes that durable; nothing there is success.
pub(crate) fn remove<'a>(root: Root, path: &RelPath) -> Fallible<'a, ()> {
    let io = Io::Remove {
        root,
        path: path.clone(),
    };
    let parent = path.clone();
    attempt(io.clone()).then(move |result| match result {
        Ok(_) => sync_parent(root, &parent),
        Err(IoError::NotFound) => ok(()),
        Err(error) => Flow::Done(Err(io.failed(error))),
    })
}

/// Makes `dir` exist durably: creates what is missing of it and syncs the
/// directory holding each name it created. A directory already there costs one
/// request.
pub(crate) fn ensure_dir<'a>(root: Root, dir: &RelPath) -> Fallible<'a, ()> {
    let whole = dir.clone();
    stat(root, dir).and_then(move |meta| match meta.map(|meta| meta.kind) {
        Some(Kind::Directory) => ok(()),
        _ => make_missing(root, &whole),
    })
}

/// [`ensure_dir`] once `dir` is not a directory: looks for the first missing
/// name from the top.
fn make_missing<'a>(root: Root, dir: &RelPath) -> Fallible<'a, ()> {
    let mut chain: Vec<RelPath> =
        std::iter::successors(Some(dir.clone()), RelPath::parent).collect();
    chain.reverse();
    let probe = chain.clone();
    fold(
        probe.into_iter().enumerate(),
        None,
        move |missing, (i, path)| {
            if missing.is_some() {
                return ok(missing);
            }
            stat(root, &path).and_then(move |meta| match meta.map(|meta| meta.kind) {
                Some(Kind::Directory) => ok(None),
                Some(Kind::File) => Flow::Done(Err(Error::Io {
                    root,
                    path,
                    error: IoError::NotDirectory,
                })),
                None => ok(Some(i)),
            })
        },
    )
    .and_then(move |missing| {
        let Some(first) = missing else {
            return ok(());
        };
        let dir = chain.last().cloned().unwrap_or_default();
        let named = chain[first.saturating_sub(1)..chain.len() - 1].to_vec();
        act(Io::MakeDir { root, path: dir })
            .and_then(move |()| each(named.into_iter(), move |parent| sync(root, &parent)))
    })
}

/// Whether a file stands at `dir` or where a directory holding it would be, which
/// [`ensure_dir`] fails on.
pub(crate) fn obstructed<'a>(root: Root, dir: &RelPath) -> Fallible<'a, bool> {
    let mut chain: Vec<RelPath> =
        std::iter::successors(Some(dir.clone()), RelPath::parent).collect();
    chain.reverse();
    fold(chain.into_iter(), None, move |found, path| match found {
        Some(_) => ok(found),
        None => stat(root, &path).map_ok(|meta| match meta.map(|meta| meta.kind) {
            Some(Kind::Directory) => None,
            Some(Kind::File) => Some(true),
            None => Some(false),
        }),
    })
    .map_ok(|found| found == Some(true))
}

/// A removal of something that may already be gone, without syncing.
pub(crate) fn remove_if_present<'a>(root: Root, path: RelPath) -> Fallible<'a, ()> {
    let io = Io::Remove { root, path };
    attempt(io.clone()).then(move |result| match result {
        Ok(_) | Err(IoError::NotFound) => ok(()),
        Err(error) => Flow::Done(Err(io.failed(error))),
    })
}

/// The bytes of `range`; `None` when the file is not there.
pub(crate) fn read_present<'a>(
    root: Root,
    path: &RelPath,
    range: Range,
) -> Fallible<'a, Option<Vec<u8>>> {
    let io = Io::Read {
        root,
        path: path.clone(),
        range,
    };
    attempt(io.clone()).then(move |result| match result {
        Ok(Reply::Bytes(bytes)) => ok(Some(bytes)),
        Err(IoError::NotFound) => ok(None),
        Err(error) => Flow::Done(Err(io.failed(error))),
        Ok(_) => Flow::Done(Err(
            io.failed(IoError::Other("the backend gave the wrong reply".into()))
        )),
    })
}

/// At most `max` bytes of a file from its start; `None` when no file is there.
/// A long file is read [`PIECE`] bytes at a time, so no one reply is larger.
pub(crate) fn read_file<'a>(root: Root, path: &RelPath, max: u64) -> Fallible<'a, Option<Vec<u8>>> {
    let path = path.clone();
    stat(root, &path).and_then(move |meta| {
        let Some(meta) = meta.filter(|meta| meta.kind == Kind::File) else {
            return ok(None);
        };
        let len = meta.len.min(max);
        let pieces = (0..len.div_ceil(PIECE).max(1)).map(move |i| Range {
            offset: i * PIECE,
            len: PIECE.min(len - i * PIECE),
        });
        let start = Some(Vec::with_capacity(usize::try_from(len).unwrap_or_default()));
        fold(pieces, start, move |read, range| {
            let Some(mut read) = read else {
                return ok(None);
            };
            read_present(root, &path, range).map_ok(move |piece| {
                let piece = piece?;
                read.extend_from_slice(&piece);
                Some(read)
            })
        })
    })
}

pub(crate) fn lock<'a>(name: RelPath) -> Fallible<'a, Lock> {
    ask(Io::Lock { name }, |reply| match reply {
        Reply::Lock(lock) => Some(lock),
        _ => None,
    })
}

/// The sibling a replacement of `path` is staged in.
pub(crate) fn staged(path: &RelPath) -> RelPath {
    let parent = path.parent().expect("a replaced file has a parent");
    let name = path.name().expect("a replaced file has a name");
    parent
        .join(&format!("{name}.next"))
        .expect("a name with a suffix is one component")
}

/// Replaces the file at `path` with `bytes` without a window in which neither
/// the old nor the new bytes are durable: the new bytes are staged beside it and
/// synced first. [`read_replaced`] reads what this leaves after any crash.
pub(crate) fn replace<'a>(root: Root, path: RelPath, bytes: Vec<u8>) -> Fallible<'a, ()> {
    let next = staged(&path);
    let dir = path.parent().expect("a replaced file has a parent");
    remove_if_present(root, next.clone())
        .and_then({
            let next = next.clone();
            move |()| {
                act(Io::Create {
                    root,
                    path: next,
                    bytes,
                })
            }
        })
        .and_then({
            let next = next.clone();
            move |()| sync(root, &next)
        })
        .and_then({
            let path = path.clone();
            move |()| remove_if_present(root, path)
        })
        .and_then(move |()| {
            act(Io::Rename {
                root,
                from: next,
                to: path,
            })
        })
        .and_then(move |()| sync(root, &dir))
}

/// The bytes [`replace`] last wrote at `path`; `None` when it never did.
pub(crate) fn read_replaced<'a>(root: Root, path: RelPath) -> Fallible<'a, Option<Vec<u8>>> {
    let next = staged(&path);
    read_file(root, &path, u64::MAX).and_then(move |bytes| match bytes {
        Some(bytes) => ok(Some(bytes)),
        None => read_file(root, &next, u64::MAX),
    })
}

/// The whole file at `path`, refusing one longer than `max`.
pub(crate) fn read_all<'a>(root: Root, path: &RelPath, max: u64) -> Fallible<'a, Vec<u8>> {
    let path = path.clone();
    stat(root, &path).and_then(move |meta| {
        let error = |error| {
            Flow::Done(Err(Error::Io {
                root,
                path: path.clone(),
                error,
            }))
        };
        match meta {
            None => error(IoError::NotFound),
            Some(Meta {
                kind: Kind::Directory,
                ..
            }) => error(IoError::IsDirectory),
            Some(Meta { len, .. }) if len > max => error(IoError::Other(format!(
                "the file is longer than {max} bytes"
            ))),
            Some(Meta { len, .. }) => {
                read_ranges(root, path.clone(), chunks(len)).map_ok(|parts| parts.concat())
            }
        }
    })
}

/// Copies the file `from` to a new file `to`, a chunk at a time, and gives the
/// source as it was copied. Something at `to` refuses it. A source that changes
/// while it is copied fails the copy, and so does a copy whose length is not the
/// source's once written, as where a backend lands writes later and then fails
/// to. A copy that fails once `to` is made removes it.
pub(crate) fn copy<'a>(root: Root, from: &RelPath, to: &RelPath) -> Fallible<'a, Meta> {
    let (from, to) = (from.clone(), to.clone());
    stat(root, &from).and_then(move |meta| {
        let (source, len) = match meta {
            Some(
                source @ Meta {
                    kind: Kind::File,
                    len,
                    ..
                },
            ) => (source, len),
            found => {
                let error = match found {
                    None => IoError::NotFound,
                    Some(_) => IoError::IsDirectory,
                };
                return Flow::Done(Err(Error::Io {
                    root,
                    path: from,
                    error,
                }));
            }
        };
        let created = act(Io::Create {
            root,
            path: to.clone(),
            bytes: Vec::new(),
        });
        let made = to.clone();
        let written = to.clone();
        let copied_from = from.clone();
        created.and_then(move |()| {
            each(chunks(len).into_iter(), move |range| {
                let to = to.clone();
                let source = from.clone();
                read(root, &from, range).and_then(move |bytes| {
                    if bytes.len() as u64 != range.len {
                        return Flow::Done(Err(Error::Io {
                            root,
                            path: source,
                            error: IoError::Other("the file shrank while it was copied".into()),
                        }));
                    }
                    act(Io::Write {
                        root,
                        path: to,
                        offset: range.offset,
                        bytes,
                    })
                })
            })
            .and_then(move |()| {
                stat(root, &written).and_then(move |meta| match meta {
                    Some(Meta {
                        kind: Kind::File,
                        len: copied,
                        ..
                    }) if copied == len => ok(()),
                    _ => Flow::Done(Err(Error::Io {
                        root,
                        path: written,
                        error: IoError::Other("the copy does not hold its source's length".into()),
                    })),
                })
            })
            .and_then(move |()| unchanged(root, copied_from, source))
            .then(move |copied| match copied {
                Ok(()) => ok(source),
                Err(error) => remove_if_present(root, made).then(move |_| Flow::Done(Err(error))),
            })
        })
    })
}

/// Fails unless the file at `path` is still as `was` says.
fn unchanged<'a>(root: Root, path: RelPath, was: Meta) -> Fallible<'a, ()> {
    stat(root, &path).and_then(move |now| match now == Some(was) {
        true => ok(()),
        false => Flow::Done(Err(Error::Io {
            root,
            path,
            error: IoError::Other("the file changed while it was copied".into()),
        })),
    })
}

/// Moves the file `from` to `to`, where nothing is, without a rename: copies it a
/// chunk at a time, syncs the copy and then its directory, and only then removes
/// `from` and syncs its directory. Until then `to` may hold the start of `from`'s
/// bytes. A source that changed since the copy began stays, and its copy is
/// removed.
pub(crate) fn copy_move<'a>(root: Root, from: &RelPath, to: &RelPath) -> Fallible<'a, ()> {
    let (from, to) = (from.clone(), to.clone());
    let dir = to.parent().unwrap_or_default();
    ensure_dir(root, &dir)
        .and_then({
            let (from, to) = (from.clone(), to.clone());
            move |()| copy(root, &from, &to)
        })
        .and_then({
            let to = to.clone();
            move |source| {
                sync(root, &to).and_then(move |()| sync(root, &dir).map_ok(move |()| source))
            }
        })
        .and_then({
            let from = from.clone();
            move |source| {
                unchanged(root, from, source).then(move |checked| match checked {
                    Ok(()) => ok(()),
                    Err(error) => remove(root, &to).then(move |_| Flow::Done(Err(error))),
                })
            }
        })
        .and_then(move |()| remove(root, &from))
}

fn chunks(len: u64) -> Vec<Range> {
    (0..len.div_ceil(CHUNK))
        .map(|i| Range {
            offset: i * CHUNK,
            len: CHUNK.min(len - i * CHUNK),
        })
        .collect()
}

fn read_ranges<'a>(root: Root, path: RelPath, ranges: Vec<Range>) -> Fallible<'a, Vec<Vec<u8>>> {
    fold(ranges.into_iter(), Vec::new(), move |mut parts, range| {
        read(root, &path, range).map_ok(move |bytes| {
            parts.push(bytes);
            parts
        })
    })
}

/// A file as the app's identity function sees it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) struct Observed {
    pub len: u64,
    pub modified: Option<u64>,
    pub identity: Identity,
}

/// What is at each of `paths`: nothing, or a file and its identity, the identities
/// read together. Each file is read at the first path of its pair and identified as
/// the file at the second. A directory is an error.
pub(crate) fn observe_all<'a>(
    root: Root,
    paths: Vec<(RelPath, RelPath)>,
    identify: &Rc<dyn Identify>,
) -> Fallible<'a, Vec<Option<Observed>>> {
    let identify = Rc::clone(identify);
    fold(
        paths.into_iter(),
        Vec::new(),
        move |mut found, (path, named)| {
            stat(root, &path).and_then(move |meta| match meta {
                Some(Meta {
                    kind: Kind::Directory,
                    ..
                }) => Flow::Done(Err(Error::Io {
                    root,
                    path,
                    error: IoError::IsDirectory,
                })),
                meta => {
                    found.push((path, named, meta));
                    ok(found)
                }
            })
        },
    )
    .and_then(move |found| {
        let files = found.iter().filter_map(|(path, named, meta)| {
            Some((path.clone(), named.clone(), meta.as_ref()?.len))
        });
        identities(root, files.collect(), &identify).map_ok(move |identities| {
            let mut identities = identities.into_iter();
            found
                .into_iter()
                .map(|(_, _, meta)| {
                    let meta = meta?;
                    let identity = identities.next().expect("an identity for each file")?;
                    Some(Observed {
                        len: meta.len,
                        modified: meta.modified,
                        identity,
                    })
                })
                .collect()
        })
    })
}

/// The identity of each file of `files`, read at its first path, identified as the
/// file at its second, given its length; `None` for a file no longer there.
pub(crate) fn identities<'a>(
    root: Root,
    files: Vec<(RelPath, RelPath, u64)>,
    identify: &Rc<dyn Identify>,
) -> Fallible<'a, Vec<Option<Identity>>> {
    each_identity(root, files, identify).and_then(|each| Flow::Done(each.into_iter().collect()))
}

/// A file read at the first path and identified as the file at the second, its
/// length, and the ranges its identity is computed from.
type Planned = (RelPath, RelPath, u64, Vec<Range>);

/// As [`identities`], with the error of each file that could not be read in its
/// place. Files whose ranges come to at most [`CHUNK`] bytes are read together;
/// each larger one a [`CHUNK`] at a time, so no more than that of it is held at
/// once.
pub(crate) fn each_identity<'a>(
    root: Root,
    files: Vec<(RelPath, RelPath, u64)>,
    identify: &Rc<dyn Identify>,
) -> Fallible<'a, Vec<Result<Option<Identity>>>> {
    let mut groups: Vec<Vec<Planned>> = Vec::new();
    let mut small = true;
    for (path, named, len) in files {
        let ranges = identify.ranges(&named, len);
        let size: u64 = ranges.iter().map(|range| range.len).sum();
        let fits = size <= CHUNK;
        match groups.last_mut() {
            Some(group) if fits && small => group.push((path, named, len, ranges)),
            _ => groups.push(vec![(path, named, len, ranges)]),
        }
        small = fits;
    }
    let identify = Rc::clone(identify);
    fold(groups.into_iter(), Vec::new(), move |mut all, group| {
        let read = match group.as_slice() {
            [(_, _, _, ranges)] if ranges.iter().map(|range| range.len).sum::<u64>() > CHUNK => {
                let (path, named, len, ranges) = group.into_iter().next().expect("one file");
                streamed(root, path, &named, len, ranges, Rc::clone(&identify))
                    .map_ok(|one| vec![one])
            }
            _ => together(root, group, Rc::clone(&identify)),
        };
        read.map_ok(move |found| {
            all.extend(found);
            all
        })
    })
}

/// The identities of `files`, every range of every file read in one batch.
fn together<'a>(
    root: Root,
    files: Vec<Planned>,
    identify: Rc<dyn Identify>,
) -> Fallible<'a, Vec<Result<Option<Identity>>>> {
    let reads = files
        .iter()
        .flat_map(|(path, _, _, ranges)| ranges.iter().map(move |range| (path.clone(), *range)));
    read_each(root, reads.collect()).map_ok(move |parts| {
        let mut parts = parts.into_iter();
        files
            .into_iter()
            .map(|(_, named, len, ranges)| {
                let mut digest = Ok(Some(identify.digest(&named, len)));
                for part in parts.by_ref().take(ranges.len()) {
                    digest = match (digest, part) {
                        (Ok(Some(mut digest)), Ok(Some(part))) => {
                            digest.update(&part);
                            Ok(Some(digest))
                        }
                        (Err(error), _) | (Ok(_), Err(error)) => Err(error),
                        (Ok(_), Ok(_)) => Ok(None),
                    };
                }
                digest.map(|digest| digest.map(|digest| digest.finish()))
            })
            .collect()
    })
}

/// The identity of one file as the file at `named`, its ranges read at `path` a
/// [`CHUNK`] at a time.
fn streamed<'a>(
    root: Root,
    path: RelPath,
    named: &RelPath,
    len: u64,
    ranges: Vec<Range>,
    identify: Rc<dyn Identify>,
) -> Fallible<'a, Result<Option<Identity>>> {
    let pieces: Vec<Range> = ranges
        .into_iter()
        .flat_map(|range| {
            let pieces = range.len.div_ceil(CHUNK).max(1);
            (0..pieces).map(move |n| Range {
                offset: range.offset + n * CHUNK,
                len: CHUNK.min(range.len - n * CHUNK),
            })
        })
        .collect();
    let digest = Ok(Some(identify.digest(named, len)));
    fold(pieces.into_iter(), digest, move |digest, piece| {
        let Ok(Some(mut digest)) = digest else {
            return ok(digest);
        };
        let io = Io::Read {
            root,
            path: path.clone(),
            range: piece,
        };
        attempt(io.clone()).then(move |result| match result {
            Ok(Reply::Bytes(bytes)) => {
                digest.update(&bytes);
                ok(Ok(Some(digest)))
            }
            Err(IoError::NotFound) => ok(Ok(None)),
            Ok(_) => Flow::Done(Err(
                io.failed(IoError::Other("the backend gave the wrong reply".into()))
            )),
            Err(error) => ok(Err(io.failed(error))),
        })
    })
    .map_ok(|digest| digest.map(|digest| digest.map(|digest| digest.finish())))
}

/// What one file holds of another's bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Held {
    /// All of them, and nothing more.
    All,
    /// Fewer of them, from the start, as a copy cut short leaves.
    Start,
    Other,
}

/// What the file `to` holds of the file `from`'s bytes; [`Held::Other`] unless
/// both are files.
pub(crate) fn held<'a>(root: Root, from: &RelPath, to: &RelPath) -> Fallible<'a, Held> {
    let (from, to) = (from.clone(), to.clone());
    stat(root, &from).and_then(move |whole| {
        stat(root, &to).and_then(move |part| match (whole, part) {
            (Some(whole), Some(part))
                if whole.kind == Kind::File && part.kind == Kind::File && part.len <= whole.len =>
            {
                let held = match part.len == whole.len {
                    true => Held::All,
                    false => Held::Start,
                };
                compare(root, from, to, chunks(part.len).into()).map_ok(move |same| {
                    if same {
                        held
                    } else {
                        Held::Other
                    }
                })
            }
            _ => ok(Held::Other),
        })
    })
}

fn compare<'a>(
    root: Root,
    a: RelPath,
    b: RelPath,
    mut ranges: VecDeque<Range>,
) -> Fallible<'a, bool> {
    let Some(range) = ranges.pop_front() else {
        return ok(true);
    };
    read(root, &a, range).and_then(move |first| {
        read(root, &b, range).and_then(move |second| match first == second {
            true => compare(root, a, b, ranges),
            false => ok(false),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blocking;
    use crate::crash::Streams;
    use crate::disk::MemDisk;

    fn path(text: &str) -> RelPath {
        RelPath::new(text).unwrap()
    }

    fn run<'a, T: 'a>(disk: &MemDisk, flow: Flow<'a, T>) -> T {
        blocking::run(&mut disk.clone(), flow.task())
    }

    /// Reads every byte of a file, and tells files apart by their names as well as their
    /// contents.
    struct Whole;

    impl Identify for Whole {
        fn ranges(&self, _: &RelPath, len: u64) -> Vec<Range> {
            vec![Range { offset: 0, len }]
        }

        fn digest(&self, path: &RelPath, len: u64) -> Box<dyn crate::env::Digest> {
            let mut hasher = blake3::Hasher::new();
            hasher.update(path.as_str().as_bytes());
            hasher.update(&len.to_be_bytes());
            Box::new(crate::env::Blake3(hasher))
        }
    }

    #[test]
    fn a_file_read_a_chunk_at_a_time_is_identified_as_the_file_it_is_named() {
        let disk = MemDisk::new();
        let large: Vec<u8> = (0..(2 * CHUNK + 5)).map(|n| n as u8).collect();
        disk.perform(Io::Create {
            root: Root::Folder,
            path: path("item"),
            bytes: large.clone(),
        })
        .unwrap();
        let identify: Rc<dyn Identify> = Rc::new(Whole);
        let files = vec![(path("item"), path("big.sum"), large.len() as u64)];
        let found = run(&disk, identities(Root::Folder, files, &identify));
        assert_eq!(
            found.unwrap(),
            [Some(Whole.of_bytes(&path("big.sum"), &large))]
        );
    }

    #[test]
    fn a_large_files_identity_is_read_a_chunk_at_a_time_and_small_files_together() {
        let disk = MemDisk::new();
        let large: Vec<u8> = (0..(2 * CHUNK + 5)).map(|n| n as u8).collect();
        for (at, bytes) in [("a", &b"small"[..]), ("big", &large), ("b", b"tiny")] {
            disk.perform(Io::Create {
                root: Root::Folder,
                path: path(at),
                bytes: bytes.to_vec(),
            })
            .unwrap();
        }
        let identify: Rc<dyn Identify> = Rc::new(Whole);
        let files = vec![
            (path("a"), 5),
            (path("big"), large.len() as u64),
            (path("gone"), 3),
            (path("b"), 4),
        ];
        let files = files
            .into_iter()
            .map(|(at, len)| (at.clone(), at, len))
            .collect();
        let mut task = run_in_place(identities(Root::Folder, files, &identify).task());
        let (mut result, mut asked) = (None, Vec::new());
        let found = loop {
            match task.resume(result.take()) {
                Step::Io(io) => {
                    asked.push(match &io {
                        Io::Read { range, .. } => format!("read {}", range.len),
                        Io::ReadMany { reads, .. } => format!("many {}", reads.len()),
                        other => format!("{other:?}"),
                    });
                    result = Some(disk.perform(io));
                }
                Step::Done(found) => break found.unwrap(),
            }
        };
        let of = |at: &str, bytes: &[u8]| Some(Whole.of_bytes(&path(at), bytes));
        assert_eq!(
            found,
            [of("a", b"small"), of("big", &large), None, of("b", b"tiny")]
        );
        let chunk = format!("read {CHUNK}");
        assert_eq!(asked, ["many 1", &chunk, &chunk, "read 5", "many 2"]);
    }

    /// Reads a file's first byte and the rest as two ranges.
    struct Halves;

    impl Identify for Halves {
        fn ranges(&self, _: &RelPath, len: u64) -> Vec<Range> {
            let rest = len.saturating_sub(1);
            vec![
                Range { offset: 0, len: 1 },
                Range {
                    offset: 1,
                    len: rest,
                },
            ]
        }

        fn digest(&self, path: &RelPath, len: u64) -> Box<dyn crate::env::Digest> {
            Whole.digest(path, len)
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_gets_its_error_and_the_others_their_identities() {
        let disk = MemDisk::new();
        let large: Vec<u8> = (0..(2 * CHUNK + 5)).map(|n| n as u8).collect();
        for (at, bytes) in [("x", &b"xxxx"[..]), ("a", b"small"), ("big", &large)] {
            disk.perform(Io::Create {
                root: Root::Folder,
                path: path(at),
                bytes: bytes.to_vec(),
            })
            .unwrap();
        }
        let identify: Rc<dyn Identify> = Rc::new(Halves);
        let files = vec![
            (path("gone"), 3),
            (path("x"), 4),
            (path("a"), 5),
            (path("big"), large.len() as u64),
        ];
        let files = files
            .into_iter()
            .map(|(at, len)| (at.clone(), at, len))
            .collect();
        let unreadable = |at: &RelPath| *at == path("x") || *at == path("big");
        let mut task = run_in_place(each_identity(Root::Folder, files, &identify).task());
        let mut result = None;
        let found = loop {
            match task.resume(result.take()) {
                Step::Io(Io::Read { path, .. }) if unreadable(&path) => {
                    result = Some(Err(IoError::Denied));
                }
                Step::Io(Io::ReadMany { root, reads }) => {
                    let read = reads.iter().map(|(at, range)| match unreadable(at) {
                        true => Err(IoError::Denied),
                        false => disk.perform(Io::Read {
                            root,
                            path: at.clone(),
                            range: *range,
                        }),
                    });
                    let read = read.map(|read| match read {
                        Ok(Reply::Bytes(bytes)) => Ok(bytes),
                        Ok(other) => panic!("{other:?}"),
                        Err(error) => Err(error),
                    });
                    result = Some(Ok(Reply::ReadMany(read.collect())));
                }
                Step::Io(io) => result = Some(disk.perform(io)),
                Step::Done(found) => break found.unwrap(),
            }
        };
        let shown: Vec<String> = found
            .iter()
            .map(|found| match found {
                Ok(identity) => format!("{identity:?}"),
                Err(error) => error.to_string(),
            })
            .collect();
        let a = Halves.of_bytes(&path("a"), b"small");
        assert_eq!(
            shown,
            [
                "None".to_owned(),
                "Folder x: access to it is not allowed".to_owned(),
                format!("{:?}", Some(a)),
                "Folder big: access to it is not allowed".to_owned(),
            ]
        );
    }

    /// A task run through [`run`] inside another flow, as library operations
    /// compose.
    fn run_in_place<'a, T: 'a>(task: Task<'a, T>) -> Task<'a, T> {
        super::run(task).task()
    }

    #[test]
    fn a_directory_made_where_some_of_it_exists_survives_a_crash() {
        let disk = MemDisk::new();
        run(&disk, ensure_dir(Root::Folder, &path("a"))).unwrap();
        let before = disk.mutations();
        run(&disk, ensure_dir(Root::Folder, &path("a/b/c"))).unwrap();
        assert_eq!(
            disk.mutations() - before,
            3,
            "one request to make, two syncs"
        );
        run(&disk, ensure_dir(Root::Folder, &path("a/b/c"))).unwrap();
        assert_eq!(
            disk.mutations() - before,
            3,
            "nothing to do the second time"
        );
        let dirs = disk.restart().directories(Root::Folder);
        assert_eq!(dirs, [path("a"), path("a/b"), path("a/b/c")].into());
    }

    #[test]
    fn making_a_directory_that_is_there_asks_one_request() {
        let disk = MemDisk::new();
        run(&disk, ensure_dir(Root::Folder, &path("a/b/c"))).unwrap();
        let mut task = ensure_dir(Root::Folder, &path("a/b/c")).task();
        let (mut asked, mut result) = (Vec::new(), None);
        let done = loop {
            match task.resume(result.take()) {
                Step::Io(io) => {
                    asked.push(io.clone());
                    result = Some(disk.perform(io));
                }
                Step::Done(done) => break done,
            }
        };
        assert!(done.is_ok());
        let stat = Io::Stat {
            root: Root::Folder,
            path: path("a/b/c"),
        };
        assert_eq!(asked, [stat]);
    }

    #[test]
    fn a_file_longer_than_a_piece_is_read_whole_a_piece_at_a_time() {
        let disk = MemDisk::new();
        let long: Vec<u8> = (0..PIECE * 2 + 5).map(|i| (i % 251) as u8).collect();
        let create = Io::Create {
            root: Root::Folder,
            path: path("a"),
            bytes: long.clone(),
        };
        run(&disk, act(create)).unwrap();
        let mut reads = Vec::new();
        let mut read = run_in_place(read_file(Root::Folder, &path("a"), u64::MAX).task());
        let mut result = None;
        let bytes = loop {
            match read.resume(result.take()) {
                Step::Io(io) => {
                    if let Io::Read { range, .. } = &io {
                        reads.push(range.len);
                    }
                    result = Some(disk.perform(io));
                }
                Step::Done(bytes) => break bytes.unwrap(),
            }
        };
        assert_eq!(bytes, Some(long.clone()));
        assert_eq!(reads, [PIECE, PIECE, 5]);
        let first = run(&disk, read_file(Root::Folder, &path("a"), PIECE + 1)).unwrap();
        assert_eq!(first.as_deref(), Some(&long[..PIECE as usize + 1]));
        let none = run(&disk, read_file(Root::Folder, &path("b"), u64::MAX)).unwrap();
        assert_eq!(none, None);
    }

    #[test]
    fn files_longer_than_one_read_are_read_and_compared_whole() {
        let disk = MemDisk::new();
        let long: Vec<u8> = (0..CHUNK * 2 + 5).map(|i| i as u8).collect();
        let mut late = long.clone();
        *late.last_mut().unwrap() ^= 1;
        for (name, bytes) in [("a", &long), ("b", &long), ("c", &late)] {
            let create = Io::Create {
                root: Root::Folder,
                path: path(name),
                bytes: bytes.clone(),
            };
            run(&disk, act(create)).unwrap();
        }
        assert_eq!(
            run(&disk, read_all(Root::Folder, &path("a"), u64::MAX)).unwrap(),
            long
        );
        assert!(
            run(&disk, read_all(Root::Folder, &path("a"), CHUNK)).is_err(),
            "too long"
        );
        let held = |a: &str, b: &str| run(&disk, held(Root::Folder, &path(a), &path(b))).unwrap();
        assert_eq!(held("a", "b"), Held::All);
        assert_eq!(held("a", "c"), Held::Other);
        assert_eq!(held("a", "none"), Held::Other);
        let start = Io::Create {
            root: Root::Folder,
            path: path("start"),
            bytes: long[..CHUNK as usize + 1].to_vec(),
        };
        run(&disk, act(start)).unwrap();
        assert_eq!(held("a", "start"), Held::Start);
        assert_eq!(held("start", "a"), Held::Other, "longer than its source");
        assert_eq!(held("c", "start"), Held::Start);
    }

    #[test]
    fn a_copy_that_fails_once_it_made_its_destination_removes_it() {
        let disk = MemDisk::new();
        let bytes = vec![7; 10];
        let create = Io::Create {
            root: Root::Folder,
            path: path("a"),
            bytes,
        };
        run(&disk, act(create)).unwrap();
        disk.set_capacity(Root::Folder, Some(15));
        let copied = run(&disk, copy(Root::Folder, &path("a"), &path("b")));
        assert!(
            matches!(
                copied,
                Err(Error::Io {
                    error: IoError::NoSpace,
                    ..
                })
            ),
            "{copied:?}"
        );
        assert_eq!(
            disk.files(Root::Folder).into_keys().collect::<Vec<_>>(),
            [path("a")]
        );
    }

    #[test]
    fn a_copy_whose_writes_fail_to_land_fails_and_removes_its_destination() {
        let disk = MemDisk::new();
        let create = Io::Create {
            root: Root::Folder,
            path: path("a"),
            bytes: vec![7; 10],
        };
        run(&disk, act(create)).unwrap();
        let mut streams = Streams::new(disk.clone());
        disk.set_capacity(Root::Folder, Some(15));
        let copied = blocking::run(
            &mut streams,
            copy(Root::Folder, &path("a"), &path("b")).task(),
        );
        assert!(copied.is_err(), "a copy that never landed succeeded");
        assert_eq!(
            disk.files(Root::Folder).into_keys().collect::<Vec<_>>(),
            [path("a")]
        );
        disk.set_capacity(Root::Folder, None);
        blocking::run(
            &mut streams,
            copy(Root::Folder, &path("a"), &path("b")).task(),
        )
        .unwrap();
        assert_eq!(disk.files(Root::Folder)[&path("b")], vec![7; 10]);
    }

    #[test]
    fn a_move_by_copy_keeps_a_source_that_changes_while_it_is_copied() {
        let long: Vec<u8> = (0..2 * CHUNK + 5).map(|i| i as u8).collect();
        let first_read = Io::Read {
            root: Root::Folder,
            path: path("d/a"),
            range: Range {
                offset: 0,
                len: CHUNK,
            },
        };
        let synced = Io::Sync {
            root: Root::Folder,
            path: path("e"),
        };
        let append = Io::Append {
            root: Root::Folder,
            path: path("d/a"),
            bytes: b"more".to_vec(),
        };
        let rewrite = Io::Write {
            root: Root::Folder,
            path: path("d/a"),
            offset: 0,
            bytes: vec![0xff; 4],
        };
        let cases = [
            ("appended as it is read", first_read.clone(), append.clone()),
            ("rewritten in place as it is read", first_read, rewrite),
            ("appended while the copy is synced", synced, append),
        ];
        for (case, when, change) in cases {
            let disk = MemDisk::new();
            run(&disk, ensure_dir(Root::Folder, &path("d"))).unwrap();
            let create = Io::Create {
                root: Root::Folder,
                path: path("d/a"),
                bytes: long.clone(),
            };
            run(&disk, act(create)).unwrap();
            let mut task = run_in_place(copy_move(Root::Folder, &path("d/a"), &path("e/b")).task());
            let (mut result, mut meddled) = (None, false);
            let moved = loop {
                match task.resume(result.take()) {
                    Step::Io(io) => {
                        let now = !meddled && io == when;
                        result = Some(disk.perform(io));
                        if now {
                            disk.perform(change.clone()).unwrap();
                            meddled = true;
                        }
                    }
                    Step::Done(moved) => break moved,
                }
            };
            assert!(meddled, "{case}: the source was never changed");
            assert!(moved.is_err(), "{case}: the move succeeded");
            let files = disk.files(Root::Folder);
            assert_eq!(
                files.keys().collect::<Vec<_>>(),
                [&path("d/a")],
                "{case}: the source stays and its copy is removed"
            );
            assert_ne!(files[&path("d/a")], long, "{case}");
        }
    }

    #[test]
    fn a_move_by_copy_removes_its_source_only_once_the_copy_is_durable() {
        let setup = || {
            let disk = MemDisk::new();
            let long: Vec<u8> = (0..CHUNK + 5).map(|i| i as u8).collect();
            run(&disk, ensure_dir(Root::Folder, &path("d"))).unwrap();
            let create = Io::Create {
                root: Root::Folder,
                path: path("d/a"),
                bytes: long.clone(),
            };
            run(&disk, act(create)).unwrap();
            run(&disk, sync(Root::Folder, &path("d/a"))).unwrap();
            run(&disk, sync(Root::Folder, &path("d"))).unwrap();
            (disk, long)
        };
        let (disk, long) = setup();
        let before = disk.mutations();
        run(&disk, copy_move(Root::Folder, &path("d/a"), &path("e/b"))).unwrap();
        let operations = disk.mutations() - before;
        for after in 0..=operations {
            let (disk, _) = setup();
            disk.crash_after(after);
            let _ = run(&disk, copy_move(Root::Folder, &path("d/a"), &path("e/b")));
            let files = disk.restart().files(Root::Folder);
            let whole = |at: &str| files.get(&path(at)) == Some(&long);
            assert!(
                whole("d/a") || whole("e/b"),
                "after {after}: {:?}",
                files.keys()
            );
        }
    }
}
