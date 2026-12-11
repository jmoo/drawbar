//! What the desktop build keeps when it panics: a report in drawbar's own data, never in
//! a library, which the report sheet offers to send.
//!
//! A report holds the panic's message, thread, location and backtrace, this build's
//! version and target, and the activity log's newest entries. The home folder in the
//! message, location and backtrace reads `~`. Panics at one location whose messages
//! differ only in their digits are the same panic: a repeat rewrites its report and
//! counts it.
//!
//! Only the hook writes a report. Beside it the UI thread keeps the count it offered, and
//! a report is pending while its count differs.

use std::fs;
use std::io;
use std::panic::PanicHookInfo;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError, TryLockError};

use crate::log::Log;
use crate::report::Crash;

/// The folder of drawbar's own data that holds the reports.
const FOLDER: &str = "crashes";

/// The most reports kept. The one written longest ago goes first.
const KEPT: usize = 8;

/// The most of each part a report holds, in characters. A longer part is cut, and the
/// report says so.
const MESSAGE: usize = 2_000;
const BACKTRACE: usize = 12_000;
const LOG: usize = 16_000;

/// The longest a report gets, in characters: its parts and the lines around them.
pub const LONGEST: usize = MESSAGE + BACKTRACE + LOG + 1_000;

// The collector refuses a `log` over 100,000 characters, and a sent report's `log` is a
// crash report ahead of the activity log's tail.
const _: () = assert!(LONGEST + crate::report::LOG < 100_000);

const TITLE: &str = "drawbar crash report";

static DIR: OnceLock<PathBuf> = OnceLock::new();
static HOME: OnceLock<String> = OnceLock::new();
/// The activity log's newest entries as the UI thread last saw them.
static TAIL: Mutex<String> = Mutex::new(String::new());
/// How many reports this process has written.
static WRITTEN: AtomicUsize = AtomicUsize::new(0);
/// Names each staged write of this process apart.
static STAGED: AtomicUsize = AtomicUsize::new(0);

/// A panic as a report keeps it.
#[derive(Clone, Debug)]
struct Panic {
    message: String,
    thread: String,
    location: String,
    backtrace: String,
}

impl Panic {
    fn of(info: &PanicHookInfo, home: Option<&str>) -> Panic {
        let at = info
            .location()
            .map(|at| format!("{}:{}:{}", at.file(), at.line(), at.column()))
            .unwrap_or_default();
        let backtrace = std::backtrace::Backtrace::force_capture().to_string();
        Panic {
            message: tilde(message(info), home),
            thread: thread(),
            location: tilde(&at, home),
            backtrace: tilde(&backtrace, home),
        }
    }

    /// The report's file name: one per location and message, digits aside.
    fn file(&self) -> String {
        let message = first(&self.message, MESSAGE).0;
        let same: String = message
            .chars()
            .map(|c| if c.is_ascii_digit() { '#' } else { c })
            .collect();
        format!("{:016x}.txt", fnv(&format!("{}\n{same}", self.location)))
    }
}

/// The panicking thread's name, or its id where it has none.
fn thread() -> String {
    let thread = std::thread::current();
    match thread.name() {
        Some(name) => name.to_string(),
        None => format!("{:?}", thread.id()),
    }
}

/// The panic's message, where it is text.
fn message<'a>(info: &'a PanicHookInfo) -> &'a str {
    let payload = info.payload();
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or_default()
}

/// Keep a report of each panic in drawbar's own data from now on, and go on doing what
/// the panic hook did before.
pub fn install() {
    if let Some(data) = eframe::storage_dir(crate::APP) {
        let _ = DIR.set(data.join(FOLDER));
    }
    if let Some(home) = std::env::home_dir() {
        let _ = HOME.set(home.to_string_lossy().into_owned());
    }
    hook();
}

/// ⚠️ Runs on the panicking thread, mid-panic: a panic in it aborts, and a lock it waits
/// on may be held by the frame that panicked.
fn hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous(info);
        let Some(dir) = destination() else {
            return;
        };
        let tail = match TAIL.try_lock() {
            Ok(tail) => tail.clone(),
            Err(TryLockError::Poisoned(tail)) => tail.into_inner().clone(),
            Err(TryLockError::WouldBlock) => String::new(),
        };
        let panic = Panic::of(info, HOME.get().map(String::as_str));
        if keep(&dir, &panic, &tail).is_ok() {
            WRITTEN.fetch_add(1, Ordering::Release);
        }
    }));
}

#[cfg(not(test))]
fn destination() -> Option<PathBuf> {
    DIR.get().cloned()
}

#[cfg(test)]
fn destination() -> Option<PathBuf> {
    HERE.try_with(|here| here.borrow().clone()).ok().flatten()
}

#[cfg(test)]
thread_local! {
    /// Where a test keeps this thread's reports. No test writes in drawbar's own data.
    static HERE: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Where this thread's panics are kept, for a thread it starts to keep its own there.
#[cfg(test)]
pub(crate) fn here() -> Option<PathBuf> {
    HERE.with(|here| here.borrow().clone())
}

/// Keep this thread's panics in `dir`, or none. Installs the hook once per test process:
/// for a thread with no folder it does exactly what the hook before it did.
#[cfg(test)]
pub(crate) fn keep_here(dir: Option<PathBuf>) {
    static HOOKED: std::sync::Once = std::sync::Once::new();
    HOOKED.call_once(hook);
    HERE.with(|here| *here.borrow_mut() = dir);
}

/// Write the report of `panic` in `dir`, with `tail` as the activity log's newest
/// entries, then let the oldest reports go past [`KEPT`].
fn keep(dir: &Path, panic: &Panic, tail: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(dir)?;
    let path = dir.join(panic.file());
    let count = fs::read_to_string(&path)
        .ok()
        .and_then(|before| header(&before, "count")?.parse::<u64>().ok())
        .unwrap_or(0)
        .saturating_add(1);
    replace(&path, &written(panic, tail, count))?;
    prune(dir, &path);
    Ok(path)
}

/// Write `text` at `path` whole: staged beside it, then moved into place.
fn replace(path: &Path, text: &str) -> io::Result<()> {
    let n = STAGED.fetch_add(1, Ordering::Relaxed);
    let staged = path.with_extension(format!("{}.{n}.tmp", std::process::id()));
    fs::write(&staged, text)
        .and_then(|()| fs::rename(&staged, path))
        .inspect_err(|_| {
            let _ = fs::remove_file(&staged);
        })
}

fn written(panic: &Panic, tail: &str, count: u64) -> String {
    let (message, message_cut) = first(&panic.message, MESSAGE);
    let (backtrace, backtrace_cut) = first(&panic.backtrace, BACKTRACE);
    let log = crate::report::newest(tail, LOG);
    let cut = |cut: bool, which: &str, most: usize| match cut {
        true => format!("(cut to its {which} {most} characters)\n"),
        false => String::new(),
    };
    let log = format!("{}{log}", cut(log.len() < tail.len(), "last", LOG));
    format!(
        "{TITLE}\ncount: {count}\n{LOG_BYTES}: {}\nversion: {}\ntarget: {} {}\nthread: {}\n\
         location: {}\n\nmessage:\n{message}\n{}\nbacktrace:\n{backtrace}\n{}{LOG_HEADING}{log}",
        log.len(),
        crate::sheet::VERSION,
        std::env::consts::ARCH,
        std::env::consts::OS,
        panic.thread,
        panic.location,
        cut(message_cut, "first", MESSAGE),
        cut(backtrace_cut, "first", BACKTRACE),
    )
}

/// The header that says how many bytes of the report, at its end, are the activity log.
const LOG_BYTES: &str = "log bytes";
const LOG_HEADING: &str = "\nlog:\n";

/// `text`, a report, as the sheet offers it: without [`LOG_BYTES`], and with its log apart.
fn offer(text: &str) -> Option<Crash> {
    let bytes = header(text, LOG_BYTES)?;
    let split = text.len().checked_sub(bytes.parse().ok()?)?;
    let (report, log) = (text.get(..split)?, text.get(split..)?);
    let report = report.strip_suffix(LOG_HEADING)?;
    let report = report.replacen(&format!("\n{LOG_BYTES}: {bytes}\n"), "\n", 1);
    Some(Crash {
        report,
        log: log.to_string(),
    })
}

/// Let the reports in `dir` written longest ago go, with what was offered of them, past
/// the newest [`KEPT`] and `written`.
fn prune(dir: &Path, written: &Path) {
    let mut reports: Vec<(bool, std::time::SystemTime, PathBuf)> = files(dir, REPORT)
        .filter_map(|path| Some((path == written, modified(&path)?, path)))
        .collect();
    reports.sort_by(|a, b| b.cmp(a));
    for (_, _, path) in reports.into_iter().skip(KEPT) {
        let _ = fs::remove_file(&path);
        let _ = fs::remove_file(path.with_extension(OFFERED));
    }
    let stale = |path: &Path| modified(path).and_then(|at| at.elapsed().ok()) > Some(STALE);
    for path in files(dir, "tmp").filter(|path| stale(path)) {
        let _ = fs::remove_file(path);
    }
    for path in files(dir, OFFERED).filter(|path| !path.with_extension(REPORT).exists()) {
        let _ = fs::remove_file(path);
    }
}

/// How long a staged write may stand before it counts as left behind by a write that
/// never finished.
const STALE: std::time::Duration = std::time::Duration::from_secs(60);

const REPORT: &str = "txt";
const OFFERED: &str = "offered";

/// The files in `dir` named with `extension`.
fn files(dir: &Path, extension: &'static str) -> impl Iterator<Item = PathBuf> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(move |path| path.extension().is_some_and(|ext| ext == extension))
}

fn modified(path: &Path) -> Option<std::time::SystemTime> {
    fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

/// The value of `name` among a report's lines before its first blank one, if `text` is
/// a report.
fn header<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let mut lines = text.lines();
    if lines.next() != Some(TITLE) {
        return None;
    }
    lines
        .take_while(|line| !line.is_empty())
        .find_map(|line| line.strip_prefix(name)?.strip_prefix(": "))
}

/// A report that can be offered whose count differs from the count offered of it, none
/// being 0. A count below the one offered is a report made again after it went.
struct Pending {
    at: std::time::SystemTime,
    path: PathBuf,
    count: u64,
    crash: Crash,
}

/// The reports in `dir` not yet offered at their count, newest first.
fn pending(dir: &Path) -> Vec<Pending> {
    let count = |text: &str| header(text, "count")?.parse::<u64>().ok();
    let mut pending: Vec<Pending> = files(dir, REPORT)
        .filter_map(|path| {
            let text = fs::read_to_string(&path).ok()?;
            let count = count(&text)?;
            let offered = fs::read_to_string(path.with_extension(OFFERED))
                .ok()
                .and_then(|offered| offered.trim().parse::<u64>().ok())
                .unwrap_or(0);
            (count != offered).then_some(Pending {
                at: modified(&path)?,
                crash: offer(&text)?,
                path,
                count,
            })
        })
        .collect();
    pending.sort_by(|a, b| (b.at, &b.path).cmp(&(a.at, &a.path)));
    pending
}

/// The reports the UI thread offers, and what it shares with the hook.
pub struct Watch {
    dir: Option<PathBuf>,
    /// [`WRITTEN`] when the folder was last looked in.
    seen: Option<usize>,
    /// The reports pending when the sheet opened, at the counts they had, until it closes.
    showing: Vec<(PathBuf, u64)>,
    /// [`WRITTEN`] when a sheet replaced the one that showed the reports.
    replaced: Option<usize>,
    /// Whether the report [`Watch::due`] last offered is news, not one offered again
    /// after a sheet replaced its own with nothing written since.
    news: bool,
    /// The log's length and serial when its tail was last shared.
    shared: Option<(usize, u64)>,
}

impl Watch {
    /// The reports [`install`] keeps, or none where it found no folder or never ran.
    pub fn installed() -> Watch {
        Watch::at(DIR.get().cloned())
    }

    pub(crate) fn at(dir: Option<PathBuf>) -> Watch {
        Watch {
            dir,
            seen: None,
            showing: Vec::new(),
            replaced: None,
            news: false,
            shared: None,
        }
    }

    /// The newest pending report, while none is showing: looked for once at start, again
    /// after each report this process writes, and again once a sheet that replaced the one
    /// showing the reports closes. Missing or unreadable reports are none.
    pub fn due(&mut self) -> Option<Crash> {
        if !self.showing.is_empty() {
            return None;
        }
        let written = WRITTEN.load(Ordering::Acquire);
        if self.seen == Some(written) {
            return None;
        }
        self.seen = Some(written);
        self.news = self.replaced.take() != Some(written);
        let pending = pending(self.dir.as_deref()?);
        let newest = pending.first()?.crash.clone();
        self.showing = pending.into_iter().map(|p| (p.path, p.count)).collect();
        Some(newest)
    }

    /// The sheet that offered the newest report closed, sent or not: every report pending
    /// when it opened is offered, at the count it had then.
    pub fn settle(&mut self) {
        for (path, count) in self.showing.drain(..).filter(|(path, _)| path.exists()) {
            let _ = replace(&path.with_extension(OFFERED), &count.to_string());
        }
    }

    /// A sheet that does not carry the reports took the place of the one that did: they
    /// stay pending, and are looked for again once no sheet is open.
    pub fn forget(&mut self) {
        if !self.showing.is_empty() {
            self.showing.clear();
            self.replaced = self.seen.take();
        }
    }

    pub fn news(&self) -> bool {
        self.news
    }

    /// Share the log's newest entries with the hook, when they changed.
    pub fn share(&mut self, log: &Log) {
        let now = (log.len(), log.logged());
        if self.shared == Some(now) {
            return;
        }
        self.shared = Some(now);
        let tail = log.tail(crate::report::ENTRIES);
        *TAIL.lock().unwrap_or_else(PoisonError::into_inner) = tail;
    }
}

/// The first `most` characters of `text`, and whether that cut any.
fn first(text: &str, most: usize) -> (&str, bool) {
    match text.char_indices().nth(most) {
        Some((at, _)) => (&text[..at], true),
        None => (text, false),
    }
}

/// `text` with the home folder `home` read as `~`.
fn tilde(text: &str, home: Option<&str>) -> String {
    match home {
        Some(home) if home.len() > 1 => text.replace(home, "~"),
        _ => text.to_string(),
    }
}

/// 64-bit FNV-1a, which names a report the same in every build.
fn fnv(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// Keep a report of a panic at `location` in `dir`, as the hook would.
#[cfg(test)]
pub(crate) fn kept_at(dir: &Path, location: &str) -> PathBuf {
    let panic = Panic {
        message: "made".to_string(),
        thread: "main".to_string(),
        location: location.to_string(),
        backtrace: String::new(),
    };
    keep(dir, &panic, "").expect("kept")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Temp;

    fn panic(location: &str, message: &str) -> Panic {
        Panic {
            message: message.to_string(),
            thread: "main".to_string(),
            location: location.to_string(),
            backtrace: "0: drawbar::app::update".to_string(),
        }
    }

    fn reports(dir: &Temp) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(&dir.0)
            .expect("the folder")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .to_string_lossy()
                    .into()
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_report_holds_the_panic_the_build_and_the_log() {
        let dir = Temp::new();
        let path = keep(
            &dir.0,
            &panic("drawbar/src/app.rs:1:2", "it broke"),
            "connected: Nord Electro 5D",
        )
        .expect("kept");
        let text = fs::read_to_string(path).expect("written");
        for part in [
            "count: 1\n",
            &format!("version: {}\n", crate::sheet::VERSION),
            "thread: main\n",
            "location: drawbar/src/app.rs:1:2\n",
            "message:\nit broke\n",
            "backtrace:\n0: drawbar::app::update\n",
            "log:\nconnected: Nord Electro 5D",
        ] {
            assert!(text.contains(part), "{part:?} in {text}");
        }
    }

    #[test]
    fn a_report_is_offered_with_its_log_apart_and_no_bookkeeping() {
        let dir = Temp::new();
        let tail = "opened Secret.nprog\nlog:\nmore";
        let path = keep(&dir.0, &panic("a.rs:1:1", "log:\nx"), tail).expect("kept");
        let crash = offer(&fs::read_to_string(path).expect("read")).expect("a report");
        assert_eq!(crash.log, tail);
        assert!(
            crash.report.contains("message:\nlog:\nx\n"),
            "{}",
            crash.report
        );
        assert!(!crash.report.contains("Secret"), "{}", crash.report);
        assert!(!crash.report.contains(LOG_BYTES), "{}", crash.report);
    }

    #[test]
    fn a_repeat_rewrites_its_report_and_counts_it() {
        let dir = Temp::new();
        let at = "drawbar/src/app.rs:1:2";
        keep(&dir.0, &panic(at, "index 3 of 2"), "first").expect("kept");
        let path = keep(&dir.0, &panic(at, "index 7 of 5"), "second").expect("kept");
        assert_eq!(reports(&dir).len(), 1, "{:?}", reports(&dir));
        let text = fs::read_to_string(path).expect("written");
        assert_eq!(header(&text, "count"), Some("2"));
        assert!(
            text.contains("index 7 of 5") && text.ends_with("second"),
            "{text}"
        );
    }

    #[test]
    fn another_message_or_location_is_another_report() {
        let dir = Temp::new();
        keep(&dir.0, &panic("a.rs:1:1", "lost"), "").expect("kept");
        keep(&dir.0, &panic("a.rs:1:1", "found"), "").expect("kept");
        keep(&dir.0, &panic("a.rs:2:1", "lost"), "").expect("kept");
        assert_eq!(reports(&dir).len(), 3, "{:?}", reports(&dir));
    }

    #[test]
    fn past_the_most_reports_the_one_written_longest_ago_goes() {
        let dir = Temp::new();
        let epoch = std::time::SystemTime::UNIX_EPOCH;
        let mut paths = Vec::new();
        for n in 0..KEPT {
            let path = keep(&dir.0, &panic(&format!("a.rs:{n}:1"), "x"), "").expect("kept");
            let file = fs::File::options().write(true).open(&path).expect("open");
            let at = epoch + std::time::Duration::from_secs(1_000 + n as u64);
            file.set_modified(at).expect("dated");
            paths.push(path);
        }
        let mut watch = Watch::at(Some(dir.0.clone()));
        watch.due().expect("offered");
        watch.settle();
        keep(&dir.0, &panic("b.rs:1:1", "x"), "").expect("kept");
        assert_eq!(files(&dir.0, REPORT).count(), KEPT, "{:?}", reports(&dir));
        assert!(!paths[0].exists(), "the oldest went, offered or not");
        assert!(
            !paths[0].with_extension(OFFERED).exists(),
            "with what was offered of it"
        );
        assert!(paths[1..].iter().all(|path| path.exists()), "the rest stay");
    }

    #[test]
    fn an_oversized_backtrace_message_and_log_are_cut_and_say_so() {
        let dir = Temp::new();
        let mut big = panic("a.rs:1:1", &"m".repeat(MESSAGE * 2));
        big.backtrace = "b".repeat(BACKTRACE * 3);
        let tail = format!("the oldest entry\n{}\nthe newest entry", "l".repeat(LOG));
        let text = fs::read_to_string(keep(&dir.0, &big, &tail).expect("kept")).expect("read");
        assert!(text.chars().count() <= LONGEST, "{}", text.len());
        assert!(text.contains(&format!("(cut to its first {MESSAGE} characters)")));
        assert!(text.contains(&format!("(cut to its first {BACKTRACE} characters)")));
        assert!(text.contains(&format!("(cut to its last {LOG} characters)")));
        assert!(text.ends_with("the newest entry"));
        assert!(!text.contains("the oldest entry"));
    }

    #[test]
    fn a_thread_with_no_name_is_named_by_its_id() {
        let named = std::thread::spawn(thread).join().expect("ran");
        assert!(named.starts_with("ThreadId("), "{named}");
    }

    #[test]
    fn the_home_folder_reads_as_a_tilde() {
        assert_eq!(
            tilde("at /home/pat/.cargo/x.rs", Some("/home/pat")),
            "at ~/.cargo/x.rs"
        );
        assert_eq!(tilde("at /x.rs", Some("/")), "at /x.rs");
    }

    #[test]
    fn a_report_left_last_time_is_offered_at_start_until_its_sheet_closes() {
        let dir = Temp::new();
        keep(&dir.0, &panic("a.rs:1:1", "x"), "").expect("kept");
        let mut start = Watch::at(Some(dir.0.clone()));
        let offered = start.due().expect("offered at start");
        assert!(offered.report.contains("location: a.rs:1:1"), "{offered:?}");
        assert_eq!(start.due(), None, "offered once a start");
        start.settle();
        assert_eq!(
            Watch::at(Some(dir.0.clone())).due(),
            None,
            "nor at the next"
        );
        keep(&dir.0, &panic("a.rs:1:1", "x"), "").expect("kept");
        let again = Watch::at(Some(dir.0.clone())).due().expect("a repeat");
        assert!(again.report.contains("count: 2\n"), "{again:?}");
    }

    #[test]
    fn a_repeat_while_its_sheet_is_open_is_offered_again() {
        let dir = Temp::new();
        keep(&dir.0, &panic("a.rs:1:1", "x"), "").expect("kept");
        let mut watch = Watch::at(Some(dir.0.clone()));
        watch.due().expect("offered");
        keep(&dir.0, &panic("a.rs:1:1", "x"), "").expect("kept");
        watch.settle();
        let again = Watch::at(Some(dir.0.clone())).due();
        assert!(again.is_some_and(|crash| crash.report.contains("count: 2\n")));
    }

    #[test]
    fn of_several_pending_the_newest_is_offered_and_closing_its_sheet_settles_them_all() {
        let dir = Temp::new();
        let older = keep(&dir.0, &panic("a.rs:1:1", "older"), "").expect("kept");
        let file = fs::File::options().write(true).open(&older).expect("open");
        file.set_modified(std::time::SystemTime::UNIX_EPOCH)
            .expect("dated");
        keep(&dir.0, &panic("b.rs:1:1", "newer"), "").expect("kept");
        let mut watch = Watch::at(Some(dir.0.clone()));
        let offered = watch.due().expect("offered");
        assert!(offered.report.contains("newer"), "{offered:?}");
        watch.settle();
        assert_eq!(Watch::at(Some(dir.0.clone())).due(), None);
    }

    #[test]
    fn a_staged_write_left_behind_goes_with_the_next_report() {
        let dir = Temp::new();
        let stale = dir.at("0123.tmp");
        fs::write(&stale, "half").expect("written");
        let file = fs::File::options().write(true).open(&stale).expect("open");
        file.set_modified(std::time::SystemTime::UNIX_EPOCH)
            .expect("dated");
        let orphan = dir.at("0123.offered");
        fs::write(&orphan, "1").expect("written");
        keep(&dir.0, &panic("a.rs:1:1", "x"), "").expect("kept");
        assert!(!stale.exists(), "{:?}", reports(&dir));
        assert!(!orphan.exists(), "{:?}", reports(&dir));
    }

    #[test]
    fn a_report_the_hook_writes_mid_session_is_offered_at_once() {
        let dir = Temp::new();
        let mut watch = Watch::at(Some(dir.0.clone()));
        assert_eq!(watch.due(), None, "nothing at start");
        let reports = dir.0.clone();
        let panicked = std::thread::spawn(move || {
            keep_here(Some(reports));
            panic!("made to panic mid-session");
        })
        .join();
        assert!(panicked.is_err(), "the thread panicked");
        let offered = watch.due().expect("offered at once");
        assert!(
            offered.report.contains("made to panic mid-session"),
            "{}",
            offered.report
        );
    }

    #[test]
    fn a_report_pruned_while_its_sheet_is_open_is_offered_when_it_happens_again() {
        let dir = Temp::new();
        let x = panic("x.rs:1:1", "x");
        let path = keep(&dir.0, &x, "").expect("kept");
        let file = fs::File::options().write(true).open(&path).expect("open");
        file.set_modified(std::time::SystemTime::UNIX_EPOCH)
            .expect("dated");
        let mut watch = Watch::at(Some(dir.0.clone()));
        watch.due().expect("x offered");
        for n in 0..KEPT {
            let b = keep(&dir.0, &panic(&format!("b.rs:{n}:1"), "b"), "").expect("kept");
            let file = fs::File::options().write(true).open(&b).expect("open");
            let at =
                std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1 + n as u64);
            file.set_modified(at).expect("dated");
        }
        assert!(!path.exists(), "x went");
        watch.settle();
        keep(&dir.0, &x, "").expect("kept again");
        let again = Watch::at(Some(dir.0.clone())).due().expect("offered");
        assert!(
            again.report.contains("location: x.rs:1:1"),
            "{}",
            again.report
        );
    }

    #[test]
    fn a_newest_report_that_cannot_be_offered_leaves_the_next_offered() {
        let dir = Temp::new();
        let older = keep(&dir.0, &panic("a.rs:1:1", "older"), "").expect("kept");
        let file = fs::File::options().write(true).open(&older).expect("open");
        file.set_modified(std::time::SystemTime::UNIX_EPOCH)
            .expect("dated");
        fs::write(dir.at("cut.txt"), format!("{TITLE}\ncount: 1\n")).expect("written");
        fs::write(dir.at("other.txt"), "not a report\ncount: 1\n").expect("written");
        fs::write(dir.at("garbled.txt"), [0xff, 0xfe, 0x00]).expect("written");
        let offered = Watch::at(Some(dir.0.clone())).due().expect("offered");
        assert!(offered.report.contains("older"), "{}", offered.report);
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_report_leaves_the_next_offered() {
        use std::os::unix::fs::PermissionsExt;
        let dir = Temp::new();
        let older = keep(&dir.0, &panic("a.rs:1:1", "older"), "").expect("kept");
        let file = fs::File::options().write(true).open(&older).expect("open");
        file.set_modified(std::time::SystemTime::UNIX_EPOCH)
            .expect("dated");
        let locked = keep(&dir.0, &panic("b.rs:1:1", "locked"), "").expect("kept");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).expect("locked");
        let offered = Watch::at(Some(dir.0.clone())).due().expect("offered");
        assert!(offered.report.contains("older"), "{}", offered.report);
    }

    #[test]
    fn a_missing_folder_or_one_that_is_a_file_offers_nothing() {
        let dir = Temp::new();
        assert_eq!(Watch::at(Some(dir.at("missing"))).due(), None);
        assert_eq!(Watch::at(None).due(), None);
        let file = dir.at("file");
        fs::write(&file, "").expect("written");
        assert_eq!(Watch::at(Some(file.clone())).due(), None);
        assert!(
            keep(&file, &panic("a.rs:1:1", "x"), "").is_err(),
            "nor kept"
        );
    }

    #[test]
    fn a_report_names_the_same_file_in_every_build() {
        assert_eq!(fnv(""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv("a"), 0xaf63_dc4c_8601_ec8c);
    }
}
