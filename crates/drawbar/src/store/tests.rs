//! A library on disk, opened, edited, changed behind the app's back and opened again.
//!
//! Every test works in its own directory under the system's temp folder, never in the
//! default library.

use std::fs;

use super::exec::MOST_BYTES;
use super::*;
use crate::browser::Kind;
use crate::link::{self, standing, Keyboard, Link, Print, Spot, Standing, There};
use crate::log::Level;
use crate::testing::{Bench, Temp};
use crate::timeline::{Asked, Documents, Timeline, Went};
use crate::workspace::{Cause, Fresh, Origin, VerifyState, Working};
use drawbar_usb::{Location, ObjectClass};

mod undo_walk;
mod walk;

/// One run of the app over a library: the store, and the state it mirrors.
struct Session {
    store: Store,
    timeline: Timeline,
    bench: Bench,
}

impl Session {
    /// Open the library and read every file it lists, as if each had been looked at.
    fn open(root: &Temp) -> Session {
        let mut session = Session::listed(root);
        session.read_all();
        session
    }

    /// Open the library, and read nothing that nothing asks for.
    fn listed(root: &Temp) -> Session {
        Session::within(root, MOST_BYTES)
    }

    /// [`Session::open`], with this install's own state for the library at `local`.
    fn open_at(root: &Temp, local: &std::path::Path) -> Session {
        let mut session = Session::listed_at(root, local);
        session.read_all();
        session
    }

    /// [`Session::listed`], with this install's own state for the library at `local`.
    fn listed_at(root: &Temp, local: &std::path::Path) -> Session {
        let bench = Bench::new();
        let backend = Backend::start(&bench.ctx, root.0.clone(), local.to_path_buf());
        let mut session = Session {
            store: Store::start(backend),
            timeline: Timeline::default(),
            bench,
        };
        session.opened();
        session
    }

    /// [`Session::listed`], holding at most `budget` bytes whole.
    fn within(root: &Temp, budget: u64) -> Session {
        let bench = Bench::new();
        let mut store = Store::start(crate::testing::backend(&bench.ctx, root));
        store.budget(budget);
        let mut session = Session {
            store,
            timeline: Timeline::default(),
            bench,
        };
        session.opened();
        session
    }

    /// Ask for every file not read yet, and wait until each is read and decoded, and
    /// each left resting is checked.
    fn read_all(&mut self) {
        self.ask_all();
        let Bench { workspace, log, .. } = &mut self.bench;
        workspace.settle_files(log);
    }

    /// Ask for every file not read yet, and wait until each is read.
    fn ask_all(&mut self) {
        let workspace = &self.bench.workspace;
        let unread: Vec<u64> = workspace
            .listed()
            .filter(|entity| entity.unread())
            .map(|entity| entity.id)
            .collect();
        for id in unread {
            workspace.hurry(id);
        }
        self.answer_reads();
    }

    /// Send the reads asked for, and wait until each is answered, a read refused for room
    /// and asked again included. What they read is not decoded yet.
    fn answer_reads(&mut self) {
        loop {
            let Bench {
                workspace,
                browser,
                queue,
                log,
                ..
            } = &mut self.bench;
            self.store.ask(workspace, browser, queue, log);
            while self.bench.workspace.asking() {
                assert!(self.next(), "the read answered");
            }
            if !self.bench.workspace.wants() {
                return;
            }
        }
    }

    /// Something needs these assets now: read and decode each not read yet.
    fn read(&mut self, ids: &[u64]) {
        for id in ids {
            self.bench.workspace.hurry(*id);
        }
        self.answer_reads();
        let Bench { workspace, log, .. } = &mut self.bench;
        workspace.settle_files(log);
    }

    /// Two frames pass in which nothing needs any asset.
    fn later(&mut self) {
        let Bench { workspace, log, .. } = &mut self.bench;
        workspace.poll(log);
        workspace.poll(log);
    }

    /// The asset listed under `name`.
    fn named(&self, name: &str) -> u64 {
        let mut listed = self.bench.workspace.listed();
        listed.find(|entity| entity.name == name).expect(name).id
    }

    /// Wait for the open's answer, and for every part of its listing.
    fn opened(&mut self) {
        assert!(self.next(), "opening answered");
        while self.store.listing() || self.store.scanning() {
            assert!(self.next(), "the listing answered");
        }
        self.look_for_rescues();
    }

    /// Take in the rescues left, as a frame does while the instrument is idle.
    fn look_for_rescues(&mut self) {
        let Bench {
            workspace,
            browser,
            log,
            ..
        } = &mut self.bench;
        self.store.look_for_rescues(workspace, browser, log);
    }

    /// Fold in what the library answered, as a frame does.
    fn poll(&mut self) {
        let Bench {
            workspace,
            browser,
            queue,
            log,
            ..
        } = &mut self.bench;
        self.store
            .poll(workspace, browser, queue, &mut self.timeline, log);
    }

    fn next(&mut self) -> bool {
        let Bench {
            workspace,
            browser,
            queue,
            log,
            ..
        } = &mut self.bench;
        self.store
            .next(workspace, browser, queue, &mut self.timeline, log)
    }

    /// Wait for the answer to everything sent so far: a rescan runs after all of it.
    fn settle(&mut self) {
        self.store.rescan();
        while self.store.scanning() {
            assert!(self.next(), "the rescan answered");
        }
    }

    /// Rename a folder, and send the change without waiting for it.
    fn rename_folder(&mut self, id: u64, name: &str) {
        let name = name.into();
        self.bench
            .act(vec![crate::browser::Act::RenameFolder { id, name }]);
        let Bench {
            workspace, browser, ..
        } = &mut self.bench;
        self.store.sync(workspace, browser, Pass::Files);
    }

    /// Write everything, and wait until the disk has it.
    fn sync(&mut self) {
        let Bench {
            workspace, browser, ..
        } = &mut self.bench;
        assert!(self.store.sync(workspace, browser, Pass::Last));
        self.settle();
    }

    /// Whether the library may be let go without waiting, as a browser asks each frame.
    fn settled(&mut self) -> bool {
        let Bench {
            workspace, browser, ..
        } = &mut self.bench;
        self.store.settled(workspace, browser)
    }

    /// The window loses focus and gets it back.
    fn refocus(&mut self) {
        self.store.focus(false);
        self.store.focus(true);
        while self.store.scanning() {
            assert!(self.next(), "the rescan answered");
        }
    }

    /// Quit: everything is written first.
    fn close(mut self) {
        self.close_now();
    }

    /// Put the tag `name` on `ids` as the browser does, making it where no tag has that
    /// name, and wait until the library has committed it.
    fn tag(&mut self, ids: &[u64], name: &str) -> u64 {
        let tags = &mut self.bench.browser.tags;
        let known = tags
            .all()
            .iter()
            .find(|tag| tag.name == name)
            .map(|tag| tag.id);
        let tag = known.unwrap_or_else(|| tags.make(name).expect("a new tag"));
        let ids = ids.to_vec();
        self.bench.act(vec![crate::browser::Act::Tag { ids, tag }]);
        self.decided();
        tag
    }

    /// Send the files the workspace needs written and the changes to the facts asked for,
    /// and wait until the library has committed each.
    fn decided(&mut self) {
        loop {
            let Bench {
                workspace,
                browser,
                queue,
                log,
                ..
            } = &mut self.bench;
            self.store.sync(workspace, browser, Pass::Files);
            self.store
                .poll(workspace, browser, queue, &mut self.timeline, log);
            if !self.store.deciding() {
                return;
            }
            assert!(self.next(), "the library answered");
        }
    }

    /// The names of the tags `id` wears, sorted.
    fn worn(&self, id: u64) -> Vec<String> {
        let tags = &self.bench.browser.tags;
        let worn = tags.worn(id).iter().filter_map(|tag| tags.name_of(*tag));
        let mut worn: Vec<String> = worn.map(str::to_string).collect();
        worn.sort();
        worn
    }

    /// Undo this session's last change to the facts, and wait until it is committed.
    fn undo(&mut self) {
        self.press(false);
        self.decided();
    }

    /// Redo the change to the facts undone last, and wait until it is committed.
    fn redo(&mut self) {
        self.press(true);
        self.decided();
    }

    /// Press Undo, or Redo where `again`, as the Edit menu does, with no edit step
    /// recorded, and send what it asks of the library without waiting for it.
    fn press(&mut self, again: bool) {
        if !self.store.undoes() {
            return;
        }
        let mut documents = Unrecorded;
        let went = match again {
            false => self.timeline.undo(&mut documents),
            true => self.timeline.redo(&mut documents),
        };
        let crate::timeline::Went::Library(taken) = went else {
            return;
        };
        let refused = match again {
            false => self.store.undo(taken).err().map(Asked::Undo),
            true => self.store.redo(taken).err().map(Asked::Redo),
        };
        refused
            .into_iter()
            .for_each(|asked| self.timeline.put_back(asked));
    }

    /// What the Edit menu's Undo item says now.
    fn undo_label(&self) -> Option<String> {
        let next = self.timeline.next_undo().filter(|_| self.store.undoes())?;
        Some(format!("Undo {}", next.label()))
    }

    /// What the Edit menu's Redo item says now.
    fn redo_label(&self) -> Option<String> {
        let next = self.timeline.next_redo().filter(|_| self.store.undoes())?;
        Some(format!("Redo {}", next.label()))
    }

    /// Read what other drawbars wrote to the library since.
    fn refresh(&mut self) {
        self.store.refresh();
        while self.store.scanning() {
            assert!(self.next(), "the refresh answered");
        }
    }

    /// Rename the tag `from` to `to` as the browser does, and wait until it is committed.
    fn rename_tag(&mut self, from: &str, to: &str) {
        let tags = &self.bench.browser.tags;
        let id = tags
            .all()
            .iter()
            .find(|tag| tag.name == from)
            .expect(from)
            .id;
        let name = to.to_string();
        self.bench
            .act(vec![crate::browser::Act::RenameTag { id, name }]);
        self.decided();
    }

    fn create(&mut self) -> u64 {
        self.bench
            .workspace
            .create(Fresh::Program, &mut self.bench.log)
            .expect("a new program")
    }

    fn bytes(&self, id: u64) -> Vec<u8> {
        self.bench.workspace.get(id).expect("held").bytes.to_vec()
    }

    fn path(&self, id: u64) -> Option<String> {
        let entity = self.bench.workspace.get(id)?;
        Some(entity.path.as_ref()?.to_string())
    }

    /// One frame of the document open on `id`, and every word it painted.
    fn document(&mut self, id: u64) -> Vec<String> {
        let mut document = crate::document::Document::default();
        let Bench {
            ctx,
            workspace,
            device,
            log,
            queue,
            browser,
            builds,
            ..
        } = &mut self.bench;
        let sync = crate::bring::Rows::of(&device.state, workspace, queue);
        let input = crate::testing::screen(eframe::egui::vec2(1280.0, 720.0), Vec::new());
        let output = crate::testing::run(&ctx.clone(), input, |ctx| {
            eframe::egui::CentralPanel::default().show(ctx, |ui| {
                document.ui(
                    ui,
                    id,
                    workspace,
                    device,
                    log,
                    &crate::document::Around {
                        queue,
                        sync: &sync,
                        builds,
                        folders: &browser.folders,
                    },
                );
            });
        });
        crate::testing::words(&output)
    }

    /// The one asset the library lists.
    fn only(&self) -> u64 {
        let mut listed = self.bench.workspace.listed();
        let id = listed.next().expect("an asset is listed").id;
        assert!(listed.next().is_none(), "one asset is listed");
        id
    }

    fn said(&self, words: &str) -> usize {
        self.bench
            .log
            .iter()
            .filter(|entry| entry.text.contains(words))
            .count()
    }
}

/// The documents of a timeline that records no edit step.
struct Unrecorded;

impl Documents for Unrecorded {
    fn holds(&self, _: u64, _: &mut Working) -> bool {
        false
    }

    fn hold(&mut self, _: u64, _: &Working) -> bool {
        false
    }
}

/// A program with its gain set, so two edits of one program are two different files.
fn with_gain(bytes: &[u8], gain: &str) -> Vec<u8> {
    crate::fields::apply(bytes, &[("center_panel.gain".into(), gain.into())])
        .expect("the gain is a field")
        .1
}

#[test]
fn a_new_asset_is_a_file_that_comes_back_with_its_tags() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    let id = first.create();
    first.tag(&[id], "Sunday");
    let bytes = first.bytes(id);
    first.close();
    assert_eq!(root.read("untitled.ne5p"), bytes, "the file is the asset");

    let second = Session::open(&root);
    let id = second.named("untitled.ne5p");
    let entity = second.bench.workspace.get(id).expect("the asset");
    assert_eq!(entity.bytes, bytes);
    assert!(!entity.is_unsaved());
    let tags = &second.bench.browser.tags;
    let worn: Vec<&str> = tags
        .worn(id)
        .iter()
        .filter_map(|tag| tags.name_of(*tag))
        .collect();
    assert_eq!(worn, ["Sunday"]);
}

/// A piano library built from a WAV in the library is saved naming it, in one step of
/// Undo: the library lists the WAV, the WAV lists the library, and an undo takes both.
#[test]
fn a_piano_library_built_from_a_wav_here_lists_it_and_undo_takes_both() {
    let root = Temp::new();
    fs::write(root.at("Take.wav"), crate::testing::wav_bytes()).unwrap();
    let mut session = Session::open(&root);
    let take = session.named("Take.wav");
    let Bench { workspace, log, .. } = &mut session.bench;
    let piano = crate::testing::piano(1);
    let grand = workspace.ingest("Grand.npno".into(), Origin::Fresh, piano, log);
    workspace.note_built_from(grand, vec![take]);
    session.decided();
    let workspace = &session.bench.workspace;
    let named = crate::workspace::BuiltFrom {
        name: "Take.wav".into(),
        wav: Some(take),
    };
    assert_eq!(workspace.built_from(grand), [named]);
    assert_eq!(workspace.built_into(take), [grand]);

    session.undo();
    assert_eq!(session.bench.workspace.built_into(take), Vec::<u64>::new());
    assert!(!root.at("Grand.npno").exists(), "the library is gone");
}

/// A piano library built again over itself, from one of its two WAVs, saves the new
/// library and names only that WAV in one step of Undo, which puts back both.
#[test]
fn a_piano_library_rebuilt_over_itself_names_its_wavs_and_undo_takes_both_back() {
    let root = Temp::new();
    fs::write(root.at("Low.wav"), crate::testing::wav_bytes()).unwrap();
    fs::write(root.at("High.wav"), crate::testing::wav_bytes()).unwrap();
    let mut session = Session::open(&root);
    let (low, high) = (session.named("Low.wav"), session.named("High.wav"));
    let Bench { workspace, log, .. } = &mut session.bench;
    let first = crate::testing::piano(1);
    let grand = workspace.ingest("Grand.npno".into(), Origin::Fresh, first.clone(), log);
    workspace.note_built_from(grand, vec![low, high]);
    session.decided();
    let named = |name: &str, wav| crate::workspace::BuiltFrom {
        name: name.into(),
        wav: Some(wav),
    };
    let both = [named("High.wav", high), named("Low.wav", low)];
    assert_eq!(session.bench.workspace.built_from(grand), both);

    let Bench { workspace, log, .. } = &mut session.bench;
    let rebuilt = crate::testing::piano(2);
    assert!(workspace.save_rebuilt(grand, rebuilt.clone(), log));
    workspace.note_built_from(grand, vec![low]);
    session.decided();
    assert_eq!(root.read("Grand.npno"), rebuilt);
    assert_eq!(
        session.bench.workspace.built_from(grand),
        [named("Low.wav", low)]
    );

    session.undo();
    assert_eq!(root.read("Grand.npno"), first, "one undo");
    assert_eq!(session.bench.workspace.built_from(grand), both);
}

/// A piano library built again over itself into the same bytes, from one of its two WAVs,
/// writes nothing and names only that WAV, in one step of Undo, which puts back both.
#[test]
fn a_piano_library_rebuilt_into_the_same_bytes_names_its_wavs() {
    let root = Temp::new();
    fs::write(root.at("Low.wav"), crate::testing::wav_bytes()).unwrap();
    fs::write(root.at("High.wav"), crate::testing::wav_bytes()).unwrap();
    let mut session = Session::open(&root);
    let (low, high) = (session.named("Low.wav"), session.named("High.wav"));
    let Bench { workspace, log, .. } = &mut session.bench;
    let first = crate::testing::piano(1);
    let grand = workspace.ingest("Grand.npno".into(), Origin::Fresh, first.clone(), log);
    workspace.note_built_from(grand, vec![low, high]);
    session.decided();
    let named = |name: &str, wav| crate::workspace::BuiltFrom {
        name: name.into(),
        wav: Some(wav),
    };
    let both = [named("High.wav", high), named("Low.wav", low)];
    assert_eq!(session.bench.workspace.built_from(grand), both);

    let Bench { workspace, log, .. } = &mut session.bench;
    assert!(!workspace.save_rebuilt(grand, first.clone(), log));
    workspace.note_built_from(grand, vec![low]);
    workspace.save_again(grand);
    session.decided();
    assert_eq!(root.read("Grand.npno"), first);
    assert_eq!(
        session.bench.workspace.built_from(grand),
        [named("Low.wav", low)]
    );
    assert_eq!(session.bench.workspace.built_from_asked(grand), None);

    session.undo();
    assert_eq!(session.bench.workspace.built_from(grand), both);
}

/// A file took the name of a piano library built here before its save landed: the save
/// that lands after, under another name, still names the WAV it was built from.
#[test]
fn a_piano_library_whose_first_save_is_refused_names_its_wav_when_saved_again() {
    let root = Temp::new();
    fs::write(root.at("Take.wav"), crate::testing::wav_bytes()).unwrap();
    let mut session = Session::open(&root);
    let take = session.named("Take.wav");
    let Bench { workspace, log, .. } = &mut session.bench;
    let piano = crate::testing::piano(1);
    let grand = workspace.ingest("Grand.npno".into(), Origin::Fresh, piano, log);
    workspace.note_built_from(grand, vec![take]);
    let theirs = crate::testing::piano(2);
    fs::write(root.at("Grand.npno"), &theirs).unwrap();
    session.decided();
    assert_eq!(session.path(grand), None, "the save was refused");
    session.settle();
    session.sync();
    session.decided();
    assert_eq!(root.read("Grand.npno"), theirs);
    assert_eq!(session.path(grand).as_deref(), Some("Grand 2.npno"));
    let named = crate::workspace::BuiltFrom {
        name: "Take.wav".into(),
        wav: Some(take),
    };
    assert_eq!(session.bench.workspace.built_from(grand), [named]);
}

/// A WAV is renamed outside drawbar between a build and the save of the piano library
/// built from it. One the library knows by an entity, as a tagged one, is followed and
/// named. One it knows only by its path is not followed: the save is refused once, as
/// the WAV is not where it was, and made again with the WAV left out and said. An undo
/// takes the library back either way.
#[test]
fn a_piano_library_saved_after_its_wav_was_renamed_outside_names_it_where_it_is_known() {
    for tagged in [true, false] {
        let root = Temp::new();
        fs::write(root.at("Take.wav"), crate::testing::wav_bytes()).unwrap();
        let mut session = Session::open(&root);
        let take = session.named("Take.wav");
        if tagged {
            session.tag(&[take], "Kept");
        }
        let Bench { workspace, log, .. } = &mut session.bench;
        let piano = crate::testing::piano(1);
        let grand = workspace.ingest("Grand.npno".into(), Origin::Fresh, piano, log);
        workspace.note_built_from(grand, vec![take]);
        fs::rename(root.at("Take.wav"), root.at("Low.wav")).unwrap();
        session.decided();
        session.settle();
        session.sync();
        session.decided();
        assert!(root.at("Grand.npno").exists(), "{tagged}: saved");
        let named = crate::workspace::BuiltFrom {
            name: "Take.wav".into(),
            wav: Some(take),
        };
        let (listed, said) = match tagged {
            true => (vec![named], 0),
            false => (vec![], 1),
        };
        assert_eq!(
            session.bench.workspace.built_from(grand),
            listed,
            "{tagged}"
        );
        assert_eq!(session.said("does not list “Take.wav”"), said, "{tagged}");
        session.undo();
        assert!(!root.at("Grand.npno").exists(), "{tagged}: undone");
    }
}

/// An untagged WAV held here with an unsaved edit is deleted outside drawbar before the
/// piano library built from it is saved. The save is refused once, the WAV is left out
/// and said once, and the save made again lands; later syncs say nothing more.
#[test]
fn a_piano_library_whose_held_wav_went_outside_is_refused_once_and_then_saved() {
    let root = Temp::new();
    let bytes = crate::testing::wav_bytes();
    fs::write(root.at("Take.wav"), &bytes).unwrap();
    let mut session = Session::open(&root);
    let take = session.named("Take.wav");
    let Bench { workspace, log, .. } = &mut session.bench;
    let mut edited = bytes.clone();
    *edited.last_mut().unwrap() ^= 1;
    workspace.replace_bytes(take, edited, Cause::User, log);
    let piano = crate::testing::piano(1);
    let grand = workspace.ingest("Grand.npno".into(), Origin::Fresh, piano, log);
    workspace.note_built_from(grand, vec![take]);
    fs::remove_file(root.at("Take.wav")).unwrap();
    session.decided();
    session.settle();
    session.sync();
    session.decided();
    assert!(root.at("Grand.npno").exists(), "saved");
    assert_eq!(session.bench.workspace.built_from(grand), []);
    assert_eq!(session.said("does not list “Take.wav”"), 1);
    session.sync();
    session.decided();
    assert_eq!(session.said("does not list “Take.wav”"), 1);
    assert_eq!(session.said("was not saved"), 0);
    session.undo();
    assert!(!root.at("Grand.npno").exists(), "undone");
}

/// A WAV is copied in from outside into a folder whose rename has not answered, so its
/// copy waits, as a piano library is built from it. The library's save waits for the
/// copy to land, and names it.
#[test]
fn a_piano_library_built_from_a_wav_whose_copy_waits_names_it_once_it_lands() {
    let (root, mut session, folder, _) = gig();
    let outside = Temp::new();
    fs::write(outside.at("Take.wav"), crate::testing::wav_bytes()).unwrap();
    session.rename_folder(folder, "Set");
    session.bench.act(vec![crate::browser::Act::Take {
        from: outside.at("Take.wav"),
        dir: LibPath::parse("Set").unwrap(),
        name: "Take.wav".into(),
    }]);
    let take = session.named("Take.wav");
    let Bench {
        workspace,
        browser,
        log,
        ..
    } = &mut session.bench;
    assert!(workspace.arriving(take).is_some(), "arriving");
    let piano = crate::testing::piano(1);
    let grand = workspace.ingest("Grand.npno".into(), Origin::Fresh, piano, log);
    assert_eq!(workspace.note_built_from(grand, vec![take]), 0);
    crate::folders::place_new(workspace, &browser.folders);
    assert!(
        !session.store.sync(workspace, browser, Pass::Files),
        "the copy waits"
    );
    session.settle();
    session.decided();
    session.sync();
    assert!(root.at("Set/Take.wav").exists(), "copied");
    assert!(root.at("Grand.npno").exists(), "saved");
    let named = crate::workspace::BuiltFrom {
        name: "Take.wav".into(),
        wav: Some(take),
    };
    assert_eq!(session.bench.workspace.built_from(grand), [named]);
    assert_eq!(session.said("does not list"), 0);
}

/// A WAV, or its folder, is renamed in the same pass as the save of a piano library
/// built from it: the save waits for the rename, names the WAV where it went, and an
/// undo takes the library back.
#[test]
fn a_piano_library_saved_as_its_wav_is_renamed_waits_for_the_rename_and_names_it() {
    for folder in [false, true] {
        let root = Temp::new();
        fs::create_dir(root.at("Takes")).unwrap();
        fs::write(root.at("Takes/Take.wav"), crate::testing::wav_bytes()).unwrap();
        let mut session = Session::open(&root);
        let take = session.named("Take.wav");
        let takes = LibPath::parse("Takes").unwrap();
        let (to, name) = match folder {
            true => {
                let id = session.bench.browser.folders.id_of(&takes).unwrap();
                session.rename_folder(id, "Studio");
                ("Studio/Take.wav", "Take.wav")
            }
            false => {
                let low = LibPath::parse("Takes/Low.wav").unwrap();
                session.bench.workspace.place(take, low);
                ("Takes/Low.wav", "Low.wav")
            }
        };
        let Bench { workspace, log, .. } = &mut session.bench;
        let piano = crate::testing::piano(1);
        let grand = workspace.ingest("Grand.npno".into(), Origin::Fresh, piano, log);
        workspace.note_built_from(grand, vec![take]);
        session.decided();
        session.sync();
        assert!(root.at(to).exists(), "{folder}: renamed");
        assert!(root.at("Grand.npno").exists(), "{folder}: saved");
        let named = crate::workspace::BuiltFrom {
            name: name.into(),
            wav: Some(take),
        };
        assert_eq!(
            session.bench.workspace.built_from(grand),
            [named],
            "{folder}"
        );
        assert_eq!(session.said("does not list"), 0, "{folder}");
        session.undo();
        assert!(!root.at("Grand.npno").exists(), "{folder}: undone");
    }
}

/// A WAV a piano library names is deleted outside drawbar before a save of the library,
/// over its file or as its first in a session's folder. The save leaves the WAV out,
/// says so once, and is made again where the library is.
#[test]
fn a_piano_library_save_that_cannot_name_a_wav_is_made_again_where_it_is() {
    for over in [false, true] {
        let root = Temp::new();
        fs::create_dir(root.at("Ivy")).unwrap();
        fs::write(root.at("Ivy/Take.wav"), crate::testing::wav_bytes()).unwrap();
        let mut session = Session::open(&root);
        let take = session.named("Take.wav");
        let at = LibPath::parse("Ivy/Grand.npno").unwrap();
        let Bench { workspace, log, .. } = &mut session.bench;
        let grand = workspace.ingest(
            "Grand.npno".into(),
            Origin::Fresh,
            crate::testing::piano(1),
            log,
        );
        workspace.place(grand, at.clone());
        if over {
            session.sync();
        }
        let Bench { workspace, log, .. } = &mut session.bench;
        let piano = crate::testing::piano(2);
        if over {
            workspace.replace_bytes(grand, piano.clone(), Cause::User, log);
            workspace.mark_saved(grand);
        }
        workspace.note_built_from(grand, vec![take]);
        fs::remove_file(root.at("Ivy/Take.wav")).unwrap();
        session.decided();
        session.sync();
        session.decided();
        assert_eq!(
            session.path(grand).as_deref(),
            Some("Ivy/Grand.npno"),
            "{over}"
        );
        if over {
            assert_eq!(root.read("Ivy/Grand.npno"), piano, "{over}: saved over");
        }
        assert!(root.at("Ivy/Grand.npno").exists(), "{over}: saved");
        assert_eq!(session.said("does not list “Take.wav”"), 1, "{over}");
        assert_eq!(session.said("has changed"), 0, "{over}");
        assert_eq!(session.said("was not saved"), 0, "{over}");
    }
}

/// A WAV a piano library was built from is let go of before the library is saved: the
/// library is saved naming none, the log says once which WAV it does not list, and an
/// undo takes the library back. A WAV only viewed here is not asked for at all.
#[test]
fn a_piano_library_whose_wav_went_before_its_save_is_saved_and_says_which() {
    let root = Temp::new();
    fs::write(root.at("Take.wav"), crate::testing::wav_bytes()).unwrap();
    let mut session = Session::open(&root);
    let take = session.named("Take.wav");
    let Bench { workspace, log, .. } = &mut session.bench;
    let origin = Origin::File("Outside.wav".into());
    let outside = workspace.view(
        "Outside.wav".into(),
        origin,
        crate::testing::wav_bytes(),
        log,
    );
    let piano = crate::testing::piano(1);
    let grand = workspace.ingest("Grand.npno".into(), Origin::Fresh, piano, log);
    assert_eq!(workspace.note_built_from(grand, vec![take, outside]), 1);
    workspace.forget(take);
    session.decided();
    session.sync();
    session.decided();
    assert!(root.at("Grand.npno").exists(), "saved");
    assert_eq!(session.bench.workspace.built_from(grand), []);
    assert_eq!(session.said("does not list “Take.wav”"), 1);
    assert_eq!(session.said("does not list “Outside.wav”"), 0);
    session.undo();
    assert!(!root.at("Grand.npno").exists(), "undone");
}

/// Reading loses nothing: a library listed, rescanned or read lazily, with no edit, never
/// has a tab ask to stay open, and an edit then does.
#[test]
fn a_library_only_read_is_never_losing() {
    let root = Temp::new();
    programs(&root, 300);
    let mut session = Session::listed(&root);
    let losing = |session: &Session| {
        let Bench {
            workspace, browser, ..
        } = &session.bench;
        session.store.losing(workspace, browser)
    };
    assert!(!losing(&session), "once listed");

    session.store.rescan();
    assert!(!losing(&session), "while rescanning");
    while session.store.scanning() {
        assert!(session.next(), "the rescan answered");
    }

    let unread: Vec<u64> = session
        .bench
        .workspace
        .listed()
        .filter(|entity| entity.unread())
        .map(|entity| entity.id)
        .take(50)
        .collect();
    assert!(!unread.is_empty(), "files are left to read");
    for id in &unread {
        session.bench.workspace.hurry(*id);
    }
    let Bench {
        workspace,
        browser,
        queue,
        log,
        ..
    } = &mut session.bench;
    session.store.ask(workspace, browser, queue, log);
    assert!(!losing(&session), "while reading");
    session.read(&unread);

    let id = unread[0];
    let edited = with_gain(&session.bytes(id), "96");
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.replace_bytes(id, edited, Cause::User, log);
    assert!(losing(&session), "an unsaved edit");
}

/// ⚠️ A save sent before the file's first write answered would carry no fingerprint to
/// check, and be refused as a write over someone else's file.
#[test]
fn a_save_made_while_the_first_write_is_in_flight_lands_after_it() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    let Bench {
        workspace,
        browser,
        log,
        ..
    } = &mut session.bench;
    assert!(session.store.sync(workspace, browser, Pass::Files));
    let edited = with_gain(&workspace.get(id).unwrap().bytes, "96");
    workspace.replace_bytes(id, edited.clone(), Cause::User, log);
    workspace.mark_saved(id);
    assert!(
        !session.store.sync(workspace, browser, Pass::Files),
        "the save waits"
    );
    session.close();
    assert_eq!(root.read("untitled.ne5p"), edited);
}

#[test]
fn a_send_landing_what_the_file_already_holds_saves_nothing() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let sent = session.bytes(id);
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.replace_bytes(id, with_gain(&sent, "96"), Cause::User, log);
    assert!(workspace.take_file_asks().is_empty());

    workspace.landed(id, sent);

    let asks = workspace.take_file_asks();
    assert!(asks.is_empty(), "the file holds what was sent: {asks:?}");
    assert!(workspace.get(id).unwrap().is_unsaved());
}

/// A program saved in the library, edited with `gain` and not saved, with a write of it
/// queued: the session, the program, and the bytes the write carries.
fn queued_edit(root: &Temp, gain: &str) -> (Session, u64, Vec<u8>) {
    let mut session = Session::open(root);
    let id = session.create();
    session.sync();
    let sent = with_gain(&session.bytes(id), gain);
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.replace_bytes(id, sent.clone(), Cause::User, log);
    workspace.queue_write(id);
    (session, id, sent)
}

#[test]
fn a_write_of_unsaved_edits_that_lands_saves_them() {
    let root = Temp::new();
    let (mut session, id, sent) = queued_edit(&root, "40");

    session.bench.workspace.landed(id, sent.clone());

    session.sync();
    assert!(
        root.read("untitled.ne5p") == sent,
        "the file holds the edits"
    );
    assert!(!session.bench.workspace.get(id).unwrap().is_unsaved());
}

#[test]
fn a_write_landing_after_a_newer_save_leaves_the_file_as_saved() {
    let root = Temp::new();
    let (mut session, id, sent) = queued_edit(&root, "40");
    let saved = with_gain(&sent, "96");
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.replace_bytes(id, saved.clone(), Cause::User, log);
    workspace.mark_saved(id);
    session.sync();

    session.bench.workspace.landed(id, sent);

    session.sync();
    assert!(
        root.read("untitled.ne5p") == saved,
        "the file keeps the newer save"
    );
    assert!(!session.bench.workspace.get(id).unwrap().is_unsaved());
}

#[test]
fn a_write_landing_after_a_newer_save_and_another_edit_leaves_the_file_as_saved() {
    let root = Temp::new();
    let (mut session, id, sent) = queued_edit(&root, "40");
    let (saved, edited) = (with_gain(&sent, "96"), with_gain(&sent, "12"));
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.replace_bytes(id, saved.clone(), Cause::User, log);
    workspace.mark_saved(id);
    workspace.replace_bytes(id, edited.clone(), Cause::User, log);
    session.sync();

    session.bench.workspace.landed(id, sent);

    session.sync();
    assert!(
        root.read("untitled.ne5p") == saved,
        "the file keeps the newer save"
    );
    assert!(session.bytes(id) == edited, "the later edit is still held");
    assert!(session.bench.workspace.get(id).unwrap().is_unsaved());
}

#[test]
fn a_write_of_edits_reverted_since_it_was_queued_still_saves_what_it_sent() {
    let root = Temp::new();
    let (mut session, id, sent) = queued_edit(&root, "40");
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.revert(id, log);
    assert!(!workspace.get(id).unwrap().is_unsaved());

    session.bench.workspace.landed(id, sent.clone());

    session.sync();
    assert!(
        root.read("untitled.ne5p") == sent,
        "the file holds what was sent"
    );
    assert!(session.bench.workspace.get(id).unwrap().is_unsaved());
}

/// A browser cannot wait for its library's answers, so it lets a library go only once it
/// is settled, after one last pass whose answers nothing reads. That pass sends no save,
/// so the index it writes holds what each save answered.
#[test]
fn a_settled_library_let_go_without_waiting_keeps_its_save() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    assert!(!session.settled(), "the first write is in flight");
    while !session.settled() {
        assert!(session.next(), "the first write answered");
    }
    let saved = with_gain(&session.bytes(id), "96");
    let edited = with_gain(&saved, "12");
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.replace_bytes(id, saved.clone(), Cause::User, log);
    workspace.mark_saved(id);
    workspace.replace_bytes(id, edited.clone(), Cause::User, log);
    assert!(!session.settled(), "the save is in flight");
    while !session.settled() {
        assert!(session.next(), "the save answered");
    }
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    assert!(
        session.store.sync(workspace, browser, Pass::Last),
        "nothing waits"
    );
    drop(session);
    assert_eq!(root.read("untitled.ne5p"), saved, "the save landed");

    let again = Session::open(&root);
    assert_eq!(again.bench.browser.asking(), None, "nothing to ask");
}

/// Quitting right after a save waits for it to land, so the next run finds the file as
/// the save left it.
#[test]
fn quitting_right_after_a_save_leaves_no_conflict_for_the_next_run() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    let id = first.create();
    first.sync();
    let saved = with_gain(&first.bytes(id), "96");
    let edited = with_gain(&saved, "12");
    let Bench { workspace, log, .. } = &mut first.bench;
    workspace.replace_bytes(id, saved.clone(), Cause::User, log);
    workspace.mark_saved(id);
    workspace.replace_bytes(id, edited.clone(), Cause::User, log);
    first.close();
    assert_eq!(root.read("untitled.ne5p"), saved, "the save landed");

    let second = Session::open(&root);
    assert_eq!(second.bench.browser.asking(), None, "nothing to ask");
    let entity = second
        .bench
        .workspace
        .get(second.only())
        .expect("the asset");
    assert_eq!(*entity.saved.bytes(), saved, "the file as saved");
}

#[test]
fn a_file_renamed_outside_keeps_its_id_and_tags() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.tag(&[id], "Sunday");

    fs::rename(root.at("untitled.ne5p"), root.at("Grand.ne5p")).unwrap();
    session.refocus();
    assert_eq!(session.path(id).as_deref(), Some("Grand.ne5p"));
    assert_eq!(session.bench.workspace.get(id).unwrap().name, "Grand.ne5p");
    assert_eq!(session.worn(id), ["Sunday"]);
    assert_eq!(
        session.bench.workspace.listed().count(),
        1,
        "not a new asset"
    );
    session.close();

    // And while drawbar is not running at all.
    fs::create_dir(root.at("Pianos")).unwrap();
    fs::rename(root.at("Grand.ne5p"), root.at("Pianos/Grand.ne5p")).unwrap();
    let again = Session::open(&root);
    let id = again.only();
    assert_eq!(again.path(id).as_deref(), Some("Pianos/Grand.ne5p"));
    assert_eq!(again.worn(id), ["Sunday"]);
}

/// A browser can hear the user leave and come back between two frames, as when a frame
/// is not drawn while the tab is hidden. The library still rescans on the return.
#[test]
fn coming_back_to_a_picked_folder_rescans_it() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let mut presence = crate::presence::Presence::default();
    session.store.focus(presence.read());

    presence.heard(false);
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    presence.heard(true);
    session.store.focus(presence.read());
    assert!(
        !session.store.scanning(),
        "away for the frame that read the return"
    );
    session.store.focus(presence.read());
    assert!(session.store.scanning(), "back at the next frame");
    while session.store.scanning() {
        assert!(session.next(), "the rescan answered");
    }
    let names: Vec<&str> = session
        .bench
        .workspace
        .listed()
        .map(|entity| entity.name.as_str())
        .collect();
    assert_eq!(names, ["Grand.ne5p"]);
}

/// A file with a tag that nothing has read keeps its tag through a rename outside
/// drawbar, while drawbar runs and while it does not.
#[test]
fn a_tagged_file_never_read_keeps_its_tag_through_a_rename_outside() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut first = Session::listed(&root);
    let id = first.only();
    first.tag(&[id], "Sunday");
    first.close();

    let mut second = Session::listed(&root);
    let id = second.only();
    fs::rename(root.at("Grand.ne5p"), root.at("Piano.ne5p")).unwrap();
    second.refocus();
    assert_eq!(second.path(id).as_deref(), Some("Piano.ne5p"));
    assert_eq!(second.worn(id), ["Sunday"]);
    second.close();

    fs::rename(root.at("Piano.ne5p"), root.at("Grand.ne5p")).unwrap();
    let third = Session::listed(&root);
    let id = third.only();
    assert_eq!(third.path(id).as_deref(), Some("Grand.ne5p"));
    assert_eq!(third.worn(id), ["Sunday"]);
}

/// A file written again elsewhere, its time new and its length the same, is the asset
/// moved when its contents are what the asset's file held.
#[test]
fn a_file_copied_to_a_new_path_and_deleted_is_matched_by_its_contents() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.tag(&[id], "Sunday");

    let bytes = root.read("untitled.ne5p");
    fs::remove_file(root.at("untitled.ne5p")).unwrap();
    fs::write(root.at("Grand.ne5p"), &bytes).unwrap();
    session.refocus();
    assert_eq!(session.path(id).as_deref(), Some("Grand.ne5p"));
    assert_eq!(session.worn(id), ["Sunday"]);
    assert_eq!(session.bench.workspace.listed().count(), 1);
}

/// A file drawbar listed but never wrote is fingerprinted by its length and time until
/// its contents are read, and then by its CRC as well. A save over it after it changed
/// on disk, its length the same, is refused; one after it was only written again with
/// the same contents goes through.
#[test]
fn a_save_over_a_listed_file_is_refused_only_where_its_contents_changed() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("Grand.ne5p"), &program).unwrap();
    let mut session = Session::open(&root);
    let id = session.only();
    session.sync();

    let theirs = with_gain(&program, "12");
    assert_eq!(theirs.len(), program.len());
    fs::write(root.at("Grand.ne5p"), &theirs).unwrap();
    let mine = with_gain(&program, "96");
    let log = &mut session.bench.log;
    session
        .bench
        .workspace
        .replace_bytes(id, mine.clone(), Cause::User, log);
    session.bench.workspace.mark_saved(id);
    session.sync();
    assert_eq!(
        root.read("Grand.ne5p"),
        theirs,
        "theirs was not written over"
    );
    assert_eq!(session.said("was not saved: its file has changed"), 1);

    let again = Temp::new();
    fs::write(again.at("Grand.ne5p"), &program).unwrap();
    let mut session = Session::open(&again);
    let id = session.only();
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.settle_files(log);
    session.sync();
    fs::write(again.at("Grand.ne5p"), &program).unwrap();
    let log = &mut session.bench.log;
    session
        .bench
        .workspace
        .replace_bytes(id, mine.clone(), Cause::User, log);
    session.bench.workspace.mark_saved(id);
    session.sync();
    assert_eq!(
        again.read("Grand.ne5p"),
        mine,
        "the same contents, written again"
    );
    assert_eq!(session.said("was not saved"), 0);
}

#[test]
fn a_file_changed_outside_under_an_unsaved_edit_asks_whose_to_keep() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let saved = session.bytes(id);
    let (mine, theirs) = (with_gain(&saved, "96"), with_gain(&saved, "12"));
    session
        .bench
        .workspace
        .replace_bytes(id, mine.clone(), Cause::User, &mut session.bench.log);
    write_later(&root, "untitled.ne5p", &theirs);

    session.refocus();
    let (title, answers) = session.bench.browser.asking().expect("a question");
    assert_eq!(title, "“untitled.ne5p” has changed");
    assert_eq!(
        answers,
        ["Keep my edits", "Keep both", "Use the file on disk"]
    );
    assert_eq!(session.bench.browser.expected(), Some("Keep my edits"));
    let entity = session.bench.workspace.get(id).unwrap();
    assert_eq!(entity.bytes, mine, "nothing was taken without asking");
    assert_eq!(
        *entity.saved.bytes(),
        theirs,
        "a save would write over theirs"
    );

    let acts = session.bench.browser.answer("Keep both");
    session.bench.act(acts);
    assert_eq!(
        session.bench.log.status().1,
        "Copying your edits to “untitled 2.ne5p”…"
    );
    session.sync();
    assert_eq!(session.said("Your edits are kept as “untitled 2.ne5p”."), 1);
    assert_eq!(session.said("back as it was last saved"), 0);
    assert_eq!(root.read("untitled.ne5p"), theirs);
    assert_eq!(root.read("untitled 2.ne5p"), mine);
    let entity = session.bench.workspace.get(id).unwrap();
    assert_eq!(entity.bytes, theirs);
    assert!(!entity.is_unsaved());
}

#[test]
fn keep_both_writes_only_the_new_file() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let saved = session.bytes(id);
    let (mine, theirs) = (with_gain(&saved, "96"), with_gain(&saved, "12"));
    session
        .bench
        .workspace
        .replace_bytes(id, mine.clone(), Cause::User, &mut session.bench.log);
    fs::write(root.at("untitled.ne5p"), &theirs).unwrap();
    let then = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    fs::File::options()
        .write(true)
        .open(root.at("untitled.ne5p"))
        .and_then(|file| file.set_modified(then))
        .unwrap();
    let modified = || {
        fs::metadata(root.at("untitled.ne5p"))
            .unwrap()
            .modified()
            .unwrap()
    };

    session.refocus();
    let acts = session.bench.browser.answer("Keep both");
    session.bench.act(acts);
    session.sync();
    assert_eq!(root.read("untitled 2.ne5p"), mine);
    assert_eq!(root.read("untitled.ne5p"), theirs);
    assert_eq!(modified(), then, "theirs was written again");
}

#[test]
fn a_file_changed_outside_with_nothing_unsaved_is_shown_as_it_is_now() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let theirs = with_gain(&session.bytes(id), "12");
    write_later(&root, "untitled.ne5p", &theirs);

    session.refocus();
    assert!(session.bench.browser.asking().is_none(), "nothing to ask");
    assert_eq!(session.bytes(id), theirs);
    assert!(!session.bench.workspace.get(id).unwrap().is_unsaved());
}

/// A tab whose file becomes one drawbar cannot read closes, unless it holds unsaved edits:
/// those stay open while the user is asked whose to keep.
#[test]
fn a_file_that_becomes_unreadable_closes_its_tab_unless_it_is_unsaved() {
    for unsaved in [false, true] {
        let root = Temp::new();
        let mut session = Session::open(&root);
        let id = session.create();
        session.sync();
        session.bench.tabs.open(id);
        if unsaved {
            let mine = with_gain(&session.bytes(id), "96");
            let Bench { workspace, log, .. } = &mut session.bench;
            workspace.replace_bytes(id, mine, Cause::User, log);
        }
        write_later(&root, "untitled.ne5p", &[0x00, 0xff, 0x01, 0xfe]);

        session.refocus();
        session.read(&[id]);
        let Bench {
            workspace,
            browser,
            tabs,
            log,
            ..
        } = &mut session.bench;
        workspace.read_now([id], log);
        tabs.prune(workspace, &browser.folders, &browser.sessions);
        assert_eq!(tabs.holds(id), unsaved);
        let asked = browser.asking().map(|(title, _)| title);
        let title = "“untitled.ne5p” has changed".to_string();
        assert_eq!(asked, unsaved.then_some(title));
    }
}

#[test]
fn a_send_held_for_a_look_that_cannot_read_a_changed_file_does_not_go() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let theirs = with_gain(&session.bytes(id), "12");
    fs::write(root.at("untitled.ne5p"), &theirs).unwrap();
    session.store.fault(Fault::Next(Box::new(Fault::Unread)));

    assert!(session.store.hold_send());
    let mut released = false;
    while session.store.scanning() {
        let Bench {
            workspace,
            browser,
            queue,
            log,
            ..
        } = &mut session.bench;
        released |= session
            .store
            .poll(workspace, browser, queue, &mut session.timeline, log);
    }

    assert!(!released && !session.store.holds_send());
    assert_eq!(
        session.said("“untitled.ne5p” could not be read again, so nothing was sent"),
        1
    );
}

/// Whether `io` puts a file at `at`: renames it into place, or, where the folder renames
/// nothing, makes the copy there.
fn puts(io: &toshokan::Io, at: &str) -> bool {
    let all = toshokan::io::Capabilities::ALL;
    let copies = !crate::testing::abilities(toshokan::io::Root::Folder, all).rename_file;
    match io {
        toshokan::Io::Rename { to, .. } => to.as_str() == at,
        toshokan::Io::Create { path, .. } => copies && path.as_str() == at,
        _ => false,
    }
}

/// Write `bytes` over the file at `at` at a time the file did not have, as another program
/// does later. A clock that ticks slowly gives two writes close together one time, and
/// bodies of one length then look alike.
fn write_later(root: &Temp, at: &str, bytes: &[u8]) {
    let path = root.at(at);
    let modified = || fs::metadata(&path).and_then(|file| file.modified()).ok();
    let before = modified();
    let patience = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        fs::write(&path, bytes).unwrap();
        if modified() != before {
            return;
        }
        let waited = std::time::Instant::now() < patience;
        assert!(waited, "{at}: the clock moved on");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

/// Give the file at `at` another modification time, as a browser's move does.
fn touch(root: &Temp, at: &str) {
    let then = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
    crate::testing::date(&root.at(at), then).unwrap();
}

#[test]
fn a_file_whose_time_alone_changed_is_not_said_to_have_changed() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    touch(&root, "untitled.ne5p");
    session.refocus();
    assert_eq!(session.said("has changed"), 0);

    let theirs = with_gain(&session.bytes(id), "12");
    write_later(&root, "untitled.ne5p", &theirs);
    session.refocus();
    assert_eq!(session.bytes(id), theirs, "a change after it is still seen");
}

/// When the disk says the file at `at` was last modified, as [`Stat::modified`] counts it.
fn modified_on_disk(root: &Temp, at: &str) -> Option<u64> {
    let modified = fs::metadata(root.at(at)).and_then(|meta| meta.modified());
    let since = modified.unwrap().duration_since(std::time::UNIX_EPOCH);
    u64::try_from(since.unwrap().as_nanos()).ok()
}

#[test]
fn an_asset_shows_when_its_file_was_last_modified_once_it_has_one() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    let modified = |session: &Session| session.bench.workspace.get(id).unwrap().modified();
    assert_eq!(modified(&session), None, "no file is written yet");

    session.sync();
    let written = modified_on_disk(&root, "untitled.ne5p");
    assert!(written.is_some(), "the disk dates the file");
    assert_eq!(modified(&session), written);

    session.close();
    let again = Session::listed(&root);
    let id = again.named("untitled.ne5p");
    let listed = again.bench.workspace.get(id).unwrap().modified();
    assert_eq!(listed, written, "a file only listed is dated too");
}

#[test]
fn the_time_an_asset_shows_follows_a_change_outside_and_a_save() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let modified = |session: &Session| session.bench.workspace.get(id).unwrap().modified();

    touch(&root, "untitled.ne5p");
    session.refocus();
    let touched = Some(1_000_000_000 * 1_000_000_000);
    assert_eq!(modified(&session), touched, "the time `touch` gave it");

    let mine = with_gain(&session.bytes(id), "96");
    let log = &mut session.bench.log;
    session
        .bench
        .workspace
        .replace_bytes(id, mine, Cause::User, log);
    assert_eq!(
        modified(&session),
        touched,
        "an edit leaves the file's time"
    );
    session.bench.workspace.mark_saved(id);
    session.sync();
    let saved = modified_on_disk(&root, "untitled.ne5p");
    assert_ne!(saved, touched, "the save dated the file again");
    assert_eq!(modified(&session), saved);
}

#[test]
fn an_asset_kept_after_its_file_was_deleted_outside_shows_no_time() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.tag(&[id], "Sunday");
    assert!(session
        .bench
        .workspace
        .get(id)
        .unwrap()
        .modified()
        .is_some());

    fs::remove_file(root.at("untitled.ne5p")).unwrap();
    session.refocus();
    assert!(session.bench.browser.folders.missing.contains(&id));
    assert_eq!(session.bench.workspace.get(id).unwrap().modified(), None);
}

#[test]
fn an_edit_over_a_file_whose_time_alone_changed_asks_nothing() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let mine = with_gain(&session.bytes(id), "96");
    let log = &mut session.bench.log;
    session
        .bench
        .workspace
        .replace_bytes(id, mine.clone(), Cause::User, log);
    touch(&root, "untitled.ne5p");
    session.refocus();
    assert!(session.bench.browser.asking().is_none(), "nothing to ask");
    let entity = session.bench.workspace.get(id).unwrap();
    assert_eq!(entity.bytes, mine);
    assert!(entity.is_unsaved());
}

#[test]
fn a_save_over_a_file_changed_since_it_was_read_is_refused() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let saved = session.bytes(id);
    let theirs = with_gain(&saved, "12");
    fs::write(root.at("untitled.ne5p"), &theirs).unwrap();

    // Saved before any rescan could see theirs.
    let mine = with_gain(&saved, "96");
    let log = &mut session.bench.log;
    session
        .bench
        .workspace
        .replace_bytes(id, mine.clone(), Cause::User, log);
    session.bench.workspace.mark_saved(id);
    session.sync();

    assert_eq!(
        root.read("untitled.ne5p"),
        theirs,
        "theirs was not written over"
    );
    assert_eq!(session.said("was not saved: its file has changed"), 1);
    let entity = session.bench.workspace.get(id).unwrap();
    assert_eq!(entity.bytes, mine, "mine is still held");
    assert!(entity.is_unsaved());
}

/// The first write of a save's bytes, before anything is put in place, fails.
fn a_refused_save() -> Fault {
    Fault::Refuse(
        |io| matches!(io, toshokan::Io::Write { path, .. } if path.as_str().contains("/tmp/")),
    )
}

impl Session {
    /// Make `bytes` what `id` holds.
    fn put(&mut self, id: u64, bytes: &[u8]) {
        let Bench { workspace, log, .. } = &mut self.bench;
        workspace.replace_bytes(id, bytes.to_vec(), Cause::User, log);
    }

    /// Make `bytes` what `id` holds, and save them.
    fn save(&mut self, id: u64, bytes: &[u8]) {
        self.put(id, bytes);
        self.bench.workspace.mark_saved(id);
    }

    fn revert(&mut self, id: u64) {
        let Bench { workspace, log, .. } = &mut self.bench;
        workspace.revert(id, log);
    }

    /// Send what waits to be written, and wait until it has answered.
    fn written(&mut self) {
        while !self.settled() {
            assert!(self.next(), "the library answered");
        }
    }

    fn unsaved(&self, id: u64) -> bool {
        self.bench.workspace.get(id).expect("held").is_unsaved()
    }
}

#[test]
fn a_refused_save_leaves_the_asset_saved_as_its_file_holds() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let file = root.read("untitled.ne5p");
    let mine = with_gain(&file, "96");
    session.store.fault(a_refused_save());
    session.save(id, &mine);
    session.sync();
    assert_eq!(session.said("was not saved"), 1);
    assert_eq!(root.read("untitled.ne5p"), file, "the file is untouched");
    let entity = session.bench.workspace.get(id).unwrap();
    assert_eq!(*entity.saved.bytes(), file, "saved as the file holds");
    assert!(session.unsaved(id), "mine is unsaved");

    session.edit(id, "12");
    session.put(id, &mine);
    assert!(
        session.unsaved(id),
        "the bytes the save was refused are unsaved"
    );
    session.put(id, &file);
    assert!(!session.unsaved(id), "the file's bytes put back are saved");

    session.put(id, &mine);
    session.revert(id);
    assert_eq!(session.bytes(id), file, "a revert gives the file's bytes");
    assert!(!session.unsaved(id));
}

#[test]
fn a_save_waiting_behind_a_refused_one_is_written() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let refused = with_gain(&root.read("untitled.ne5p"), "96");
    let later = with_gain(&refused, "12");
    session.store.fault(a_refused_save());
    session.save(id, &refused);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);
    session.save(id, &later);
    session.written();
    assert_eq!(
        session.said("was not saved"),
        1,
        "the first save was refused"
    );
    assert_eq!(root.read("untitled.ne5p"), later, "the second save landed");
    assert!(!session.unsaved(id));
}

#[test]
fn a_refused_save_after_one_that_landed_leaves_what_that_one_wrote() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let landed = with_gain(&root.read("untitled.ne5p"), "96");
    let refused = with_gain(&landed, "12");
    session.store.fault(Fault::Next(Box::new(a_refused_save())));
    session.save(id, &landed);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);
    session.save(id, &refused);
    session.written();
    assert_eq!(
        session.said("was not saved"),
        1,
        "the second save was refused"
    );
    assert_eq!(root.read("untitled.ne5p"), landed, "the first save landed");
    let entity = session.bench.workspace.get(id).unwrap();
    assert_eq!(
        *entity.saved.bytes(),
        landed,
        "saved as the first save wrote"
    );
    assert!(session.unsaved(id));
    session.revert(id);
    assert_eq!(session.bytes(id), landed);
}

#[test]
fn saves_answered_keep_nothing_of_what_their_files_held() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let saved = with_gain(&root.read("untitled.ne5p"), "96");
    session.save(id, &saved);
    session.written();
    assert_eq!(session.bench.workspace.saves_unanswered(), 0, "one landed");
    session.store.fault(a_refused_save());
    session.save(id, &with_gain(&saved, "12"));
    session.written();
    assert_eq!(session.bench.workspace.saves_unanswered(), 0, "one refused");
}

#[test]
fn a_save_where_nothing_may_be_written_keeps_what_its_file_holds() {
    let (root, _) = newer_drawbar_wrote();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    assert!(session.store.read_only().is_some());
    let grand = session.named("Grand.ne5p");
    let filed = root.read("Grand.ne5p");
    let mut mine = Vec::new();
    for gain in ["12", "34"] {
        mine = session.edit(grand, gain);
        session.bench.workspace.mark_saved(grand);
        session.autosave();
    }
    let workspace = &session.bench.workspace;
    assert_eq!(*workspace.filed(grand).expect("held").bytes(), filed);
    assert!(workspace.unfiled(grand));
    assert!(
        !workspace.saves_asked(grand),
        "no save of it will be answered"
    );

    touch(&root, "Grand.ne5p");
    session.refocus();
    assert_eq!(session.bytes(grand), mine, "a time alone changes nothing");
    assert_eq!(session.bench.browser.asking(), None);
    write_later(&root, "Grand.ne5p", &with_gain(&filed, "40"));
    session.refocus();
    assert_eq!(session.bytes(grand), mine);
    assert!(
        session.bench.browser.asking().is_some(),
        "the user is asked"
    );
}

/// `count` programs in three folders of `root`.
fn programs(root: &Temp, count: usize) {
    let program = Fresh::Program.bytes().unwrap();
    let dirs = ["Live", "Studio", "Studio/Old"];
    for dir in dirs {
        fs::create_dir(root.at(dir)).unwrap();
    }
    for n in 0..count {
        let path = format!("{}/{n:05}.ne5p", dirs[n % dirs.len()]);
        fs::write(root.at(&path), &program).unwrap();
    }
}

/// A whole file a write to the instrument could have left: a small piano's container.
fn a_rescue() -> Vec<u8> {
    let at = drawbar_usb::Location::from_user(1, 4);
    drawbar_usb::envelope::wrap("npno", at, 0, u32::MAX, b"a piano").unwrap()
}

/// Where an interrupted write to the instrument leaves a slot's former occupant while the
/// library in `root` is open: this install's own folder for it.
fn rescued(root: &Temp) -> std::path::PathBuf {
    root.local().join("rescued")
}

/// The names in the folder at `dir`, sorted.
fn names_at(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

/// A library drawbar has written, with a slot's former occupant an interrupted write
/// left in this install's folder for it.
fn with_rescue(root: &Temp) {
    let mut first = Session::open(root);
    first.create();
    first.close();
    fs::create_dir_all(rescued(root)).unwrap();
    fs::write(rescued(root).join("drawbar-rescued-1-4.npno"), a_rescue()).unwrap();
}

impl Session {
    /// Answer the question showing as a click on `label` would, and run the rescue acts
    /// it gives as the app does.
    fn choose(&mut self, label: &str) {
        for act in self.bench.browser.answer(label) {
            let crate::browser::Act::Rescue(rescue, what) = act else {
                panic!("{act:?} is not a rescue's act")
            };
            let Bench { browser, log, .. } = &mut self.bench;
            self.store.rescue(rescue, what, browser, log);
        }
        self.sync();
    }
}

/// A rescue still being written when drawbar stopped is never the slot's only copy, since
/// the slot is not touched until it is whole. It is deleted, in this install's folder and
/// in drawbar's own data alike, and nothing of it reaches the library.
#[test]
fn a_rescue_cut_short_by_a_crash_is_deleted_and_never_reaches_the_library() {
    let (root, shelf) = (Temp::new(), Temp::new());
    let mut first = Session::open(&root);
    first.create();
    first.close();
    let partial = "drawbar-rescued-1-4.npno.partial";
    fs::create_dir_all(rescued(&root)).unwrap();
    fs::write(rescued(&root).join(partial), a_rescue()).unwrap();
    fs::write(shelf.at(partial), a_rescue()).unwrap();
    let bench = Bench::new();
    let store = Store::start(crate::testing::backend(&bench.ctx, &root));
    let mut session = Session {
        store: store.shelving(Some(shelf.0.clone())),
        timeline: Timeline::default(),
        bench,
    };
    session.opened();

    session.sync();
    assert_eq!(session.bench.browser.asking(), None, "nothing is offered");
    assert_eq!(names_at(&rescued(&root)), Vec::<String>::new());
    assert_eq!(shelf.names(""), Vec::<String>::new());
    let rescued = |name: &String| name.starts_with("drawbar-rescued");
    assert!(!root.names("").iter().any(rescued), "{:?}", root.names(""));
}

/// A rescue file that does not read, such as one an older drawbar left half written, is
/// not offered to be sent back, and the question says it may be the slot's only copy.
#[test]
fn a_rescue_file_that_does_not_decode_is_reported_not_offered() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    first.create();
    first.close();
    let mut half = a_rescue();
    half[..8].fill(0);
    fs::create_dir_all(rescued(&root)).unwrap();
    fs::write(rescued(&root).join("drawbar-rescued-1-4.npno"), half).unwrap();

    let mut second = Session::open(&root);
    let (title, answers) = second.bench.browser.asking().expect("a question is asked");
    assert!(title.contains("drawbar-rescued-1-4.npno"), "{title}");
    assert!(title.contains("could not be verified"), "{title}");
    assert_eq!(
        second.bench.browser.asking_note(),
        Some("It may be the only copy of that slot.")
    );
    let logged = second.bench.log.iter().any(|entry| {
        entry.level == crate::log::Level::Error
            && entry.text.starts_with("drawbar-rescued-1-4.npno: ")
    });
    assert!(logged, "the activity log says why it does not read");
    assert_eq!(answers, ["Later", "Show the file", "Discard"]);
    second.choose("Discard");
    assert_eq!(names_at(&rescued(&root)), Vec::<String>::new());
}

/// A rescue a write left goes into the library's top level once the library opens, as an
/// asset like any other, an entity that says which slot it came off, and is deleted where
/// it was. The next open finds nothing more to take in.
#[test]
fn a_rescue_left_goes_into_the_library_once_with_its_slot_as_origin() {
    let root = Temp::new();
    with_rescue(&root);

    let mut second = Session::open(&root);
    second.sync();
    assert_eq!(second.bench.browser.asking(), None, "nothing is asked");
    assert_eq!(
        second.said(
            "may be empty after a write to it failed: what it held goes into the library as \
             “drawbar-rescued-1-4.npno”."
        ),
        1
    );
    assert_eq!(names_at(&rescued(&root)), Vec::<String>::new());
    assert_eq!(root.read("drawbar-rescued-1-4.npno"), a_rescue());
    second.close();

    let third = Session::open(&root);
    let rescues: Vec<String> = root
        .names("")
        .into_iter()
        .filter(|name| name.starts_with("drawbar-rescued"))
        .collect();
    assert_eq!(rescues, ["drawbar-rescued-1-4.npno"], "taken in once");
    let kept = third.named("drawbar-rescued-1-4.npno");
    let origin = &third.bench.workspace.get(kept).unwrap().origin;
    assert!(
        matches!(origin, Origin::Rescued { at } if *at == Location::from_user(1, 4)),
        "{}",
        origin.label()
    );
    assert!(
        matches!(third.store.key(kept), Some(Key::Entity(_))),
        "an entity says where it came from"
    );
}

/// Earlier releases named a rescue `nord-rescued-…`, and one they left may be a slot's only copy.
#[test]
fn a_rescue_an_earlier_release_left_goes_into_the_library_with_its_slot_as_origin() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    first.create();
    first.close();
    fs::create_dir_all(rescued(&root)).unwrap();
    fs::write(rescued(&root).join("nord-rescued-1-4.npno"), a_rescue()).unwrap();

    let mut second = Session::open(&root);
    second.sync();
    assert_eq!(names_at(&rescued(&root)), Vec::<String>::new());
    assert_eq!(root.read("nord-rescued-1-4.npno"), a_rescue());
    second.close();

    let third = Session::open(&root);
    let kept = third.named("nord-rescued-1-4.npno");
    let origin = &third.bench.workspace.get(kept).unwrap().origin;
    assert!(
        matches!(origin, Origin::Rescued { at } if *at == Location::from_user(1, 4)),
        "{}",
        origin.label()
    );
}

/// A rescue a write leaves while the library is open goes into it once the instrument is
/// idle, once however often drawbar looks again before its copy lands.
#[test]
fn a_rescue_a_write_leaves_goes_into_the_open_library_once() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    fs::create_dir_all(rescued(&root)).unwrap();
    fs::write(rescued(&root).join("drawbar-rescued-2-3.npno"), a_rescue()).unwrap();
    for _ in 0..2 {
        session.store.rescue_due();
        session.look_for_rescues();
    }
    session.sync();
    session.store.rescue_due();
    session.look_for_rescues();
    session.sync();

    assert_eq!(names_at(&rescued(&root)), Vec::<String>::new());
    let rescues: Vec<String> = root
        .names("")
        .into_iter()
        .filter(|name| name.starts_with("drawbar-rescued"))
        .collect();
    assert_eq!(rescues, ["drawbar-rescued-2-3.npno"]);
    let kept = session.named("drawbar-rescued-2-3.npno");
    let origin = &session.bench.workspace.get(kept).unwrap().origin;
    assert!(
        matches!(origin, Origin::Rescued { at } if *at == Location::from_user(2, 3)),
        "{}",
        origin.label()
    );
}

/// A library that cannot be written leaves a rescue where it is and asks about it: it may
/// be shown or discarded, or left for the next open of a library that can take it.
#[test]
fn a_rescue_a_read_only_library_cannot_take_stays_and_is_offered() {
    let (root, later) = newer_drawbar_wrote();
    fs::create_dir_all(rescued(&root)).unwrap();
    fs::write(rescued(&root).join("drawbar-rescued-1-4.npno"), a_rescue()).unwrap();
    let mut second = Session::open(&root);
    assert!(second.store.read_only().is_some(), "opened read-only");
    let (title, answers) = second.bench.browser.asking().expect("a question is asked");
    assert_eq!(
        title,
        "A write to the instrument left “drawbar-rescued-1-4.npno”"
    );
    assert_eq!(answers, ["Later", "Show the file", "Discard"]);
    second.choose("Discard");
    let (title, _) = second.bench.browser.asking().expect("asked again");
    assert_eq!(title, "Discard “drawbar-rescued-1-4.npno”?");
    second.choose("Later");
    assert_eq!(names_at(&rescued(&root)), ["drawbar-rescued-1-4.npno"]);
    second.close();
    fs::remove_file(later).unwrap();

    let mut third = Session::open(&root);
    third.sync();
    assert_eq!(names_at(&rescued(&root)), Vec::<String>::new());
    assert_eq!(root.read("drawbar-rescued-1-4.npno"), a_rescue());
}

#[test]
fn a_rescue_that_names_its_occupant_still_says_which_slot_it_came_off() {
    let (root, _later) = newer_drawbar_wrote();
    fs::create_dir_all(rescued(&root)).unwrap();
    let name = "drawbar-rescued-1-4 (Grand).npno";
    fs::write(rescued(&root).join(name), a_rescue()).unwrap();
    let mut second = Session::open(&root);
    let acts = second.bench.browser.answer("Discard");
    let [crate::browser::Act::Rescue(rescue, _)] = acts.as_slice() else {
        panic!("{acts:?} is not one rescue's act")
    };
    assert_eq!(rescue.name, name);
    assert_eq!(rescue.slot, Some(Location::from_user(1, 4)));
}

#[test]
fn a_copy_off_a_slot_still_says_which_once_reopened() {
    let (root, fetched) = (Temp::new(), Temp::new());
    let program = Fresh::Program.bytes().unwrap();
    fs::write(fetched.at("Grand.ne5p"), &program).unwrap();
    let mut first = Session::open(&root);
    let at = Location::from_user(2, 7);
    let origin = Origin::Device {
        class: ObjectClass::Program,
        at,
    };
    let len = program.len() as u64;
    let to = LibPath::root().join("Grand.ne5p");
    first
        .bench
        .workspace
        .arrive_fetched(to, origin, fetched.at("Grand.ne5p"), len);
    first.sync();
    first.close();

    let second = Session::open(&root);
    let origin = &second.bench.workspace.get(second.only()).unwrap().origin;
    assert!(
        matches!(origin, Origin::Device { class: ObjectClass::Program, at: held } if *held == at),
        "{}",
        origin.label()
    );
}

/// Every rescue left, in this install's folder for the library and in drawbar's own data
/// where no library could take one, goes into the library that opens.
#[test]
fn every_rescue_left_goes_into_the_library_that_opens() {
    let (root, shelf) = (Temp::new(), Temp::new());
    fs::create_dir_all(rescued(&root)).unwrap();
    fs::write(rescued(&root).join("drawbar-rescued-1-4.npno"), a_rescue()).unwrap();
    fs::write(
        rescued(&root).join("drawbar-rescued-1-4 2.npno"),
        a_rescue(),
    )
    .unwrap();
    fs::write(shelf.at("drawbar-rescued-2-1.nsmp"), a_rescue()).unwrap();
    let bench = Bench::new();
    let store = Store::start(crate::testing::backend(&bench.ctx, &root));
    let mut session = Session {
        store: store.shelving(Some(shelf.0.clone())),
        timeline: Timeline::default(),
        bench,
    };
    session.opened();
    session.sync();

    assert_eq!(session.bench.browser.asking(), None, "nothing is asked");
    assert_eq!(names_at(&rescued(&root)), Vec::<String>::new());
    assert_eq!(shelf.names(""), Vec::<String>::new());
    for name in [
        "drawbar-rescued-1-4.npno",
        "drawbar-rescued-1-4 2.npno",
        "drawbar-rescued-2-1.nsmp",
    ] {
        assert_eq!(root.read(name), a_rescue(), "{name}");
    }
}

/// Rows in view are read a batch at a time, and an asset opened meanwhile goes in the next
/// read, ahead of the rows still waiting.
#[test]
fn an_asset_opened_while_rows_are_read_is_read_before_the_rest_of_them() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    for n in 0..80 {
        fs::write(root.at(&format!("Row {n:02}.ne5p")), &program).unwrap();
    }
    let mut session = Session::listed(&root);
    let ids: Vec<u64> = session.bench.workspace.listed().map(|e| e.id).collect();
    let (rows, open) = (&ids[..79], ids[79]);
    session.bench.workspace.in_view(rows.iter().copied());
    let Bench {
        workspace,
        browser,
        queue,
        log,
        ..
    } = &mut session.bench;
    session.store.ask(workspace, browser, queue, log);
    session.store.ask(workspace, browser, queue, log);
    assert_eq!(session.store.asked_files, 32, "one read in flight");
    session.bench.workspace.hurry(open);

    assert!(session.next(), "the first read answered");
    assert!(session.next(), "the next read answered");
    let workspace = &session.bench.workspace;
    assert!(
        !workspace.get(open).unwrap().unread(),
        "the open asset is read"
    );
    let waiting = rows
        .iter()
        .filter(|id| workspace.get(**id).unwrap().unread());
    assert_eq!(
        waiting.count(),
        rows.len() - 32,
        "the rest of the rows wait"
    );
}

/// A save the folder refuses, which nothing may be added to or taken from, leaves the
/// file as it was and the edit unsaved.
#[cfg(unix)]
#[test]
fn a_write_that_fails_leaves_the_file_as_it_was() {
    use std::os::unix::fs::PermissionsExt;

    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let file = root.read("untitled.ne5p");
    let mode = |mode| fs::set_permissions(&root.0, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o555);
    let edited = with_gain(&file, "96");
    let log = &mut session.bench.log;
    session
        .bench
        .workspace
        .replace_bytes(id, edited, Cause::User, log);
    session.bench.workspace.mark_saved(id);
    session.sync();
    mode(0o755);
    assert_eq!(root.read("untitled.ne5p"), file, "the file was not touched");
    assert!(
        session.bench.workspace.get(id).unwrap().is_unsaved(),
        "the edit is still unsaved"
    );
    assert_eq!(session.said("was not saved"), 1);
}

/// A save whose file could not be put in place, with another change after it and a
/// restart, leaves the file holding its old bytes or its new ones, never nothing.
#[test]
fn a_save_whose_file_could_not_be_put_in_place_leaves_a_file_through_a_restart() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let old = root.read("untitled.ne5p");
    let new = with_gain(&old, "96");
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "untitled.ne5p")));
    let log = &mut session.bench.log;
    session
        .bench
        .workspace
        .replace_bytes(id, new.clone(), Cause::User, log);
    session.bench.workspace.mark_saved(id);
    session.sync();
    assert_eq!(session.said("was not saved"), 1, "the save failed");
    assert_eq!(
        session.said("is missing"),
        0,
        "the file waits for the save to finish"
    );
    session.make_tag("Sunday");
    assert_eq!(session.said("Finished saving “untitled.ne5p”."), 1);
    session.settle();
    assert_eq!(session.said("has changed"), 0);
    let held = session.bench.workspace.get(id).expect("the asset");
    assert!(!held.is_unsaved(), "the edit is what the file holds");
    session.close();

    let again = Session::open(&root);
    let held = fs::read(root.at("untitled.ne5p")).ok();
    assert!(
        held.as_ref() == Some(&old) || held.as_ref() == Some(&new),
        "the file holds {:?} bytes",
        held.map(|bytes| bytes.len())
    );
    let entity = again.bench.workspace.get(again.only()).expect("the asset");
    assert_eq!(
        Some(entity.saved.bytes().to_vec()),
        held,
        "the asset is its file"
    );
}

/// A save that cannot be finished, as when another program put a file where it goes,
/// leaves the library read-only, saying what to move, until it is opened again.
#[test]
fn a_save_that_cannot_be_finished_leaves_the_library_read_only_until_it_opens_again() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let new = with_gain(&root.read("untitled.ne5p"), "96");
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "untitled.ne5p")));
    let log = &mut session.bench.log;
    session
        .bench
        .workspace
        .replace_bytes(id, new.clone(), Cause::User, log);
    session.bench.workspace.mark_saved(id);
    session.sync();
    fs::write(root.at("untitled.ne5p"), b"theirs").unwrap();
    session.make_tag("Sunday");
    let why = session.store.read_only().unwrap_or_default().to_string();
    assert!(
        why.contains("in the way") && why.contains("untitled.ne5p"),
        "read-only: {why:?}"
    );
    assert_eq!(session.said("read-only now"), 1);
    let later = with_gain(&new, "12");
    let log = &mut session.bench.log;
    session
        .bench
        .workspace
        .replace_bytes(id, later.clone(), Cause::User, log);
    session.close();

    fs::rename(root.at("untitled.ne5p"), root.local().join("theirs")).unwrap();
    let again = Session::open(&root);
    assert_eq!(again.store.read_only(), None);
    assert_eq!(root.read("untitled.ne5p"), new, "the save is finished");
    let entity = again.bench.workspace.get(again.only()).expect("the asset");
    assert_eq!(
        *entity.bytes, later,
        "the edit made while read-only was kept"
    );
}

/// A save the next change finishes joins Undo, before that change, and keeps what its
/// undo needs.
#[test]
fn a_save_the_next_change_finishes_can_be_undone_after_it() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let old = root.read("untitled.ne5p");
    let new = with_gain(&old, "96");
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "untitled.ne5p")));
    let log = &mut session.bench.log;
    session
        .bench
        .workspace
        .replace_bytes(id, new.clone(), Cause::User, log);
    session.bench.workspace.mark_saved(id);
    session.sync();
    session.make_tag("Sunday");
    assert_eq!(root.read("untitled.ne5p"), new, "the save is finished");
    session.undo();
    assert!(session.tag_names().is_empty(), "the tag is undone");
    assert_eq!(
        session.undo_label().as_deref(),
        Some("Undo Save “untitled.ne5p”")
    );
    session.undo();
    assert_eq!(root.read("untitled.ne5p"), old, "the save is undone");
}

#[test]
fn an_edit_made_back_after_its_save_failed_partway_is_kept_when_the_save_is_finished() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, _, first) = session.saved_once("96");
    session.settle();
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "untitled.ne5p")));
    let second = session.edit(id, "40");
    session.bench.workspace.mark_saved(id);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    assert!(session.store.sync(workspace, browser, Pass::Last));
    // No rescan comes between the save that failed and the change that finishes it.
    while session.bench.workspace.saves_asked(id) {
        assert!(session.next(), "the save answered");
    }
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.replace_bytes(id, first.clone(), Cause::User, log);

    session.make_tag("Sunday");
    session.settle();

    assert_eq!(root.read("untitled.ne5p"), second, "the save is finished");
    assert_eq!(session.bytes(id), first, "the edit made since is kept");
    assert!(session.unsaved(id), "it holds what its file does not");
    assert_eq!(session.bench.browser.asking(), None);
}

#[test]
fn a_new_file_whose_first_save_the_next_change_finishes_reads_saved() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "untitled.ne5p")));
    let id = session.create();
    session.sync();
    assert!(session.unsaved(id));

    session.make_tag("Sunday");
    session.settle();

    assert_eq!(root.read("untitled.ne5p"), session.bytes(id));
    assert!(!session.unsaved(id), "its file holds what it does");
    let edited = session.edit(id, "40");
    session.bench.workspace.mark_saved(id);
    session.sync();
    assert_eq!(root.read("untitled.ne5p"), edited, "it is saved in place");
    assert_eq!(session.bench.workspace.listed().count(), 1);
}

#[test]
fn a_save_asked_behind_a_save_whose_answer_is_lost_is_written() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, _, _) = session.saved_once("96");
    session.settle();
    session.store.fault(Fault::Unread);
    session.edit(id, "40");
    session.bench.workspace.mark_saved(id);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    assert!(session.store.sync(workspace, browser, Pass::Last));
    let third = session.edit(id, "70");
    session.bench.workspace.mark_saved(id);

    session.settle();
    session.sync();

    assert_eq!(session.bench.browser.asking(), None);
    assert_eq!(root.read("untitled.ne5p"), third);
    assert_eq!(session.bytes(id), third);
    assert!(!session.unsaved(id));
}

#[test]
fn an_undo_the_next_change_finishes_leaves_undo_at_the_step_before() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let old = root.read("untitled.ne5p");
    let log = &mut session.bench.log;
    session
        .bench
        .workspace
        .replace_bytes(id, with_gain(&old, "96"), Cause::User, log);
    session.bench.workspace.mark_saved(id);
    session.sync();
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "untitled.ne5p")));
    session.undo();
    session.make_tag("Sunday");
    assert_eq!(root.read("untitled.ne5p"), old, "the undo is finished");
    session.undo();
    assert!(session.tag_names().is_empty(), "the tag is undone");
    assert_eq!(
        session.undo_label().as_deref(),
        Some("Undo New “untitled.ne5p”")
    );
}

#[test]
fn undo_waits_while_a_change_that_failed_partway_waits_to_be_finished() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session.make_tag("Sunday");
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "untitled.ne5p")));
    session.edit(id, "96");
    session.bench.workspace.mark_saved(id);
    session.sync();
    assert_eq!(
        session.undo_label(),
        None,
        "the library would undo the save"
    );

    session.make_tag("Monday");
    session.undo();
    assert_eq!(session.tag_names(), ["Sunday"]);
    assert_eq!(
        session.undo_label().as_deref(),
        Some("Undo Save “untitled.ne5p”")
    );
}

#[test]
fn a_library_reopened_while_a_change_still_cannot_be_finished_keeps_edits() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let old = root.read("untitled.ne5p");
    session.store.fault(Fault::Refuse(|io| puts(io, "b.ne5p")));
    let rename = crate::browser::Act::RenameLocal {
        id,
        name: "b.ne5p".into(),
    };
    session.bench.act(vec![rename]);
    session.sync();
    fs::write(root.at("b.ne5p"), with_gain(&old, "96")).unwrap();
    session.make_tag("Sunday");
    assert!(
        session.store.read_only().is_some(),
        "the move cannot finish"
    );
    session.close();

    let mut again = Session::open(&root);
    assert!(
        again.store.read_only().is_some(),
        "the move still cannot finish"
    );
    let id = again.named("untitled.ne5p");
    let edit = with_gain(&old, "12");
    let log = &mut again.bench.log;
    again
        .bench
        .workspace
        .replace_bytes(id, edit.clone(), Cause::User, log);
    again.close();

    fs::remove_file(root.at("b.ne5p")).unwrap();
    let last = Session::open(&root);
    assert_eq!(last.store.read_only(), None);
    let entity = last.bench.workspace.get(last.only()).expect("the asset");
    assert_eq!(
        *entity.bytes, edit,
        "the edit made after opening read-only again was kept"
    );
}

/// A copy of a library whose hidden folder holds, in this install's own log, a change a
/// newer drawbar wrote, and the segment of the log that holds it.
pub(crate) fn newer_drawbar_wrote() -> (Temp, std::path::PathBuf) {
    use toshokan::log::{Entry, EntryKind};

    let running = Temp::new();
    let mut first = Session::open(&running);
    first.make_tag("Sunday");
    // A copy taken while it runs, before closing folds its log into a snapshot.
    let root = Temp::new();
    copy_tree(&running.0, &root.0);
    copy_tree(&running.local(), &root.local());
    let writers = fs::read_dir(root.at(".drawbar/library/writers.2")).unwrap();
    let writer = writers.map(|entry| entry.unwrap().path()).next().unwrap();
    let segment = fs::read_dir(&writer)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|file| file.extension().is_some_and(|ext| ext == "txt"))
        .expect("a segment of the writer's log");
    let held = fs::read(&segment).unwrap();
    let lines = held.split_inclusive(|byte| *byte == b'\n');
    let head = lines.filter_map(|line| Entry::parse(line).ok()).next_back();
    let head = head.expect("an entry");
    // A later build logs after this one, in a segment of its own.
    let future = toshokan::Raw::new(r#"{"kind":"from a later build"}"#).unwrap();
    let entry = Entry::encode(
        head.hash(),
        head.n() + 1,
        head.at(),
        EntryKind::Unknown(future),
    )
    .unwrap();
    fs::write(writer.join("later.txt"), entry.to_bytes()).unwrap();
    (root, writer.join("later.txt"))
}

/// A library whose hidden folder holds, in this install's own log, a change a newer
/// drawbar wrote opens read-only: this build would write past what it cannot read.
#[test]
fn a_library_a_newer_drawbar_wrote_opens_read_only() {
    let (root, _) = newer_drawbar_wrote();
    let second = Session::open(&root);
    let why = second.store.read_only().unwrap_or_default();
    assert!(why.contains("update drawbar"), "opened read-only: {why:?}");
}

#[test]
fn a_picked_folder_that_opens_read_only_is_named_in_the_message() {
    let (root, _) = newer_drawbar_wrote();
    let bench = Bench::new();
    let store = Store::start(crate::testing::backend(&bench.ctx, &root)).named("Sounds".into());
    let mut session = Session {
        store,
        timeline: Timeline::default(),
        bench,
    };
    session.opened();
    assert_eq!(session.said("The library “Sounds” opened read-only: "), 1);
    assert_eq!(session.said("This computer's library"), 0);
}

/// A library that opens read-only keeps unsaved edits, which live in this install's own
/// state and never in its folder, and leaving it loses only what it cannot keep.
#[test]
fn a_library_that_opens_read_only_keeps_unsaved_edits() {
    let (root, _) = newer_drawbar_wrote();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    assert!(session.store.read_only().is_some());
    let grand = session.named("Grand.ne5p");
    let edit = session.edit(grand, "12");
    let new = session.create();
    let name = session.bench.workspace.get(new).unwrap().name.clone();
    let unkept = session.store.unkept(&session.bench.workspace);
    assert_eq!(unkept, [name], "only what was never written");
    session.close();

    let again = Session::open(&root);
    assert!(again.store.read_only().is_some());
    let grand = again.named("Grand.ne5p");
    assert!(again.bytes(grand) == edit, "the edit is kept");
}

/// Deleting from a read-only library says the file returns only of an asset the library
/// holds a file of, which then does, and says of one it holds none of that it is gone.
#[test]
fn a_deletion_in_a_read_only_library_says_what_returns() {
    use crate::browser::{Act, Item};
    let (root, _) = newer_drawbar_wrote();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    let grand = session.named("Grand.ne5p");
    let new = session.create();
    let name = session.bench.workspace.get(new).unwrap().name.clone();
    session.poll();

    let Bench {
        browser, workspace, ..
    } = &mut session.bench;
    browser.ask_discard(&[Item::Local(grand), Item::Local(new)], workspace, vec![]);
    let note = browser.asking_note().unwrap().to_string();
    assert!(note.contains("its file stays and returns"), "{note}");
    assert!(note.contains("1 item has no file in the library"), "{note}");
    browser.answer("Later");
    for (id, returns) in [(grand, true), (new, false)] {
        let Bench {
            browser, workspace, ..
        } = &mut session.bench;
        browser.ask_delete_file(workspace.get(id).unwrap());
        let note = browser.asking_note().unwrap().to_string();
        assert_eq!(note.contains("returns when drawbar restarts"), returns);
        assert_eq!(note.contains("no file in the library"), !returns);
        let acts = browser.answer("Delete");
        assert!(matches!(acts[..], [Act::Remove(gone)] if gone == id));
        session.bench.act(acts);
        let (_, said) = session.bench.log.status();
        assert_eq!(said.contains("returns when drawbar restarts"), returns);
        assert!(session.bench.workspace.get(id).is_none());
    }
    session.close();

    let again = Session::open(&root);
    let listed = again.bench.workspace.listed();
    let listed: Vec<&str> = listed.map(|entity| entity.name.as_str()).collect();
    assert!(listed.contains(&"Grand.ne5p"), "{listed:?}");
    assert!(!listed.contains(&name.as_str()), "{listed:?}");
}

/// The question a deletion asks in a read-only library goes by the file as the frame's look
/// at the folder found it, gone or back, with nothing synced since.
#[test]
fn a_deletion_in_a_read_only_library_knows_a_file_gone_or_back() {
    use crate::browser::Item;
    let (root, _) = newer_drawbar_wrote();
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("Grand.ne5p"), &program).unwrap();
    let mut session = Session::open(&root);
    let grand = session.named("Grand.ne5p");
    session.edit(grand, "12");
    session.autosave();
    session.poll();
    for there in [true, false, true] {
        match there {
            true => fs::write(root.at("Grand.ne5p"), &program).unwrap(),
            false => fs::remove_file(root.at("Grand.ne5p")).unwrap(),
        }
        session.settle();
        session.poll();
        let folders = &session.bench.browser.folders;
        assert_eq!(folders.missing.contains(&grand), !there);
        for set in [false, true] {
            let Bench {
                browser, workspace, ..
            } = &mut session.bench;
            match set {
                true => browser.ask_discard(&[Item::Local(grand)], workspace, vec![]),
                false => browser.ask_delete_file(workspace.get(grand).unwrap()),
            }
            let note = browser.asking_note().unwrap().to_string();
            assert_eq!(
                note.contains("returns when drawbar restarts"),
                there,
                "{note}"
            );
            assert_eq!(note.contains("no file in the library"), !there, "{note}");
            browser.answer("Cancel");
        }
    }
}

/// A save where nothing may be written is held in memory only, so the edit it saved is
/// kept as a draft and comes back unsaved when the library opens again.
#[test]
fn a_save_in_a_read_only_library_keeps_its_edit_for_the_next_open() {
    let (root, _) = newer_drawbar_wrote();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    assert!(session.store.read_only().is_some());
    let grand = session.named("Grand.ne5p");
    session.edit(grand, "12");
    session.autosave();
    let saved = session.edit(grand, "34");
    session.bench.workspace.mark_saved(grand);
    session.autosave();
    let unkept = session.store.unkept(&session.bench.workspace);
    assert_eq!(unkept, Vec::<String>::new(), "the saved edit is kept");
    session.close();

    let again = Session::open(&root);
    let grand = again.named("Grand.ne5p");
    assert!(again.bytes(grand) == saved, "the saved edit is kept");
    assert!(again.bench.workspace.get(grand).unwrap().is_unsaved());
}

/// A delete that fails the same way twice is logged twice: only a commit's retries are
/// quiet.
#[test]
fn a_delete_that_fails_again_is_logged_again() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    session.create();
    session.sync();
    let failed = "Deleting “untitled.ne5p” failed: ";
    for nth in 1..=2 {
        let id = session.only();
        // A file that changed on disk since drawbar read it is left.
        let mut changed = root.read("untitled.ne5p");
        changed.push(0);
        fs::write(root.at("untitled.ne5p"), changed).unwrap();
        let Bench { workspace, log, .. } = &mut session.bench;
        workspace.remove(id, log);
        session.sync();
        assert_eq!(session.said(failed), nth);
    }
}

/// Opening a folder, looking around and rescanning writes nothing: `.drawbar/` appears
/// with the first change, here a tag.
#[test]
fn a_folder_opened_is_left_as_it_was_until_something_changes() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("Grand.ne5p"), &program).unwrap();

    let touched = || fs::metadata(&root.0).unwrap().modified().unwrap();
    let before = touched();

    let mut session = Session::open(&root);
    assert_eq!(session.store.read_only(), None);
    session.refocus();
    session.sync();
    assert_eq!(root.names(""), ["Grand.ne5p"], "nothing was added");
    assert_eq!(touched(), before, "nothing was written and removed");

    let id = session
        .bench
        .workspace
        .listed()
        .next()
        .expect("the file")
        .id;
    session.tag(&[id], "Sunday");
    session.close();
    assert_eq!(root.names(""), [".drawbar", "Grand.ne5p"]);
    assert_eq!(root.read("Grand.ne5p"), program, "the file is untouched");

    let again = Session::open(&root);
    assert_eq!(again.worn(again.only()), ["Sunday"]);
}

/// A rescan that finds several changes made outside drawbar says each in the log and all
/// of them in the status line; one delete or move is said by its own line. Only a file
/// the library says something about is followed through a move.
#[test]
fn a_rescan_reports_what_changed() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    for (name, gain) in [("Bass.ne5p", "10"), ("Keys.ne5p", "20"), ("Pad.ne5p", "30")] {
        fs::write(root.at(name), with_gain(&program, gain)).unwrap();
    }
    let mut first = Session::open(&root);
    let keys = first.named("Keys.ne5p");
    first.tag(&[keys], "Sunday");
    first.close();
    let mut session = Session::open(&root);
    fs::write(root.at("Lead.ne5p"), with_gain(&program, "40")).unwrap();
    fs::remove_file(root.at("Bass.ne5p")).unwrap();
    fs::rename(root.at("Keys.ne5p"), root.at("Organ.ne5p")).unwrap();
    session.refocus();

    assert_eq!(session.said("“Bass.ne5p” was deleted."), 1);
    assert_eq!(session.said("“Keys.ne5p” was moved to Organ.ne5p."), 1);
    assert_eq!(
        session.bench.log.status().1,
        "1 file appeared, 1 was deleted and 1 was moved in the library folder."
    );

    fs::remove_file(root.at("Pad.ne5p")).unwrap();
    session.refocus();
    assert_eq!(session.bench.log.status().1, "“Pad.ne5p” was deleted.");
}

/// An asset deleted while its first write is in flight loses its file once that write
/// answers, and a rescan meanwhile does not bring the file back as a new one.
#[test]
fn an_asset_deleted_while_its_file_is_written_goes_without_coming_back() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    let Bench {
        workspace,
        browser,
        log,
        ..
    } = &mut session.bench;
    assert!(session.store.sync(workspace, browser, Pass::Files));
    workspace.remove(id, log);
    session.store.sync(workspace, browser, Pass::Files);
    session.store.rescan();
    while session.store.scanning() {
        assert!(session.next(), "the write and the rescan answered");
    }
    session.sync();
    session.refocus();

    assert_eq!(session.bench.workspace.listed().count(), 0);
    assert_eq!(session.said("appeared in the library folder"), 0);
    assert_eq!(session.said("” was deleted."), 0);
    assert_eq!(root.names(""), [".drawbar"], "the file is gone");
}

#[test]
fn a_file_deleted_outside_goes_unless_it_holds_what_the_file_did_not() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (tagged, plain) = (session.create(), session.create());
    session.tag(&[tagged], "Sunday");
    for name in ["untitled.ne5p", "untitled 2.ne5p"] {
        fs::remove_file(root.at(name)).unwrap();
    }

    session.refocus();
    assert!(
        session.bench.workspace.get(plain).is_none(),
        "gone with its file"
    );
    assert!(
        session.bench.workspace.get(tagged).is_some(),
        "its tag is kept"
    );
    assert!(session.bench.browser.folders.missing.contains(&tagged));
    session.close();
    assert_eq!(
        root.names(""),
        [".drawbar"],
        "nothing was written back unasked"
    );

    let again = Session::open(&root);
    let lost: Vec<(u64, String)> = again
        .bench
        .browser
        .folders
        .lost()
        .iter()
        .map(|lost| (lost.id, lost.path.to_string()))
        .collect();
    let [(id, path)] = lost.as_slice() else {
        panic!("one asset is lost: {lost:?}");
    };
    assert_eq!(
        path, "untitled.ne5p",
        "the tagged file, kept by the library"
    );
    assert_eq!(again.worn(*id), ["Sunday"]);
}

#[test]
fn a_disk_holding_both_spellings_shows_both_and_renames_neither() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("c3.ne5p"), &program).unwrap();
    fs::write(root.at("C3.ne5p"), with_gain(&program, "12")).unwrap();
    if root.names("").len() < 2 {
        // A disk that ignores case cannot hold the pair at all.
        return;
    }

    let mut session = Session::open(&root);
    assert_eq!(session.bench.workspace.listed().count(), 2);
    session.refocus();
    session.close();
    assert_eq!(
        root.names(""),
        ["C3.ne5p", "c3.ne5p"],
        "nothing renamed, and nothing added"
    );
}

#[test]
fn a_move_carries_the_folder_and_what_is_in_it_and_nothing_beside_it() {
    let path = |text| LibPath::parse(text).unwrap();
    let (from, to) = (path("Cello"), path("Strings/Cello"));
    assert_eq!(
        path("Cello/c3.wav").moved(&from, &to),
        Some(path("Strings/Cello/c3.wav"))
    );
    assert_eq!(path("Cello").moved(&from, &to), Some(to.clone()));
    assert_eq!(path("Cellos/c3.wav").moved(&from, &to), None);
    assert_eq!(path("c3.wav").moved(&from, &to), None);
}

#[test]
fn a_new_asset_with_a_file_is_still_new_after_a_restart() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    first.create();
    first.close();

    let second = Session::open(&root);
    let origin = &second.bench.workspace.get(second.only()).unwrap().origin;
    assert!(matches!(origin, Origin::Fresh), "{}", origin.label());
}

#[test]
fn only_files_drawbar_opens_are_read_and_the_rest_are_listed_by_name() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("Grand.ne5p"), &program).unwrap();
    fs::create_dir(root.at("Cello")).unwrap();
    fs::write(root.at("Cello/c3.NE5P"), with_gain(&program, "12")).unwrap();
    fs::write(root.at("Cello/notes.pdf"), b"%PDF").unwrap();
    fs::write(root.at("cover.jpg"), b"not a nord file").unwrap();
    fs::write(root.at(".DS_Store"), b"hidden").unwrap();
    #[cfg(unix)]
    {
        // A file drawbar does not open is never read, so one nobody may read says nothing.
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(root.at("cover.jpg"), fs::Permissions::from_mode(0o000)).unwrap();
    }

    let session = Session::open(&root);
    let mut held: Vec<String> = session
        .bench
        .workspace
        .listed()
        .filter_map(|entity| Some(entity.path.as_ref()?.to_string()))
        .collect();
    held.sort();
    assert_eq!(
        held,
        ["Cello/c3.NE5P", "Grand.ne5p"],
        "by extension, in any case"
    );
    let others: Vec<&str> = session
        .bench
        .browser
        .folders
        .others
        .iter()
        .map(LibPath::as_str)
        .collect();
    assert_eq!(
        others,
        ["Cello/notes.pdf", "cover.jpg"],
        "no name with a dot first"
    );
    session.close();
}

/// After an open's listing nothing is read: each file is an asset under its name, of the
/// kind its name says and the length the listing gave. Only a file something asks for, a
/// row in view or one picked, is read, and then decoded off the frame.
#[test]
fn after_the_walk_nothing_is_read_until_something_asks_for_it() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("Grand.ne5p"), &program).unwrap();
    fs::write(root.at("Other.ne5p"), with_gain(&program, "12")).unwrap();
    let mut session = Session::listed(&root);
    let (grand, other) = (session.named("Grand.ne5p"), session.named("Other.ne5p"));
    for id in [grand, other] {
        let workspace = &session.bench.workspace;
        let entity = workspace.get(id).unwrap();
        assert!(entity.unread());
        assert!(entity.bytes.is_empty() && entity.entity.is_none());
        assert_eq!(Kind::of(entity), Kind::Program);
        assert_eq!(entity.size(), program.len() as u64);
        assert!(!entity.is_unsaved());
        assert!(!workspace.wanted(id));
    }
    assert_eq!(
        session.bench.workspace.reading(),
        0,
        "nothing is being read"
    );

    session.bench.workspace.in_view([grand]);
    assert_eq!(session.bench.workspace.reading(), 1);
    session.answer_reads();
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.settle_files(log);
    let entity = workspace.get(grand).unwrap();
    assert!(!entity.unread());
    assert!(matches!(entity.verify(), VerifyState::Ok));
    assert_eq!(Kind::of(entity), Kind::Program);
    assert_eq!(entity.bytes, program);
    assert!(!entity.is_unsaved());
    assert!(workspace.get(other).unwrap().unread(), "not in view");
    assert_eq!(workspace.reading(), 0);
}

/// What a listing finds is enough to search a library, narrow it by kind and count its
/// folders: a row's name, kind and size come from the listing. The files here are not
/// what their names say, and nothing reads them to find out.
#[test]
fn search_kinds_and_counts_work_on_files_not_read_yet() {
    let root = Temp::new();
    fs::create_dir_all(root.at("Sets/Deep")).unwrap();
    for (at, len) in [
        ("Grand.ne5p", 10),
        ("Sets/Gig.ne5t", 20),
        ("Sets/Deep/Pad.ne5p", 30),
        ("Piano.npno", 40),
        ("notes.pdf", 50),
    ] {
        fs::write(root.at(at), vec![0xa5; len]).unwrap();
    }
    let session = Session::listed(&root);
    let Bench {
        workspace,
        browser,
        device,
        queue,
        ..
    } = &session.bench;
    let rows = |kind| {
        let filter = crate::filter::Filter {
            kind,
            ..Default::default()
        };
        let sync = crate::bring::Rows::of(&device.state, workspace, queue);
        crate::library::rows(workspace, &device.state, &browser.tags, &filter, &sync)
    };
    let names = |rows: &[crate::library::Row]| -> Vec<(String, u64)> {
        let mut named: Vec<(String, u64)> = rows
            .iter()
            .map(|row| (row.name.clone(), row.size))
            .collect();
        named.sort();
        named
    };
    let programs = rows(Some(Kind::Program));
    assert_eq!(
        names(&programs),
        [("Grand.ne5p".into(), 10), ("Pad.ne5p".into(), 30)]
    );
    assert_eq!(names(&rows(Some(Kind::Piano))), [("Piano.npno".into(), 40)]);
    assert_eq!(names(&rows(Some(Kind::SetList))), [("Gig.ne5t".into(), 20)]);
    let all = crate::library::arrange(
        rows(None),
        "gig",
        crate::library::Column::Name,
        crate::library::Order::Up,
    );
    assert_eq!(names(&all), [("Gig.ne5t".into(), 20)]);

    let folders = &browser.folders;
    let sets = folders.id_of(&LibPath::parse("Sets").unwrap());
    let deep = folders.id_of(&LibPath::parse("Sets/Deep").unwrap());
    let counts = [None, sets, deep].map(|folder| folders.count(folder, workspace));
    assert_eq!(counts, [4, 2, 1], "the library, Sets and Sets/Deep");

    assert!(workspace.listed().all(|entity| entity.unread()));
    assert_eq!(workspace.reading(), 0, "nothing is being read");
}

/// A library of one folder, `Gig`, holding one tagged file nothing has read, and the
/// folder's id.
fn gig() -> (Temp, Session, u64, u64) {
    let root = Temp::new();
    fs::create_dir(root.at("Gig")).unwrap();
    fs::write(root.at("Gig/a.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::listed(&root);
    let id = session.only();
    let tag = session.tag(&[id], "Sunday");
    let gig = LibPath::parse("Gig").unwrap();
    let folder = session.bench.browser.folders.id_of(&gig).expect("listed");
    (root, session, folder, tag)
}

#[test]
fn a_hidden_file_deleted_in_a_folder_renamed_in_the_same_pass_waits_for_the_rename() {
    let root = Temp::new();
    fs::create_dir(root.at("Outer")).unwrap();
    fs::write(root.at("Outer/notes.pdf"), b"%PDF").unwrap();
    let mut session = Session::open(&root);
    let outer = LibPath::parse("Outer").unwrap();
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    let folder = browser.folders.id_of(&outer).expect("listed");
    browser
        .folders
        .relocate(folder, LibPath::parse("Moved").unwrap(), workspace);
    browser
        .folders
        .delete_hidden(&LibPath::parse("Moved/notes.pdf").unwrap());
    assert!(
        !session.store.sync(workspace, browser, Pass::Files),
        "the delete waits"
    );
    session.settle();
    session.sync();
    assert_eq!(root.names(""), [".drawbar", "Moved"]);
    assert_eq!(root.names("Moved"), Vec::<String>::new());
}

#[test]
fn a_hidden_file_moved_out_of_a_folder_renamed_in_the_same_pass_waits_for_the_rename() {
    let root = Temp::new();
    fs::create_dir_all(root.at("Outer/Gig")).unwrap();
    fs::write(root.at("Outer/Gig/a.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    fs::write(root.at("Outer/Gig/notes.pdf"), b"%PDF").unwrap();
    let mut session = Session::open(&root);
    let [outer, gig] = ["Outer", "Outer/Gig"].map(|at| {
        let at = LibPath::parse(at).unwrap();
        session.bench.browser.folders.id_of(&at).expect("listed")
    });
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    browser
        .folders
        .relocate(outer, LibPath::parse("Moved").unwrap(), workspace);
    session
        .bench
        .act(vec![crate::browser::Act::RemoveFolderAndHidden(gig)]);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    assert!(
        !session.store.sync(workspace, browser, Pass::Files),
        "the move waits"
    );
    session.settle();
    session.sync();
    assert_eq!(root.names(""), [".drawbar", "Moved"]);
    assert_eq!(root.names("Moved"), ["a.ne5p", "notes.pdf"]);
}

fn folder_at(session: &Session, path: &str) -> u64 {
    let at = LibPath::parse(path).unwrap();
    session.bench.browser.folders.id_of(&at).expect(path)
}

/// Rename the folder `id` to `to`, sending nothing yet.
fn relocate(session: &mut Session, id: u64, to: &str) {
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    let to = LibPath::parse(to).unwrap();
    browser.folders.relocate(id, to, workspace);
}

/// Send what this pass can, which leaves a change waiting, then everything.
fn sync_after_waiting(session: &mut Session) {
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    let done = session.store.sync(workspace, browser, Pass::Files);
    assert!(!done, "a change waits");
    session.settle();
    session.sync();
}

#[test]
fn a_folder_renamed_inside_a_folder_renamed_in_the_same_pass_waits_for_it() {
    let root = Temp::new();
    fs::create_dir_all(root.at("Outer/Gig")).unwrap();
    fs::write(root.at("Outer/Gig/b.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    fs::write(root.at("Outer/Gig/n.pdf"), b"%PDF").unwrap();
    let mut session = Session::open(&root);
    let (outer, gig) = (
        folder_at(&session, "Outer"),
        folder_at(&session, "Outer/Gig"),
    );
    relocate(&mut session, outer, "Moved");
    relocate(&mut session, gig, "Moved/Gig2");
    sync_after_waiting(&mut session);
    assert_eq!(root.names(""), [".drawbar", "Moved"]);
    assert_eq!(root.names("Moved"), ["Gig2"]);
    assert_eq!(root.names("Moved/Gig2"), ["b.ne5p", "n.pdf"]);
    assert_eq!(session.said(" failed: "), 0);
}

#[test]
fn a_folder_made_inside_a_folder_renamed_in_the_same_pass_waits_for_it() {
    let root = Temp::new();
    fs::create_dir(root.at("Outer")).unwrap();
    fs::write(root.at("Outer/b.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    let outer = folder_at(&session, "Outer");
    relocate(&mut session, outer, "Moved");
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    browser
        .folders
        .make(&LibPath::parse("Moved").unwrap(), workspace);
    sync_after_waiting(&mut session);
    assert_eq!(root.names("Moved"), ["New folder", "b.ne5p"]);
    assert_eq!(session.said(" failed: "), 0);
}

#[test]
fn removing_a_folder_inside_a_folder_renamed_in_the_same_pass_moves_its_folders_up() {
    let root = Temp::new();
    fs::create_dir_all(root.at("Outer/Gig/Set")).unwrap();
    fs::write(
        root.at("Outer/Gig/Set/b.ne5p"),
        Fresh::Program.bytes().unwrap(),
    )
    .unwrap();
    let mut session = Session::open(&root);
    let (outer, gig) = (
        folder_at(&session, "Outer"),
        folder_at(&session, "Outer/Gig"),
    );
    relocate(&mut session, outer, "Moved");
    session
        .bench
        .act(vec![crate::browser::Act::RemoveFolder(gig)]);
    sync_after_waiting(&mut session);
    assert_eq!(root.names(""), [".drawbar", "Moved"]);
    assert_eq!(root.names("Moved"), ["Set"]);
    assert_eq!(root.names("Moved/Set"), ["b.ne5p"]);
    assert_eq!(session.said(" failed: "), 0);
}

/// The disk refuses the rename, since an empty folder drawbar does not know has the
/// name. The removal sent after it removes the folder drawbar holds, never that one.
#[test]
fn removing_a_folder_whose_rename_is_unanswered_waits_for_it() {
    let (root, mut session, folder, _) = gig();
    fs::create_dir(root.at("Set")).unwrap();
    session.rename_folder(folder, "Set");
    session
        .bench
        .act(vec![crate::browser::Act::RemoveFolder(folder)]);
    sync_after_waiting(&mut session);
    assert_eq!(root.names(""), [".drawbar", "Set", "a.ne5p"]);
}

/// The disk refuses the first rename, since a folder drawbar does not know has the
/// name. The second, sent after it, renames the folder where it still is.
#[test]
fn a_rename_inside_a_refused_rename_of_the_same_pass_lands_where_the_folder_is() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::create_dir_all(root.at("Outer/Gig")).unwrap();
    fs::write(root.at("Outer/Gig/b.ne5p"), &program).unwrap();
    let mut session = Session::open(&root);
    let (outer, gig) = (
        folder_at(&session, "Outer"),
        folder_at(&session, "Outer/Gig"),
    );
    let b = session.only();
    fs::create_dir(root.at("Moved")).unwrap();
    fs::write(root.at("Moved/theirs.pdf"), b"theirs").unwrap();
    relocate(&mut session, outer, "Moved");
    relocate(&mut session, gig, "Moved/Gig2");
    sync_after_waiting(&mut session);
    assert_eq!(root.names("Moved"), ["theirs.pdf"], "theirs is untouched");
    assert_eq!(root.names("Outer/Gig2"), ["b.ne5p"]);
    assert_eq!(session.path(b).as_deref(), Some("Outer/Gig2/b.ne5p"));

    let edited = with_gain(&program, "12");
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.replace_bytes(b, edited.clone(), Cause::User, log);
    workspace.mark_saved(b);
    session.sync();
    assert!(root.read("Outer/Gig2/b.ne5p") == edited, "the save landed");
}

/// Two renames of one folder, the second sent before the first answers. The disk
/// refuses the first, since a folder drawbar does not know has the name; that folder is
/// left alone, and the second renames the folder drawbar holds.
#[test]
fn a_second_rename_waits_for_a_first_the_disk_refuses() {
    let (root, mut session, folder, tag) = gig();
    let id = session.only();
    fs::create_dir(root.at("Set")).unwrap();
    fs::write(root.at("Set/theirs.pdf"), b"theirs").unwrap();
    session.rename_folder(folder, "Set");
    session.rename_folder(folder, "Sets");
    session.settle();
    session.sync();
    assert_eq!(root.names(""), [".drawbar", "Set", "Sets"]);
    assert_eq!(root.names("Set"), ["theirs.pdf"], "theirs is untouched");
    assert_eq!(root.names("Sets"), ["a.ne5p"]);
    assert_eq!(session.only(), id);
    assert_eq!(session.path(id).as_deref(), Some("Sets/a.ne5p"));
    assert!(session.bench.browser.tags.worn(id).contains(&tag));
    assert_eq!(session.said("Renaming “Gig” failed: "), 1);
}

#[test]
fn a_second_rename_waits_for_a_first_that_lands() {
    let (root, mut session, folder, tag) = gig();
    let id = session.only();
    session.rename_folder(folder, "Set");
    session.rename_folder(folder, "Sets");
    session.settle();
    session.sync();
    assert_eq!(root.names(""), [".drawbar", "Sets"]);
    assert_eq!(root.names("Sets"), ["a.ne5p"]);
    assert_eq!(session.path(id).as_deref(), Some("Sets/a.ne5p"));
    assert!(session.bench.browser.tags.worn(id).contains(&tag));
    assert_eq!(session.said(" failed: "), 0);
}

/// A file moved into a folder whose rename has not answered waits for it. Where the
/// disk refuses the rename, the file goes into the folder under its old name, never into
/// the folder outside drawbar that has the new one.
#[test]
fn a_file_moved_into_a_folder_whose_rename_is_unanswered_waits_for_it() {
    let (root, mut session, folder, _) = gig();
    fs::write(
        root.at("f.ne5p"),
        with_gain(&Fresh::Program.bytes().unwrap(), "12"),
    )
    .unwrap();
    session.refocus();
    let id = session.named("f.ne5p");
    fs::create_dir(root.at("Set")).unwrap();
    fs::write(root.at("Set/theirs.pdf"), b"theirs").unwrap();
    session.rename_folder(folder, "Set");
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    browser.folders.file(workspace, id, Some(folder));
    assert_eq!(
        workspace.get(id).unwrap().path,
        LibPath::parse("Set/f.ne5p")
    );
    assert!(
        !session.store.sync(workspace, browser, Pass::Files),
        "the move waits"
    );
    session.settle();
    session.sync();
    assert_eq!(root.names("Set"), ["theirs.pdf"], "theirs is untouched");
    assert_eq!(root.names("Gig"), ["a.ne5p", "f.ne5p"]);
    assert_eq!(session.path(id).as_deref(), Some("Gig/f.ne5p"));
}

/// A folder renamed while a rename of a file in it has not answered waits for it. Where
/// the disk refuses the file's rename, since a file drawbar does not know has the name,
/// the file keeps its old name inside the renamed folder, with its tag.
#[test]
fn a_folder_renamed_while_a_file_in_it_is_renamed_waits_for_it() {
    let (root, mut session, folder, tag) = gig();
    let id = session.only();
    fs::write(root.at("Gig/b.ne5p"), b"theirs").unwrap();
    session
        .bench
        .workspace
        .place(id, LibPath::parse("Gig/b.ne5p").unwrap());
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);
    session.rename_folder(folder, "Set");
    session.settle();
    session.sync();
    assert_eq!(root.names(""), [".drawbar", "Set"]);
    assert_eq!(root.names("Set"), ["a.ne5p", "b.ne5p"]);
    assert_eq!(fs::read(root.at("Set/b.ne5p")).unwrap(), b"theirs");
    assert_eq!(session.path(id).as_deref(), Some("Set/a.ne5p"));
    assert!(session.bench.browser.tags.worn(id).contains(&tag));
    assert_eq!(session.said(" failed: "), 1);
}

#[test]
fn acting_on_a_file_not_read_yet_reads_and_decodes_it_first() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("Grand.ne5p"), &program).unwrap();
    let mut session = Session::listed(&root);
    let grand = session.named("Grand.ne5p");

    let open = crate::browser::Act::Open(crate::browser::Item::Local(grand));
    session.bench.act(vec![open]);
    assert!(!session.bench.tabs.holds(grand), "not before it is read");
    assert!(session.bench.workspace.wanted(grand));
    session.answer_reads();
    assert!(session.bench.workspace.get(grand).unwrap().reading());
    session.bench.act(Vec::new());
    assert!(session.bench.tabs.holds(grand), "its tab is open");
    let entity = session.bench.workspace.get(grand).unwrap();
    assert_eq!(Kind::of(entity), Kind::Program);
    assert!(matches!(entity.verify(), VerifyState::Ok));
    assert_eq!(entity.bytes, program);
}

/// Everything drawbar holds whole is in memory, so it reads only so much of one library.
/// A file past that is listed like any other, and a read of it is refused before
/// anything is read, and says why. The file here is sparse, so it takes no room on disk.
#[test]
fn a_file_past_the_most_drawbar_reads_is_listed_and_its_read_refused() {
    let root = Temp::new();
    let huge = fs::File::create(root.at("Huge.nsmp")).unwrap();
    huge.set_len(MOST_BYTES + 1).unwrap();
    drop(huge);
    fs::write(root.at("Small.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();

    let session = Session::open(&root);
    let names: Vec<&str> = session
        .bench
        .workspace
        .listed()
        .map(|entity| entity.name.as_str())
        .collect();
    assert_eq!(names, ["Huge.nsmp", "Small.ne5p"]);
    let huge = session
        .bench
        .workspace
        .get(session.named("Huge.nsmp"))
        .unwrap();
    assert!(huge.unread());
    assert_eq!(huge.size(), MOST_BYTES + 1);
    let verify = huge.verify();
    let VerifyState::NotRead(why) = &verify else {
        panic!("{}", verify.detail());
    };
    assert!(why.contains("at most 1 GiB"), "{why}");
    let small = session.bench.workspace.get(session.named("Small.ne5p"));
    assert!(matches!(small.unwrap().verify(), VerifyState::Ok));
}

/// Reads in flight count against what drawbar holds whole, so two asked one after the
/// other never read past it together. A read refused for want of room is asked for again
/// once room frees, here as an asset held whole is removed.
#[test]
fn a_read_refused_for_room_waits_for_room_and_reads_in_flight_count() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let len = program.len() as u64;
    for (name, gain) in [("A.ne5p", "12"), ("B.ne5p", "24"), ("C.ne5p", "36")] {
        fs::write(root.at(name), with_gain(&program, gain)).unwrap();
    }
    let mut session = Session::listed(&root);
    let budget = 2 * len + 1;
    session.store.budget(budget);
    let [a, b, c] = ["A.ne5p", "B.ne5p", "C.ne5p"].map(|name| session.named(name));

    session.bench.workspace.in_view([a]);
    let Bench {
        workspace,
        browser,
        queue,
        log,
        ..
    } = &mut session.bench;
    session.store.ask(workspace, browser, queue, log);
    session.bench.workspace.in_view([b, c]);
    session.answer_reads();
    let workspace = &session.bench.workspace;
    assert!(
        workspace.held_whole() <= budget,
        "{} held",
        workspace.held_whole()
    );
    let unread: Vec<u64> = [a, b, c]
        .into_iter()
        .filter(|id| workspace.get(*id).unwrap().unread())
        .collect();
    assert_eq!(unread, [c]);
    let verify = workspace.get(c).unwrap().verify();
    let VerifyState::NotRead(why) = &verify else {
        panic!("{}", verify.detail());
    };
    assert!(why.contains("at most 1 GiB"), "{why}");

    session.answer_reads();
    assert!(
        session.bench.workspace.get(c).unwrap().unread(),
        "no room yet"
    );
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.remove(a, log);
    session.answer_reads();
    let entity = session.bench.workspace.get(c).unwrap();
    assert!(!entity.unread(), "read once there is room");
    assert_eq!(*entity.saved.bytes(), with_gain(&program, "36"));
}

/// Past the budget, a read lets go of the clean assets needed least recently, each unread
/// again until something needs it, and never of one that is unsaved, waiting to be sent,
/// or needed now. Where nothing else can go, the read is refused, and is read once
/// something can.
#[test]
fn a_read_past_the_budget_lets_go_of_the_assets_needed_least_recently() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let len = program.len() as u64;
    let names = ["A.ne5p", "B.ne5p", "C.ne5p", "D.ne5p", "E.ne5p", "F.ne5p"];
    let files: Vec<Vec<u8>> = (1..=6)
        .map(|n| with_gain(&program, &(n * 12).to_string()))
        .collect();
    for (name, bytes) in names.iter().zip(&files) {
        fs::write(root.at(name), bytes).unwrap();
    }
    let mut session = Session::listed(&root);
    let budget = 5 * len + 1;
    session.store.budget(budget);
    let [a, b, c, d, e, f] = names.map(|name| session.named(name));
    let unread = |session: &Session| -> Vec<u64> {
        let listed = session.bench.workspace.listed();
        listed
            .filter(|entity| entity.unread())
            .map(|entity| entity.id)
            .collect()
    };

    session.read(&[a]);
    session.later();
    session.read(&[b, c, d, e]);
    session.later();
    session.read(&[f]);
    assert_eq!(unread(&session), [a], "the one needed least recently");
    let evicted = session.bench.workspace.get(a).unwrap();
    assert!(evicted.bytes.is_empty() && evicted.entity.is_none());
    assert_eq!(evicted.verify().note(), None, "it still draws as read");
    assert_eq!(Kind::of(evicted), Kind::Program);
    assert!(evicted.saved.crc32().is_some(), "it still matches its slot");
    assert!(session.bench.workspace.held_whole() <= budget);

    let Bench {
        workspace,
        device,
        queue,
        log,
        ..
    } = &mut session.bench;
    workspace.replace_bytes(b, with_gain(&program, "96"), Cause::User, log);
    device.pretend_attached();
    let slot = Location { bank: 0, slot: 0 };
    crate::queue::enqueue(workspace, device, queue, log, c, ObjectClass::Program, slot);
    assert!(queue.holds(c));
    let budget = 6 * len + 1;
    session.store.budget(budget);
    session.later();
    session.bench.workspace.in_view([e, f]);
    session.read(&[a]);
    assert_eq!(unread(&session), [d], "unsaved, queued and needed now stay");

    session.read(&[d]);
    let refused = session.bench.workspace.get(d).unwrap();
    assert!(refused.unread(), "nothing else can go");
    let verify = refused.verify();
    let VerifyState::NotRead(why) = &verify else {
        panic!("{}", verify.detail());
    };
    assert!(why.contains("at most 1 GiB"), "{why}");

    session.later();
    session.answer_reads();
    assert!(!session.bench.workspace.get(d).unwrap().unread());
    assert!(session.bench.workspace.held_whole() <= budget);
    for id in [b, c] {
        assert!(!session.bench.workspace.get(id).unwrap().unread());
    }

    session.sync();
    for (name, bytes) in names.iter().zip(&files) {
        assert_eq!(&root.read(name), bytes, "{name} was not written");
    }
}

/// Reads refused for want of room are asked for again smallest first, and once room
/// cannot be made for one, the larger ones wait without another pass over every asset.
#[test]
fn reads_waiting_for_room_look_for_it_once_a_frame() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let len = program.len() as u64;
    let names: Vec<String> = (0..12).map(|n| format!("P{n:02}.ne5p")).collect();
    for (n, name) in names.iter().enumerate() {
        fs::write(root.at(name), with_gain(&program, &(n * 3).to_string())).unwrap();
    }
    let mut session = Session::listed(&root);
    session.store.budget(2 * len + 1);
    let ids: Vec<u64> = names.iter().map(|name| session.named(name)).collect();
    session.read(&ids[..2]);
    session.read(&ids);
    let refused = ids.iter().filter(|id| {
        let entity = session.bench.workspace.get(**id).unwrap();
        entity.unread()
    });
    assert_eq!(refused.count(), 10, "only two fit, and both are needed now");

    session.store.looked_for_room = 0;
    session.read(&ids);
    assert_eq!(
        session.store.looked_for_room, 1,
        "one pass, not one per read"
    );
}

/// Once the library is listed, each file the library tracks, here by a tag, is read and
/// decoded in the background, so it can match its slot before anything shows it. A file
/// the library does not track waits until something needs it.
#[test]
fn after_open_a_tracked_file_is_read_without_being_asked() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("Tagged.ne5p"), with_gain(&program, "12")).unwrap();
    fs::write(root.at("Plain.ne5p"), with_gain(&program, "24")).unwrap();
    let mut first = Session::listed(&root);
    let tagged = first.named("Tagged.ne5p");
    first.tag(&[tagged], "Sunday");
    first.close();

    let mut second = Session::listed(&root);
    let tagged = second.named("Tagged.ne5p");
    second.answer_reads();
    let Bench { workspace, log, .. } = &mut second.bench;
    workspace.settle_files(log);
    let entity = workspace.get(tagged).unwrap();
    assert!(!entity.unread(), "read without being asked");
    assert!(matches!(entity.verify(), VerifyState::Ok));
    assert!(entity.saved.crc32().is_some(), "it can match its slot");
    let plain = second.named("Plain.ne5p");
    assert!(second.bench.workspace.get(plain).unwrap().unread());
}

/// Past the budget, files the library does not track go before those it tracks, whenever
/// they were needed. A read in the background lets go of no tracked file: one with no
/// room is left unread, as if never asked for, until something needs it.
#[test]
fn untracked_files_go_before_tracked_ones_at_the_budget() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let len = program.len() as u64;
    let names = ["T1.ne5p", "T2.ne5p", "T3.ne5p", "U.ne5p", "V.ne5p"];
    for (n, name) in names.iter().enumerate() {
        fs::write(
            root.at(name),
            with_gain(&program, &(12 * n + 12).to_string()),
        )
        .unwrap();
    }
    let mut first = Session::listed(&root);
    let tracked: Vec<u64> = names[..3].iter().map(|name| first.named(name)).collect();
    first.tag(&tracked, "Sunday");
    first.close();

    let mut second = Session::within(&root, 2 * len + 1);
    second.answer_reads();
    let unread = |session: &Session| -> Vec<String> {
        let listed = session.bench.workspace.listed();
        let unread = listed.filter(|entity| entity.unread());
        let mut names: Vec<String> = unread.map(|entity| entity.name.clone()).collect();
        names.sort();
        names
    };
    assert_eq!(unread(&second), ["T3.ne5p", "U.ne5p", "V.ne5p"]);
    let t3 = second.bench.workspace.get(second.named("T3.ne5p")).unwrap();
    assert_eq!(
        t3.verify().note(),
        Some("reading…"),
        "not refused, only left"
    );

    let [u, v] = ["U.ne5p", "V.ne5p"].map(|name| second.named(name));
    second.read(&[u]);
    assert_eq!(unread(&second), ["T1.ne5p", "T3.ne5p", "V.ne5p"]);
    second.later();
    second.read(&[v]);
    assert_eq!(
        unread(&second),
        ["T1.ne5p", "T3.ne5p", "U.ne5p"],
        "U was needed after T2, and goes first"
    );
}

/// A file read and not edited is held once: the asset's bytes and what it was saved as
/// are one allocation, counted once against what drawbar holds whole. An edit holds a
/// second copy, and a revert lets it go.
#[test]
fn a_clean_asset_holds_its_bytes_once() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let len = program.len() as u64;
    fs::write(root.at("Grand.ne5p"), &program).unwrap();
    let mut session = Session::open(&root);
    let id = session.named("Grand.ne5p");
    let held = |session: &Session| {
        let workspace = &session.bench.workspace;
        let entity = workspace.get(id).unwrap();
        let shared = entity.bytes.shares(entity.saved.bytes());
        (shared, workspace.held_whole())
    };
    assert_eq!(held(&session), (true, len));

    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.replace_bytes(id, with_gain(&program, "96"), Cause::User, log);
    assert_eq!(held(&session), (false, 2 * len));

    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.revert(id, log);
    assert_eq!(held(&session), (true, len));
    assert_eq!(session.bench.workspace.get(id).unwrap().bytes, program);
}

/// A piano library the size a vendor ships: three strokes, each of the most blocks a
/// stroke record can state, about 200 MB in all.
/// A row drawn for a resting piano reads its index and nothing more: its checksum waits
/// until it is opened, which reads it through.
#[test]
fn a_drawn_row_of_a_resting_piano_is_not_read_through_until_it_is_opened() {
    let root = Temp::new();
    fs::write(root.at("Grand.npno"), large_piano()).unwrap();
    let mut session = Session::listed(&root);
    let id = session.only();
    session.bench.workspace.in_view([id]);
    session.answer_reads();
    session.bench.workspace.settle_files(&mut session.bench.log);
    let entity = session.bench.workspace.get(id).unwrap();
    let file = entity.rests().expect("rests in its file").clone();
    assert_eq!(entity.verify().badge(), "not checked");
    assert_eq!(file.take_reads(), [], "read past its index");
    assert_eq!(file.take_checks(), 0, "read through for its checksum");

    session.bench.workspace.hurry(id);
    session.bench.workspace.settle_files(&mut session.bench.log);
    let entity = session.bench.workspace.get(id).unwrap();
    assert_eq!(entity.verify().badge(), "ok");
    assert_eq!(file.take_checks(), 1, "opening reads it through");
}

fn large_piano() -> Vec<u8> {
    use drawbar_format::formats::npno::synthetic::{take, Build};
    use drawbar_format::formats::npno::Bank;

    const ROOTS: [u8; 3] = [48, 60, 72];
    Build {
        version: 0x464,
        channels: 1,
        takes: ROOTS
            .into_iter()
            .map(|root| take(root, Bank::Attack, 0, u16::MAX))
            .collect(),
        map: (21..=108)
            .map(|key: u8| {
                let root = ROOTS.into_iter().min_by_key(|root| root.abs_diff(key));
                (key, root.expect("three roots"))
            })
            .collect(),
    }
    .bytes()
    .expect("the builder lays out a library")
}

/// A piano library of a vendor's size opens resting in its file: the frame reads none of
/// its body, its document draws from the index while its row still says it is being
/// checked, and the check answers off the frame.
#[test]
fn a_large_piano_opens_and_draws_before_its_check_answers() {
    let root = Temp::new();
    let bytes = large_piano();
    let len = bytes.len() as u64;
    assert!(len > 200_000_000, "{len} bytes is a vendor's size");
    fs::write(root.at("Grand.npno"), &bytes).unwrap();
    drop(bytes);

    let mut session = Session::listed(&root);
    session.ask_all();
    let id = session.only();
    let entity = session.bench.workspace.get(id).unwrap();
    assert!(entity.rests().is_some(), "it rests in its file");
    assert!(entity.bytes.is_empty() && entity.saved.bytes().is_empty());
    assert_eq!(entity.size(), len);
    assert_eq!(entity.verify().note(), Some("checking…"));
    let file = entity.rests().unwrap().clone();

    let words = session.document(id);
    assert!(
        words.iter().any(|word| word == "npno 6.x"),
        "the header reads the index: {words:?}"
    );
    assert_eq!(file.take_reads(), [], "the frame read none of its body");

    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.settle_files(log);
    let entity = workspace.get(id).unwrap();
    assert!(matches!(entity.verify(), VerifyState::Checked));
    assert_eq!(log.levels("checksum ok"), [Level::Detail]);
    assert_eq!(entity.verify().note(), None);
    assert!(
        entity.saved.crc32().is_some(),
        "a slot holding it can be matched"
    );
    assert!(entity.sendable().is_ok());
}

/// A piano library whose body no longer matches its checksum opens like any other,
/// resting in its file, and its row says it failed once the check answers. Nothing sends
/// it, and its index is no longer trusted to make it a piano.
#[test]
fn a_corrupted_pianos_tab_closes_once_it_fails_verification() {
    let root = Temp::new();
    let mut bytes = drawbar_format::formats::npno::synthetic::Build::new()
        .bytes()
        .unwrap();
    let last = bytes.len() - 1;
    bytes[last] ^= 0xff;
    fs::write(root.at("Broken.npno"), &bytes).unwrap();

    let mut session = Session::listed(&root);
    session.ask_all();
    let id = session.only();
    let entity = session.bench.workspace.get(id).unwrap();
    assert!(entity.rests().is_some());
    assert_eq!(entity.verify().note(), Some("checking…"));
    assert_eq!(Kind::of(entity), Kind::Piano);
    let open = || crate::browser::Act::Open(crate::browser::Item::Local(id));
    session.bench.act(vec![open()]);
    assert!(session.bench.tabs.holds(id), "not known to be unsound yet");

    let Bench {
        workspace,
        browser,
        tabs,
        log,
        ..
    } = &mut session.bench;
    workspace.settle_files(log);
    let entity = workspace.get(id).unwrap();
    assert_eq!(entity.verify().note(), Some("failed verification"));
    assert!(entity.sendable().is_err());
    assert_eq!(Kind::of(entity), Kind::Other);
    tabs.prune(workspace, &browser.folders, &browser.sessions);
    assert!(!tabs.holds(id));
    session.bench.act(vec![open()]);
    assert!(!session.bench.tabs.holds(id), "known now");
}

impl Session {
    /// How many files have been asked of the library to read, in the background or for
    /// something that needs them.
    fn reads(&self) -> usize {
        self.store.asked_files
    }
}

/// As a library opens, the WAVs it lists are skimmed in their files, so a folder of WAVs
/// stating one shape is known as a session with none of their audio read.
#[test]
fn a_session_is_known_as_the_library_opens_without_reading_its_wavs() {
    use drawbar_format::wav;
    let root = Temp::new();
    fs::create_dir_all(root.at("Ivy")).unwrap();
    let settings = wav::Settings {
        shape: Some(drawbar_format::take::folder::SetShape::PerNote),
        ..wav::Settings::default()
    };
    let stated = wav::with_settings(&crate::testing::wav_bytes(), &settings).unwrap();
    fs::write(root.at("Ivy/C3.wav"), &stated).unwrap();
    fs::write(root.at("Ivy/D3.wav"), &stated).unwrap();
    fs::write(root.at("Plain.wav"), crate::testing::wav_bytes()).unwrap();

    let mut session = Session::listed(&root);
    let ivy = (session.bench.browser.folders)
        .id_of(&LibPath::parse("Ivy").unwrap())
        .unwrap();
    for _ in 0..100 {
        let Bench {
            workspace, browser, ..
        } = &mut session.bench;
        browser.sessions.refresh(&browser.folders, workspace);
        if browser.sessions.holds(ivy) {
            break;
        }
        session.poll();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(session.bench.browser.sessions.holds(ivy));
    let workspace = &session.bench.workspace;
    assert!(
        workspace.listed().all(|entity| entity.unread()),
        "nothing read"
    );
}

/// Which projects name a WAV is answered from what was read of them this session,
/// without reading them again. A project not read yet is said to be unknown.
#[test]
fn the_projects_naming_a_wav_are_answered_from_what_was_read() {
    use drawbar_format::formats::nsmpproj::{NewZone, Project};

    let root = Temp::new();
    fs::create_dir_all(root.at("Marimba/audio")).unwrap();
    let zone = NewZone {
        path: "audio/c4.wav".into(),
        sample_rate: 44_100,
        frames: 44_100,
        root_key: 60,
    };
    let project = Project::new("Marimba", &[zone], 0).unwrap();
    let bytes = drawbar_format::to_bytes(&drawbar_format::Entity::SampleProject(project)).unwrap();
    fs::write(root.at("Marimba/Marimba.nsmpproj"), bytes).unwrap();
    fs::write(root.at("Marimba/audio/c4.wav"), crate::testing::wav_bytes()).unwrap();
    let wav = LibPath::parse("Marimba/audio/c4.wav").unwrap();

    let mut session = Session::listed(&root);
    let id = session.named("Marimba.nsmpproj");
    let naming = session.bench.workspace.projects_naming(&wav);
    assert_eq!(
        (naming.by, naming.unknown),
        (vec![], vec![id]),
        "not read yet"
    );
    session.read_all();
    let naming = session.bench.workspace.projects_naming(&wav);
    assert_eq!(naming.by, [id], "read this session");
    let elsewhere = LibPath::parse("audio/c4.wav").unwrap();
    assert!(session
        .bench
        .workspace
        .projects_naming(&elsewhere)
        .by
        .is_empty());
}

/// A reopen knows nothing of what the last session read: every file is unread, a row is
/// read only once it is drawn, and closing kept no summary anywhere, in the library or in
/// this install's own state for it.
#[test]
fn a_reopen_reads_summaries_only_for_drawn_rows_and_nothing_was_kept() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("Grand.ne5p"), &program).unwrap();
    fs::write(root.at("Upright.ne5p"), with_gain(&program, "12")).unwrap();
    let local = |root: &Temp| -> Vec<String> {
        let mut found = Vec::new();
        let mut dirs = vec![root.local()];
        while let Some(dir) = dirs.pop() {
            for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
                match entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    true => dirs.push(entry.path()),
                    false => found.push(entry.file_name().to_string_lossy().into_owned()),
                }
            }
        }
        found.sort();
        found
    };
    let first = Session::open(&root);
    let before = local(&root);
    first.close();
    assert_eq!(root.names(""), ["Grand.ne5p", "Upright.ne5p"]);
    let after = local(&root);
    assert!(
        after
            .iter()
            .all(|name| before.contains(name) || !name.contains("cache")),
        "{after:?}"
    );

    let mut second = Session::listed(&root);
    let rows: Vec<u64> = second
        .bench
        .workspace
        .listed()
        .map(|entity| entity.id)
        .collect();
    for id in &rows {
        let entity = second.bench.workspace.get(*id).unwrap();
        assert!(
            entity.unread() && entity.reading(),
            "{}: nothing known",
            entity.name
        );
    }
    assert_eq!(second.reads(), 0, "nothing is read before a row is drawn");
    let grand = second.named("Grand.ne5p");
    second.bench.workspace.in_view([grand]);
    second.answer_reads();
    assert_eq!(second.reads(), 1, "the drawn row is read");
    let upright = second.named("Upright.ne5p");
    assert!(second.bench.workspace.get(upright).unwrap().unread());
}

#[test]
fn a_dropped_file_drawbar_does_not_open_is_refused_and_writes_nothing() {
    let (root, outside) = (Temp::new(), Temp::new());
    fs::write(outside.at("scan.pdf"), b"%PDF-1.7").unwrap();
    let mut session = Session::open(&root);
    session.bench.act(vec![crate::browser::Act::Take {
        from: outside.at("scan.pdf"),
        dir: LibPath::root(),
        name: "scan.pdf".into(),
    }]);
    session.sync();

    assert!(root.names("").is_empty(), "{:?}", root.names(""));
    assert_eq!(session.bench.workspace.listed().count(), 0);
    assert_eq!(
        session.said("Not imported, since drawbar does not open this kind of file: “scan.pdf”."),
        1
    );
}

#[test]
fn a_mixed_drop_brings_the_sound_in_and_refuses_the_rest() {
    let (root, outside) = (Temp::new(), Temp::new());
    let program = Fresh::Program.bytes().unwrap();
    fs::write(outside.at("Grand.ne5p"), &program).unwrap();
    fs::write(outside.at("scan.pdf"), b"%PDF-1.7").unwrap();
    let mut session = Session::open(&root);
    let take = |name: &str| crate::browser::Act::Take {
        from: outside.at(name),
        dir: LibPath::root(),
        name: name.into(),
    };
    session
        .bench
        .act(vec![take("scan.pdf"), take("Grand.ne5p")]);
    session.sync();

    assert_eq!(root.names(""), [".drawbar", "Grand.ne5p"]);
    assert_eq!(root.read("Grand.ne5p"), program);
    assert_eq!(
        session.said("Not imported, since drawbar does not open this kind of file: “scan.pdf”."),
        1
    );
}

/// Each file copied in is said by its name, and one copied over twice each time.
#[test]
fn a_file_copied_in_is_said_each_time_it_lands() {
    let (root, outside) = (Temp::new(), Temp::new());
    fs::write(outside.at("In.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    let take = |name: &str| crate::browser::Act::Take {
        from: outside.at("In.ne5p"),
        dir: LibPath::root(),
        name: name.into(),
    };
    session.bench.act(vec![take("a.ne5p"), take("b.ne5p")]);
    session.sync();
    let id = session.named("a.ne5p");
    for landed in 2..4 {
        let from = outside.at("In.ne5p");
        session
            .bench
            .act(vec![crate::browser::Act::TakeOver { id, from }]);
        session.sync();
        assert_eq!(session.said("“a.ne5p” is on this computer."), landed);
    }
    assert_eq!(session.said("“b.ne5p” is on this computer."), 1);
}

/// A file from outside is copied into the folder it was dropped on, and left where it
/// came from. The copy of a sample instrument rests, never held whole, and the copy of a
/// small file is read as any file of the library's own once something needs it.
#[test]
fn a_file_from_outside_is_copied_in_and_read_as_the_librarys_own() {
    let (root, outside) = (Temp::new(), Temp::new());
    fs::create_dir(root.at("Gigs")).unwrap();
    let (sample, program) = (
        crate::testing::sample_bytes(),
        Fresh::Program.bytes().unwrap(),
    );
    fs::write(outside.at("Marimba.nsmp"), &sample).unwrap();
    fs::write(outside.at("Grand.ne5p"), &program).unwrap();
    let mut session = Session::open(&root);
    let gigs = LibPath::parse("Gigs").unwrap();
    session.bench.act(vec![
        crate::browser::Act::Take {
            from: outside.at("Marimba.nsmp"),
            dir: gigs.clone(),
            name: "Marimba.nsmp".into(),
        },
        crate::browser::Act::Take {
            from: outside.at("Grand.ne5p"),
            dir: LibPath::root(),
            name: "Grand.ne5p".into(),
        },
    ]);
    session.sync();

    assert_eq!(root.read("Gigs/Marimba.nsmp"), sample);
    assert_eq!(root.read("Grand.ne5p"), program);
    assert_eq!(
        outside.read("Marimba.nsmp"),
        sample,
        "the outside file stays"
    );
    let marimba = session.named("Marimba.nsmp");
    let entity = session.bench.workspace.get(marimba).unwrap();
    assert_eq!(session.path(marimba).as_deref(), Some("Gigs/Marimba.nsmp"));
    assert!(entity.rests().is_some(), "the copy rests in its file");
    assert_eq!(entity.held_whole(), 0);

    let grand = session.named("Grand.ne5p");
    assert!(session.bench.workspace.get(grand).unwrap().unread());
    session.read(&[grand]);
    assert_eq!(session.bytes(grand), program);
    assert_eq!(session.said("is on this computer"), 2);
}

/// A stored bundle of `members`, as `(archive path, file)`.
fn bundle_of(members: &[(&str, &[u8])]) -> Vec<u8> {
    use drawbar_format::bundle::archive::{DosTime, Entry, Writer};
    let mut writer = Writer::new(Vec::new());
    for (path, bytes) in members {
        let size = u32::try_from(bytes.len()).unwrap();
        let crc = drawbar_format::crc::crc32(bytes);
        let entry = Entry::new(path.to_string(), size, crc, DosTime::default());
        writer.member(entry, &mut &bytes[..]).unwrap();
    }
    writer.finish(&[]).unwrap()
}

/// A bundle from outside unpacks into a new folder named after it, beside one that
/// already has its name, each member copied out under its own name and the manifest
/// left behind.
#[test]
fn a_bundle_from_outside_unpacks_into_a_new_flat_folder() {
    let (root, outside) = (Temp::new(), Temp::new());
    fs::create_dir(root.at("Gig")).unwrap();
    let (sample, program) = (
        crate::testing::sample_bytes(),
        Fresh::Program.bytes().unwrap(),
    );
    let bundle = bundle_of(&[
        ("Samp Lib/Samp Lib/Marimba.nsmp", &sample),
        ("Program/Bank 1/Grand.ne5p", &program),
        ("meta.xml", b"<bundle/>"),
    ]);
    fs::write(outside.at("Gig.ne5pbundle"), &bundle).unwrap();
    let mut session = Session::open(&root);
    session.bench.act(vec![crate::browser::Act::Take {
        from: outside.at("Gig.ne5pbundle"),
        dir: LibPath::root(),
        name: "Gig.ne5pbundle".into(),
    }]);
    let unbundled = loop {
        session.bench.workspace.poll(&mut session.bench.log);
        let unbundled = session.bench.workspace.take_unbundled();
        if !unbundled.is_empty() {
            break unbundled;
        }
        std::thread::yield_now();
    };
    let unpack = unbundled.into_iter().map(crate::browser::Act::Unpack);
    session.bench.act(unpack.collect());
    session.sync();

    assert_eq!(root.names("Gig 2"), ["Grand.ne5p", "Marimba.nsmp"]);
    assert_eq!(root.read("Gig 2/Marimba.nsmp"), sample);
    assert_eq!(root.read("Gig 2/Grand.ne5p"), program);
    assert!(
        !root.at("Gig.ne5pbundle").exists(),
        "the bundle is not kept"
    );
}

#[test]
fn a_damaged_member_of_a_bundle_is_refused_and_the_rest_arrive() {
    let (root, outside) = (Temp::new(), Temp::new());
    let (sample, program) = (
        crate::testing::sample_bytes(),
        Fresh::Program.bytes().unwrap(),
    );
    let mut bundle = bundle_of(&[
        ("Samp Lib/Samp Lib/Marimba.nsmp", &sample),
        ("Program/Bank 1/Grand.ne5p", &program),
    ]);
    let in_bundle = bundle
        .windows(sample.len())
        .position(|w| w == sample.as_slice())
        .unwrap();
    bundle[in_bundle + sample.len() / 2] ^= 1;
    fs::write(outside.at("Gig.ne5pbundle"), &bundle).unwrap();
    let mut session = Session::open(&root);
    session.bench.act(vec![crate::browser::Act::Take {
        from: outside.at("Gig.ne5pbundle"),
        dir: LibPath::root(),
        name: "Gig.ne5pbundle".into(),
    }]);
    let unbundled = loop {
        session.bench.workspace.poll(&mut session.bench.log);
        let unbundled = session.bench.workspace.take_unbundled();
        if !unbundled.is_empty() {
            break unbundled;
        }
        std::thread::yield_now();
    };
    let unpack = unbundled.into_iter().map(crate::browser::Act::Unpack);
    session.bench.act(unpack.collect());
    session.sync();

    assert_eq!(root.names("Gig"), ["Grand.ne5p"]);
    assert_eq!(
        session.said("“Marimba.nsmp” was not made: the bundle's copy of it is damaged"),
        1
    );
}

/// A set list exports with the one program on this computer that claims a slot it
/// plays, and a checked sample instrument with the bytes of the file it rests in. A program
/// claiming a slot the set list does not play is left out.
#[test]
fn a_set_list_exports_with_its_program_and_a_resting_sample() {
    use drawbar_format::bundle::archive::{copy_member, Directory};
    use drawbar_format::formats::ne5;
    use drawbar_format::{Entity, Program, Song};

    let root = Temp::new();
    let program_at = |slot: u16| {
        let file = ne5::program::new((0, slot).try_into().unwrap());
        drawbar_format::to_bytes(&Entity::Program(Program::Electro5(file))).unwrap()
    };
    let one = (0, 1).try_into().unwrap();
    let song = ne5::song::new((0, 0).try_into().unwrap(), 1, [one; 4]).unwrap();
    let song = drawbar_format::to_bytes(&Entity::Song(Song::Electro5(song))).unwrap();
    let sample = crate::testing::sample_bytes();
    fs::write(root.at("First.ne5p"), program_at(1)).unwrap();
    fs::write(root.at("Other.ne5p"), program_at(2)).unwrap();
    fs::write(root.at("Sunday.ne5t"), &song).unwrap();
    fs::write(root.at("Marimba.nsmp"), &sample).unwrap();
    let session = Session::open(&root);
    let ids = [session.named("Sunday.ne5t"), session.named("Marimba.nsmp")];

    let laid = crate::bundle::lay_out(&ids, &session.bench.workspace, &session.bench.device.state);
    let Ok(crate::bundle::Laid::Ready(export)) = laid else {
        panic!("the bundle was not laid out");
    };
    assert_eq!(export.name, "Sunday.ne5tbundle");
    let out = root.at("Sunday.ne5tbundle");
    drawbar_usb::block_on(crate::bundle::write_to(&export, &out)).unwrap();

    let mut file = fs::File::open(&out).unwrap();
    let directory = Directory::read_from(&mut file).unwrap();
    let members: Vec<(String, Vec<u8>)> = directory
        .members
        .iter()
        .map(|member| {
            let mut bytes = Vec::new();
            copy_member(&mut file, member, &mut bytes).unwrap();
            (member.entry.name.clone(), bytes)
        })
        .collect();
    let names: Vec<&str> = members.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        [
            "Samp Lib/Samp Lib/Marimba.nsmp",
            "Program/Bank 1/First.ne5p",
            "Set List/Set List 1/Sunday.ne5t",
            "meta.xml",
        ]
    );
    assert_eq!(members[0].1, sample);
    assert_eq!(members[1].1, program_at(1));
    assert_eq!(members[2].1, song);
    let manifest = String::from_utf8(members[3].1.clone()).unwrap();
    assert!(
        manifest.contains(
            r#"<file name="Set List/Set List 1/Sunday.ne5t" depCnt="1" dep0="Program/Bank 1/First.ne5p"/>"#
        ),
        "{manifest}"
    );
}

/// A set list's program that is still to be read is read before the bundle is laid out,
/// and where two programs claim the slot the set list plays, neither is picked and the
/// bundle says why.
#[test]
fn a_set_list_waits_for_unread_programs_and_names_two_that_claim_its_slot() {
    use crate::bundle::{lay_out, Laid};
    use drawbar_format::formats::ne5;
    use drawbar_format::{Entity, Program, Song};

    let root = Temp::new();
    let program_at = |slot: u16| {
        let file = ne5::program::new((0, slot).try_into().unwrap());
        drawbar_format::to_bytes(&Entity::Program(Program::Electro5(file))).unwrap()
    };
    let one = (0, 1).try_into().unwrap();
    let song = ne5::song::new((0, 0).try_into().unwrap(), 1, [one; 4]).unwrap();
    fs::write(
        root.at("Sunday.ne5t"),
        drawbar_format::to_bytes(&Entity::Song(Song::Electro5(song))).unwrap(),
    )
    .unwrap();
    fs::write(root.at("First.ne5p"), program_at(1)).unwrap();
    fs::write(root.at("Again.ne5p"), program_at(1)).unwrap();
    let mut session = Session::listed(&root);
    let sunday = session.named("Sunday.ne5t");
    session.read(&[sunday]);

    let programs = [session.named("Again.ne5p"), session.named("First.ne5p")];
    let state = &session.bench.device.state;
    let laid = lay_out(&[sunday], &session.bench.workspace, state);
    assert!(
        matches!(&laid, Ok(Laid::Read(ids)) if ids.contains(&programs[0]) && ids.contains(&programs[1])),
        "the unread programs were not asked for"
    );

    session.read(&programs);
    let state = &session.bench.device.state;
    let Ok(Laid::Ready(export)) = lay_out(&[sunday], &session.bench.workspace, state) else {
        panic!("the bundle was not laid out once they were read");
    };
    let paths: Vec<&str> = export
        .plan
        .members
        .iter()
        .map(|m| m.path.as_str())
        .collect();
    assert_eq!(
        paths,
        ["Set List/Set List 1/Sunday.ne5t"],
        "neither claimant is picked"
    );
    assert_eq!(
        export.left_out,
        ["more than one file on this computer is the program at 1:2"]
    );
}

/// A bundle's program finds the piano and sample it plays by their names, so the bundle
/// unpacks and exports again whole with nothing attached.
#[test]
fn an_unpacked_bundle_exports_again_with_what_its_program_plays() {
    use crate::bundle::{lay_out, Laid};
    use drawbar_format::components::library_id;

    let (root, outside) = (Temp::new(), Temp::new());
    let plays = [
        ("piano_panel.id".into(), library_id("Tine").to_string()),
        ("sample_panel.id".into(), library_id("Marimba").to_string()),
    ];
    let program = crate::fields::apply(&Fresh::Program.bytes().unwrap(), &plays)
        .unwrap()
        .1;
    let (piano, sample) = (crate::testing::piano(1), crate::testing::sample_bytes());
    let bundle = bundle_of(&[
        ("Piano/Grand/Tine.npno", &piano),
        ("Samp Lib/Samp Lib/Marimba.nsmp", &sample),
        ("Program/Bank 1/Keys.ne5p", &program),
    ]);
    fs::write(outside.at("Keys.ne5pbundle"), &bundle).unwrap();
    let mut session = Session::open(&root);
    session.bench.act(vec![crate::browser::Act::Take {
        from: outside.at("Keys.ne5pbundle"),
        dir: LibPath::root(),
        name: "Keys.ne5pbundle".into(),
    }]);
    let unbundled = loop {
        session.bench.workspace.poll(&mut session.bench.log);
        let unbundled = session.bench.workspace.take_unbundled();
        if !unbundled.is_empty() {
            break unbundled;
        }
        std::thread::yield_now();
    };
    let unpack = unbundled.into_iter().map(crate::browser::Act::Unpack);
    session.bench.act(unpack.collect());
    session.sync();

    let keys = session.named("Keys.ne5p");
    let export = loop {
        let state = &session.bench.device.state;
        match lay_out(&[keys], &session.bench.workspace, state) {
            Ok(Laid::Ready(export)) => break export,
            Ok(Laid::Read(ids)) => session.read(&ids),
            Err(why) => panic!("no bundle: {why}"),
        }
    };
    let paths: Vec<&str> = export
        .plan
        .members
        .iter()
        .map(|m| m.path.as_str())
        .collect();
    assert_eq!(
        paths,
        [
            "Piano/Grand/Tine.npno",
            "Samp Lib/Samp Lib/Marimba.nsmp",
            "Program/Bank 1/Keys.ne5p",
        ]
    );
    assert_eq!(export.plan.unmet, []);
    assert!(export.left_out.is_empty(), "{:?}", export.left_out);
}

/// An object the instrument was read into a file for lands at the top of the library
/// under its slot's name, past one already there, and the file it was read into goes.
#[test]
fn a_fetched_object_lands_under_its_slot_name_and_its_file_goes() {
    let (root, scratch) = (Temp::new(), Temp::new());
    let sample = crate::testing::sample_bytes();
    fs::write(root.at("Marimba.nsmp"), &sample).unwrap();
    fs::write(scratch.at("fetched-0-4.nsmp"), &sample).unwrap();
    let mut session = Session::open(&root);
    session
        .bench
        .act(vec![crate::browser::Act::Arrive(crate::device::Fetched {
            class: ObjectClass::Sample,
            at: Location::from_user(1, 5),
            name: "Marimba".into(),
            tag: "nsmp".into(),
            file: scratch.at("fetched-0-4.nsmp"),
            len: sample.len() as u64,
            print: crate::workspace::print_of(&sample).unwrap(),
        })]);
    session.sync();

    assert_eq!(root.read("Marimba 2.nsmp"), sample);
    assert!(
        !scratch.at("fetched-0-4.nsmp").exists(),
        "the fetched file goes"
    );
}

/// A file from outside whose name is taken asks first. Overwrite copies it over the
/// file there, which keeps its id and tags; Keep both copies it beside under a free name.
#[test]
fn a_file_from_outside_onto_a_taken_name_asks_and_overwrite_copies_over() {
    let (root, outside) = (Temp::new(), Temp::new());
    let program = Fresh::Program.bytes().unwrap();
    let theirs = with_gain(&program, "12");
    fs::write(root.at("Grand.ne5p"), &program).unwrap();
    fs::write(outside.at("Grand.ne5p"), &theirs).unwrap();
    let mut session = Session::open(&root);
    let grand = session.only();
    session.tag(&[grand], "Sunday");
    let take = || crate::browser::Act::Take {
        from: outside.at("Grand.ne5p"),
        dir: LibPath::root(),
        name: "Grand.ne5p".into(),
    };

    session.bench.act(vec![take()]);
    let (_, answers) = session.bench.browser.asking().expect("a question");
    assert_eq!(answers, ["Cancel", "Keep both", "Overwrite"]);
    let acts = session.bench.browser.answer("Keep both");
    session.bench.act(acts);
    session.sync();
    assert_eq!(root.read("Grand 2.ne5p"), theirs);
    assert_eq!(root.read("Grand.ne5p"), program, "beside, not over");

    session.bench.act(vec![take()]);
    let acts = session.bench.browser.answer("Overwrite");
    session.bench.act(acts);
    session.sync();
    assert_eq!(root.read("Grand.ne5p"), theirs);
    session.read(&[grand]);
    assert_eq!(
        session.bytes(grand),
        theirs,
        "the same asset holds the copy"
    );
    assert_eq!(session.worn(grand), ["Sunday"]);
}

/// A library holding a three-zone sample instrument, opened, with the instrument resting
/// in its file, and the instrument's bytes.
fn resting_sample(root: &Temp) -> (Session, u64, Vec<u8>) {
    let bytes = crate::testing::zoned_sample(drawbar_format::formats::nsmp::codec::Layout::V2, 92);
    fs::write(root.at("Zoned.nsmp"), &bytes).unwrap();
    let mut session = Session::listed(root);
    session.ask_all();
    let id = session.only();
    assert!(session.bench.workspace.get(id).unwrap().rests().is_some());
    (session, id, bytes)
}

impl Session {
    /// Hold an edit renaming the sample instrument `id` rests in, as its document does,
    /// and ask for it to be saved.
    fn rename_resting(&mut self, id: u64, name: &str) {
        let workspace = &mut self.bench.workspace;
        let sets = vec![("name".to_string(), name.to_string())];
        workspace.hold_edit(id, Some(crate::rewrite::Edit::Sample(sets)), Cause::User);
        assert!(workspace.save_edit(id));
    }

    /// Rename the sample instrument `id` rests in to `name`, send its save without
    /// waiting, and type `during` while it is out.
    fn rename_during_save(&mut self, id: u64, name: &str, during: &str) {
        self.rename_resting(id, name);
        let Bench {
            workspace, browser, ..
        } = &mut self.bench;
        assert!(self.store.sync(workspace, browser, Pass::Last));
        assert!(workspace.saving_edit(id), "the save is out");
        let sets = [name, during].map(|name| ("name".to_string(), name.to_string()));
        let edit = crate::rewrite::Edit::Sample(sets.to_vec());
        workspace.hold_edit(id, Some(edit), Cause::User);
    }
}

/// A folder holding a piano library resting in its file moves into another folder and is
/// renamed there, and the library reads where it went. Windows refuses to move or rename
/// a folder while a file in it is open.
#[test]
fn a_folder_holding_a_resting_piano_moves_and_renames() {
    let root = Temp::new();
    let bytes = crate::testing::piano(1);
    fs::create_dir_all(root.at("Brass")).unwrap();
    fs::create_dir_all(root.at("Poor")).unwrap();
    fs::write(root.at("Brass/Grand.npno"), &bytes).unwrap();
    let mut session = Session::listed(&root);
    session.ask_all();
    let id = session.only();
    let rests = |session: &Session| session.bench.workspace.get(id).unwrap().rests().cloned();
    assert!(rests(&session).is_some(), "the piano rests in its file");
    let folder = |session: &Session, at: &str| {
        let at = LibPath::parse(at).unwrap();
        let id = session.bench.browser.folders.id_of(&at);
        id.unwrap_or_else(|| panic!("{at} is listed"))
    };

    let brass = folder(&session, "Brass");
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    let moved = LibPath::parse("Poor/Brass").unwrap();
    browser.folders.relocate(brass, moved, workspace);
    session.sync();
    assert_eq!(root.names("Poor/Brass"), ["Grand.npno"], "moved");
    let brass = folder(&session, "Poor/Brass");
    session.rename_folder(brass, "Horns");
    session.sync();

    assert_eq!(session.said(" failed: "), 0);
    assert_eq!(root.names("Poor"), ["Horns"], "renamed");
    let file = rests(&session).expect("it still rests in its file");
    let len = bytes.len() as u64;
    assert!(
        file.read(0..len).unwrap() == bytes,
        "it reads where it went"
    );
}

impl Session {
    /// Rename the file of `id` in drawbar, and wait until the disk has it.
    fn rename_file(&mut self, id: u64, name: &str) {
        let name = name.into();
        self.bench
            .act(vec![crate::browser::Act::RenameLocal { id, name }]);
        self.sync();
    }

    /// The asset `id` rests in its file at `at`, which reads as `bytes`.
    fn rests_at(&self, id: u64, at: &str, bytes: &[u8]) {
        assert_eq!(self.path(id).as_deref(), Some(at));
        let file = self.bench.workspace.get(id).unwrap().rests();
        let read = file
            .expect("it rests in its file")
            .read(0..bytes.len() as u64);
        assert!(read.expect(at) == bytes, "{at}: it reads where it went");
    }

    fn checked(&self, id: u64) {
        let verify = self.bench.workspace.get(id).unwrap().verify();
        let passed = matches!(verify, VerifyState::Checked);
        assert!(passed, "{}", verify.detail());
    }
}

/// A tagged file is known by its entity, whose moves an undo names apart from those of
/// files the library knows only by their paths.
#[test]
fn a_resting_file_reads_where_the_undo_of_its_rename_put_it() {
    for tagged in [false, true] {
        let root = Temp::new();
        let (mut session, id, bytes) = resting_sample(&root);
        if tagged {
            session.tag(&[id], "Sunday");
        }
        session.rename_file(id, "Other.nsmp");
        session.rests_at(id, "Other.nsmp", &bytes);
        session.undo();
        session.settle();
        session.rests_at(id, "Zoned.nsmp", &bytes);
        session.redo();
        session.settle();
        session.rests_at(id, "Other.nsmp", &bytes);
    }
}

#[test]
fn a_tagged_resting_file_reads_where_another_drawbar_renamed_it() {
    let (root, other) = (Temp::new(), Temp::new());
    let (mut session, id, bytes) = resting_sample(&root);
    session.tag(&[id], "Sunday");
    let mut theirs = Session::elsewhere(&root, &other);
    let same = theirs.only();
    theirs.rename_file(same, "Theirs.nsmp");
    theirs.close();
    session.refresh();
    session.settle();
    session.rests_at(id, "Theirs.nsmp", &bytes);
}

/// The look at where the rename put the file fails once, as on a share that drops out, so
/// the library does not know what is there until it scans again.
#[test]
fn a_tagged_resting_file_is_followed_where_the_look_after_its_rename_failed() {
    use toshokan::{Io, Root};

    let (root, other) = (Temp::new(), Temp::new());
    let (mut session, id, bytes) = resting_sample(&root);
    session.tag(&[id], "Sunday");
    let mut theirs = Session::elsewhere(&root, &other);
    let same = theirs.only();
    theirs.rename_file(same, "Theirs.nsmp");
    theirs.close();
    session.store.fault(Fault::Refuse(
        |io| matches!(io, Io::Stat { root: Root::Folder, path } if path.as_str() == "Theirs.nsmp"),
    ));
    session.refresh();
    session.refocus();
    session.rests_at(id, "Theirs.nsmp", &bytes);
}

/// A scan names each move from where the library last wrote the file down, not from where
/// the scan before found it.
#[test]
fn a_tagged_resting_file_moved_outside_again_and_back_reads_where_it_is() {
    let root = Temp::new();
    let (mut session, id, bytes) = resting_sample(&root);
    session.tag(&[id], "Sunday");
    let mut at = "Zoned.nsmp";
    for to in ["Second.nsmp", "Third.nsmp", "Zoned.nsmp"] {
        fs::rename(root.at(at), root.at(to)).unwrap();
        session.refocus();
        session.rests_at(id, to, &bytes);
        at = to;
    }
}

/// What was queued to be sent holds the file it was queued with.
#[test]
fn a_resting_file_another_drawbar_tagged_is_followed_where_it_was_moved_since() {
    let (root, other) = (Temp::new(), Temp::new());
    let (mut session, id, bytes) = resting_sample(&root);
    let queued = session.bench.workspace.get(id).unwrap().rests().cloned();
    let mut theirs = Session::elsewhere(&root, &other);
    let same = theirs.only();
    theirs.tag(&[same], "Theirs");
    theirs.close();
    fs::rename(root.at("Zoned.nsmp"), root.at("Moved.nsmp")).unwrap();
    session.refocus();
    let read = queued.unwrap().read(0..bytes.len() as u64);
    assert!(read.expect("it reads where it went") == bytes);
}

/// Two drawbars each tag a file at one path, neither seeing the other's tag, and the
/// first one's file is found elsewhere. A third that has the second file resting there
/// reads it there still, or where it was moved at the same time, whether it knew the
/// first tag before, whose file is then either missing or taken for changed, or reads
/// both at once.
#[test]
fn a_resting_file_is_not_followed_to_another_file_tagged_at_its_path() {
    let cases = [(false, false), (true, false), (true, true)];
    let cases = cases.map(|(knows, apart)| ["A", "D"].map(|to| (knows, apart, to)));
    for (knows, apart, to) in cases.into_iter().flatten() {
        let (root, away) = (Temp::new(), Temp::new());
        let locals = [Temp::new(), Temp::new(), Temp::new()];
        let (first, second) = (crate::testing::piano(1), crate::testing::piano(2));
        fs::write(root.at("A.npno"), &first).unwrap();
        let mut one = Session::elsewhere(&root, &locals[0]);
        let a = one.only();
        one.tag(&[a], "One");
        one.close();
        fs::rename(root.at("A.npno"), away.at("A.npno")).unwrap();
        fs::write(root.at("A.npno"), &second).unwrap();
        let read = |here: &mut Session| {
            here.ask_all();
            let id = here.named("A.npno");
            let file = here.bench.workspace.get(id).unwrap().rests().cloned();
            file.expect("it rests in its file")
        };
        let mut here = None;
        if knows && !apart {
            let mut session = Session::elsewhere(&root, &locals[2]);
            here = Some((read(&mut session), session));
        }
        unseen(&root, || {
            if !knows {
                let mut session = Session::elsewhere(&root, &locals[2]);
                here = Some((read(&mut session), session));
            }
            let mut two = Session::elsewhere(&root, &locals[1]);
            let a = two.named("A.npno");
            two.tag(&[a], "Two");
            two.close();
        });
        if apart {
            let mut session = Session::elsewhere(&root, &locals[2]);
            here = Some((read(&mut session), session));
        }
        let (file, mut here) = here.unwrap();
        let to = format!("{to}.npno");
        fs::rename(root.at("A.npno"), root.at(&to)).unwrap();
        fs::rename(away.at("A.npno"), root.at("C.npno")).unwrap();
        here.refocus();
        let what = format!("knows {knows}, apart {apart}, to {to}");
        let read = file.read(0..second.len() as u64);
        assert!(read.expect(&what) == second, "{what}");
        here.ask_all();
        let id = here.named(&to);
        here.rests_at(id, &to, &second);
        let id = here.named("C.npno");
        here.rests_at(id, "C.npno", &first);
    }
}

/// A file synced in two steps is gone in one scan and found in the next.
#[test]
fn a_tagged_resting_file_seen_missing_reads_where_it_is_found() {
    let (root, away) = (Temp::new(), Temp::new());
    let (mut session, id, bytes) = resting_sample(&root);
    session.tag(&[id], "Sunday");
    let queued = session.bench.workspace.get(id).unwrap().rests().cloned();
    fs::rename(root.at("Zoned.nsmp"), away.at("Zoned.nsmp")).unwrap();
    session.refocus();
    fs::rename(away.at("Zoned.nsmp"), root.at("Moved.nsmp")).unwrap();
    session.refocus();
    let read = queued.unwrap().read(0..bytes.len() as u64);
    assert!(read.expect("it reads where it was found") == bytes);
}

/// Two resting piano libraries, tagged, whose checks have not both answered: one check
/// runs at a time, so the second waits.
fn unchecked_pianos(root: &Temp) -> (Session, [u64; 2]) {
    fs::create_dir(root.at("In")).unwrap();
    for (at, blocks) in [("In/A.npno", 1), ("In/B.npno", 2)] {
        fs::write(root.at(at), crate::testing::piano(blocks)).unwrap();
    }
    let mut session = Session::listed(root);
    let ids = ["A.npno", "B.npno"].map(|name| session.named(name));
    session.tag(&ids, "Sunday");
    session.ask_all();
    (session, ids)
}

/// Move both to the folder `to` outside drawbar, one by one: Windows moves a file being
/// read, and not the folder it is in.
fn carry_pianos(root: &Temp, from: &str, to: &str) {
    fs::create_dir_all(root.at(to)).unwrap();
    for name in ["A.npno", "B.npno"] {
        let [from, to] = [from, to].map(|dir| root.at(&format!("{dir}/{name}")));
        fs::rename(from, to).unwrap();
    }
}

#[test]
fn a_check_that_missed_a_file_moved_outside_runs_again_where_a_scan_finds_it() {
    let root = Temp::new();
    let (mut session, ids) = unchecked_pianos(&root);
    carry_pianos(&root, "In", "Out");
    session.read(&ids);
    session.refocus();
    session.read(&ids);
    ids.iter().for_each(|id| session.checked(*id));
}

#[test]
fn a_check_that_missed_a_file_drawbar_moves_runs_again_where_it_went() {
    let root = Temp::new();
    let (mut session, ids) = unchecked_pianos(&root);
    carry_pianos(&root, "In", "Away");
    session.read(&ids);
    carry_pianos(&root, "Away", "In");
    let folder = folder_at(&session, "In");
    session.rename_folder(folder, "Out");
    session.sync();
    session.read(&ids);
    ids.iter().for_each(|id| session.checked(*id));
}

/// A send holds the file it began with, so a save over it meanwhile does not stop the
/// send partway.
#[test]
fn a_resting_sample_saved_over_while_it_is_sent_is_sent_as_it_was() {
    use drawbar_usb::FileSource;

    let root = Temp::new();
    let (mut session, id, bytes) = resting_sample(&root);
    let file = session.bench.workspace.get(id).unwrap().rests().cloned();
    let file = file.unwrap();
    let mut sending = file.send();
    let mut sent = vec![0; bytes.len()];
    let (first, rest) = sent.split_at_mut(64);
    drawbar_usb::block_on(sending.read_at(0, first)).unwrap();
    session.rename_resting(id, "Vibes");
    session.sync();
    assert!(root.read("Zoned.nsmp") != bytes, "it is saved over");
    drawbar_usb::block_on(sending.read_at(64, rest)).unwrap();
    assert!(sent == bytes);
}

/// An edit of a sample instrument resting in its file is saved by copying the file
/// through with the edited sections in place: the file then holds what a whole decode,
/// the same edit and a whole write make, and the asset rests in it, holding nothing
/// whole and nothing unsaved.
#[test]
fn an_edit_of_a_resting_sample_is_saved_through_its_file() {
    let root = Temp::new();
    let (mut session, id, bytes) = resting_sample(&root);
    let before = session
        .bench
        .workspace
        .get(id)
        .unwrap()
        .rests()
        .unwrap()
        .serial;

    session.rename_resting(id, "Vibes");
    session.sync();

    let whole = crate::document::sample::apply(&bytes, &[("name".into(), "Vibes".into())]);
    assert!(root.read("Zoned.nsmp") == whole.unwrap());
    let workspace = &session.bench.workspace;
    let entity = workspace.get(id).unwrap();
    let file = entity.rests().expect("it rests in the file the save wrote");
    assert_ne!(file.serial, before);
    assert!(!entity.is_unsaved() && !workspace.saving_edit(id));
    assert!(workspace.edit_of(id).is_none());
    assert_eq!(entity.held_whole(), 0);
    assert_eq!(
        root.names(""),
        [".drawbar", "Zoned.nsmp"],
        "no copy is left"
    );
}

/// A file changed in place under its index, keeping its length and time, is not saved
/// over: the copy's checksum is not the one the edit restated. The file keeps what was
/// written there, and the edit is kept, unsaved.
#[test]
fn a_resting_sample_changed_in_place_before_its_save_is_not_saved_over() {
    let root = Temp::new();
    let (mut session, id, bytes) = resting_sample(&root);
    let path = root.at("Zoned.nsmp");
    let time = fs::metadata(&path).unwrap().modified().unwrap();
    let mut theirs = bytes.clone();
    let last = theirs.len() - 3;
    theirs[last] ^= 0x40;
    fs::write(&path, &theirs).unwrap();
    fs::File::options()
        .write(true)
        .open(&path)
        .and_then(|file| file.set_modified(time))
        .unwrap();
    assert_eq!(fs::metadata(&path).unwrap().modified().unwrap(), time);

    session.rename_resting(id, "Vibes");
    session.sync();

    assert!(
        root.read("Zoned.nsmp") == theirs,
        "nothing was written over it"
    );
    let workspace = &session.bench.workspace;
    assert!(workspace.get(id).unwrap().is_unsaved());
    assert!(workspace.edit_of(id).is_some() && !workspace.saving_edit(id));
    assert_eq!(session.said("was not saved"), 1);
    assert_eq!(root.names(""), ["Zoned.nsmp"], "no copy is left");
}

/// A save whose answer is lost leaves an edit made during it, back to the file it was
/// asked of or to a third name, made over the file the look finds.
#[test]
fn an_edit_made_during_a_save_whose_answer_is_lost_stays_over_the_file_found() {
    for during in ["Alpha", "Gamma"] {
        let root = Temp::new();
        let (mut session, id, _) = resting_sample(&root);
        session.rename_resting(id, "Alpha");
        session.sync();
        session.store.fault(Fault::Next(Box::new(Fault::Unread)));
        session.rename_during_save(id, "Beta", during);
        session.settle();

        let workspace = &session.bench.workspace;
        let rests = workspace.get(id).unwrap().rests().unwrap().clone();
        let crate::ondisk::Index::Sample(index) = &rests.index else {
            panic!("it rests in a sample instrument");
        };
        assert_eq!(
            index.outline().name().ok().as_deref(),
            Some("Beta"),
            "the save landed"
        );
        let over = workspace.edit_of(id).map(|(over, _)| over.serial);
        assert_eq!(
            over,
            Some(rests.serial),
            "the edit to {during:?} is held over the file the save wrote"
        );
        assert!(workspace.get(id).unwrap().is_unsaved());
    }
}

/// A save that fails while the edit held changes nothing over the file says only that
/// it was not saved.
#[test]
fn a_failed_save_of_an_instrument_edited_back_does_not_say_an_edit_is_kept() {
    let root = Temp::new();
    let (mut session, id, _) = resting_sample(&root);
    session.rename_resting(id, "Alpha");
    session.sync();
    let path = root.at("Zoned.nsmp");
    let time = fs::metadata(&path).unwrap().modified().unwrap();
    let mut theirs = fs::read(&path).unwrap();
    let last = theirs.len() - 3;
    theirs[last] ^= 0x40;
    fs::write(&path, &theirs).unwrap();
    let file = fs::File::options().write(true).open(&path).unwrap();
    file.set_modified(time).unwrap();

    session.rename_during_save(id, "Beta", "Alpha");
    session.settle();

    assert!(!session.bench.workspace.get(id).unwrap().is_unsaved());
    assert_eq!(session.said("was not saved"), 1);
    assert_eq!(session.said("The edit is kept"), 0);
}

/// A plan over a piano library resting in its file is saved by laying the library out
/// again from its file, each kept stroke read by its range: the file then holds what a
/// whole read and a whole layout write make, and the asset rests in it.
#[test]
fn a_plan_over_a_resting_piano_is_saved_through_its_file() {
    use drawbar_format::formats::npno;

    let root = Temp::new();
    let bytes = large_piano();
    fs::write(root.at("Grand.npno"), &bytes).unwrap();
    let mut session = Session::listed(&root);
    session.ask_all();
    let id = session.only();
    let trim = |library: &mut npno::Library<'_>| {
        library.set_name("Trimmed").unwrap();
        library.retain_strokes(|stroke| stroke.root != 60);
    };

    let workspace = &mut session.bench.workspace;
    let plan = crate::document::piano::Plan::trimmed("Trimmed", 60, 0);
    workspace.hold_edit(id, Some(crate::rewrite::Edit::Piano(plan)), Cause::User);
    assert!(workspace.save_edit(id));
    session.sync();

    let mut whole = npno::Library::borrow(&bytes).unwrap();
    trim(&mut whole);
    let whole = whole.to_piano().unwrap();
    assert!(
        root.read("Grand.npno")
            == drawbar_format::to_bytes(&drawbar_format::Entity::Piano(whole)).unwrap()
    );
    let entity = session.bench.workspace.get(id).unwrap();
    assert!(entity.rests().is_some() && !entity.is_unsaved());
    assert_eq!(entity.held_whole(), 0);
}

impl Session {
    /// Hold an edit renaming the sample instrument `id` rests in, as its document does,
    /// without saving it, and return the bytes a whole edit makes of `bytes`.
    fn edit_resting(&mut self, id: u64, bytes: &[u8]) -> Vec<u8> {
        self.rename_resting(id, "Vibes");
        let workspace = &mut self.bench.workspace;
        workspace.edit_not_saved(id);
        crate::document::sample::apply(bytes, &[("name".into(), "Vibes".into())]).unwrap()
    }
}

/// A sample instrument resting in its file is duplicated by copying the file, beside
/// it, and the copy rests in its own file. Nothing holds either whole.
#[test]
fn a_resting_sample_is_duplicated_by_copying_its_file() {
    let root = Temp::new();
    let (mut session, id, bytes) = resting_sample(&root);
    let file = session
        .bench
        .workspace
        .get(id)
        .unwrap()
        .rests()
        .unwrap()
        .clone();
    session
        .bench
        .act(vec![crate::browser::Act::DuplicateLocal(id)]);
    session.sync();

    assert_eq!(file.take_reads(), [], "nothing read it");
    assert!(root.read("Zoned copy.nsmp") == bytes);
    assert!(root.read("Zoned.nsmp") == bytes);
    let workspace = &session.bench.workspace;
    let copy = session.named("Zoned copy.nsmp");
    assert!(
        workspace.get(copy).unwrap().rests().is_some(),
        "the copy rests"
    );
    assert_eq!(workspace.held_whole(), 0);
}

/// A duplicate of a sample instrument holding an unsaved edit over its file carries the
/// edit, written through as the file is copied, and leaves the edit unsaved where it was.
#[test]
fn a_duplicate_of_a_resting_samples_edit_carries_the_edit() {
    let root = Temp::new();
    let (mut session, id, bytes) = resting_sample(&root);
    let edited = session.edit_resting(id, &bytes);
    session
        .bench
        .act(vec![crate::browser::Act::DuplicateLocal(id)]);
    session.sync();

    assert!(root.read("Zoned copy.nsmp") == edited);
    assert!(
        root.read("Zoned.nsmp") == bytes,
        "the original is not saved"
    );
    let workspace = &session.bench.workspace;
    assert!(workspace.get(id).unwrap().is_unsaved());
    assert_eq!(workspace.held_whole(), 0);
}

/// Keep both, over a sample instrument holding an unsaved edit over its file, writes the
/// edit beside the file under a free name and takes the file as it is.
#[test]
fn keep_both_writes_a_resting_samples_edit_beside_its_file() {
    let root = Temp::new();
    let (mut session, id, bytes) = resting_sample(&root);
    let edited = session.edit_resting(id, &bytes);
    let file = session
        .bench
        .workspace
        .get(id)
        .unwrap()
        .rests()
        .unwrap()
        .clone();
    session.bench.act(vec![crate::browser::Act::KeepBoth(id)]);
    session.sync();

    assert_eq!(file.take_reads(), [], "nothing read it");
    assert!(root.read("Zoned 2.nsmp") == edited);
    assert!(root.read("Zoned.nsmp") == bytes);
    let workspace = &session.bench.workspace;
    assert!(
        !workspace.get(id).unwrap().is_unsaved(),
        "the file is taken as it is"
    );
    assert!(workspace.edit_of(id).is_none());
    assert_eq!(session.said("Your edits are kept as “Zoned 2.nsmp”."), 1);
    let mine = session.named("Zoned 2.nsmp");
    assert!(session.bench.workspace.get(mine).unwrap().rests().is_some());
}

/// Keep both in a folder nothing may be added to: the copy is not made, so the edit stays.
#[cfg(unix)]
#[test]
fn keep_both_whose_copy_fails_leaves_the_edit_where_it_was() {
    use std::os::unix::fs::PermissionsExt;

    let root = Temp::new();
    let (mut session, id, bytes) = resting_sample(&root);
    session.edit_resting(id, &bytes);
    assert!(
        session.bench.workspace.edit_of(id).is_some(),
        "an edit is held"
    );
    let mode = |mode| fs::set_permissions(&root.0, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o555);
    session.bench.act(vec![crate::browser::Act::KeepBoth(id)]);
    session.sync();
    mode(0o755);

    assert!(!root.at("Zoned 2.nsmp").exists(), "no copy was made");
    assert!(root.read("Zoned.nsmp") == bytes);
    assert_eq!(session.said("Your edits are kept"), 0);
    assert_eq!(session.said("“Zoned 2.nsmp” was not made"), 1);
    let workspace = &session.bench.workspace;
    assert!(workspace.edit_of(id).is_some(), "the edit is still held");
    assert!(workspace.get(id).unwrap().is_unsaved());
}

/// Keep both of a program, held whole, in a folder nothing may be added to: the edit stays
/// until a save of the copy lands.
#[cfg(unix)]
#[test]
fn keep_both_of_a_program_holds_the_edit_until_its_copy_is_written() {
    use std::os::unix::fs::PermissionsExt;

    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("a.ne5p"), &program).unwrap();
    let mut session = Session::open(&root);
    let id = session.named("a.ne5p");
    let edited = session.edit(id, "24");
    let mode = |mode| fs::set_permissions(&root.0, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o555);
    session.bench.act(vec![crate::browser::Act::KeepBoth(id)]);
    session.sync();
    mode(0o755);

    assert!(!root.at("a 2.ne5p").exists(), "no copy was written");
    assert!(session.bench.workspace.get(id).unwrap().is_unsaved());
    assert!(session.bytes(id) == edited);
    assert_eq!(session.said("Your edits are kept"), 0);

    let copy = session.named("a 2.ne5p");
    session.bench.workspace.mark_saved(copy);
    session.sync();
    assert!(root.read("a 2.ne5p") == edited);
    assert!(!session.bench.workspace.get(id).unwrap().is_unsaved());
    assert!(session.bytes(id) == program);
    assert_eq!(session.said("Your edits are kept as “a 2.ne5p”."), 1);
}

/// A copy of a program edited before its first save lands no longer holds the edit it was
/// made to keep, so the original does.
#[cfg(unix)]
#[test]
fn a_copy_edited_before_it_is_written_leaves_the_edit_on_the_original() {
    use std::os::unix::fs::PermissionsExt;

    let root = Temp::new();
    fs::write(root.at("a.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    let id = session.named("a.ne5p");
    let edited = session.edit(id, "24");
    let mode = |mode| fs::set_permissions(&root.0, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o555);
    session.bench.act(vec![crate::browser::Act::KeepBoth(id)]);
    session.sync();
    mode(0o755);
    let copy = session.named("a 2.ne5p");
    session.save(copy, &with_gain(&edited, "40"));
    session.sync();

    assert!(root.read("a 2.ne5p") == with_gain(&edited, "40"));
    assert!(session.bench.workspace.get(id).unwrap().is_unsaved());
    assert!(session.bytes(id) == edited);
}

/// A save asked of the original while Keep both's copy is out still writes the edit into
/// the original's file, though the copy lands first.
#[test]
fn a_save_asked_while_keep_both_copies_is_still_made() {
    let root = Temp::new();
    let (mut session, id, bytes) = resting_sample(&root);
    let edited = session.edit_resting(id, &bytes);
    session.bench.act(vec![crate::browser::Act::KeepBoth(id)]);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    assert!(session.store.sync(workspace, browser, Pass::Last));
    assert!(workspace.save_edit(id));
    session.settle();
    assert!(root.read("Zoned 2.nsmp") == edited, "the copy landed");
    session.sync();

    assert!(root.read("Zoned.nsmp") == edited, "the save was made");
    assert!(!session.bench.workspace.get(id).unwrap().is_unsaved());
}

/// The file of an instrument is saved over outside between Keep both and its copy: the
/// copy is the edit made over the file as it is now.
#[test]
fn keep_both_of_a_file_changed_again_copies_the_edit_over_what_it_holds_now() {
    use crate::rewrite::Edit;
    use drawbar_format::formats::nsmp::codec::Layout;

    let sample = |frames| crate::testing::zoned_sample(Layout::V2, frames);
    let vibes = Edit::Sample(vec![("name".into(), "Vibes".into())]);
    let trimmed = Edit::Piano(crate::document::piano::Plan::trimmed("Trimmed", 60, 0));
    let piano = crate::testing::piano;
    for (tag, before, after, edit) in [
        ("nsmp", sample(92), sample(184), vibes),
        ("npno", piano(1), piano(2), trimmed),
    ] {
        let root = Temp::new();
        let (name, copy) = (format!("Sound.{tag}"), format!("Sound 2.{tag}"));
        fs::write(root.at(&name), &before).unwrap();
        let mut session = Session::listed(&root);
        session.ask_all();
        let id = session.only();
        let workspace = &mut session.bench.workspace;
        workspace.hold_edit(id, Some(edit), Cause::User);
        assert!(workspace.edit_of(id).is_some(), "{tag}: it applies");

        write_later(&root, &name, &after);
        session.bench.act(vec![crate::browser::Act::KeepBoth(id)]);
        session.refocus();
        let (over, rewrite) = session
            .bench
            .workspace
            .edit_of(id)
            .expect("it still applies");
        let pieces = rewrite.pieces(over).unwrap();
        let expected = crate::testing::streamed(&pieces, &after).0.unwrap();
        session.sync();
        assert!(root.at(&copy).exists(), "{tag}: the copy landed");
        assert!(
            root.read(&copy) == expected,
            "{tag}: over the file as it is"
        );
        assert!(
            session.bench.workspace.edit(id).is_none(),
            "{tag}: kept there"
        );
    }
}

/// As above, over a file the edit no longer applies to: no copy is made, and the edit stays.
#[test]
fn keep_both_of_an_edit_that_no_longer_applies_makes_no_copy() {
    let root = Temp::new();
    let (mut session, id, _) = resting_sample(&root);
    let edit = crate::rewrite::Edit::Sample(vec![("zone2.root_key".into(), "D2".into())]);
    let workspace = &mut session.bench.workspace;
    workspace.hold_edit(id, Some(edit.clone()), Cause::User);
    assert!(workspace.edit_of(id).is_some(), "it applies");

    write_later(&root, "Zoned.nsmp", &crate::testing::sample_bytes());
    session.bench.act(vec![crate::browser::Act::KeepBoth(id)]);
    session.refocus();
    assert!(
        session.bench.workspace.edit_of(id).is_none(),
        "it no longer applies"
    );
    session.autosave_unanswered();
    session.poll();

    assert!(!root.at("Zoned 2.nsmp").exists());
    assert_eq!(session.said("“Zoned 2.nsmp” was not made"), 1);
    assert_eq!(session.bench.workspace.edit(id), Some(&edit));
    assert_eq!(session.bench.workspace.arrivals().count(), 0);
}

/// An edit made while Keep both's copy is on its way is in no copy, so it stays.
#[test]
fn an_edit_made_while_keep_both_copies_stays_on_the_original() {
    let root = Temp::new();
    let (mut session, id, bytes) = resting_sample(&root);
    let edited = session.edit_resting(id, &bytes);
    session.bench.act(vec![crate::browser::Act::KeepBoth(id)]);
    let later = crate::rewrite::Edit::Sample(vec![("name".into(), "Later".into())]);
    let workspace = &mut session.bench.workspace;
    workspace.hold_edit(id, Some(later.clone()), Cause::User);
    session.sync();

    assert!(root.read("Zoned 2.nsmp") == edited);
    let workspace = &session.bench.workspace;
    assert_eq!(workspace.edit(id), Some(&later));
    assert!(workspace.get(id).unwrap().is_unsaved());
}

/// A sample instrument resting in its file, renamed onto a taken name and overwriting
/// what is there, is copied over that file, which keeps its asset; its own file goes in
/// the same change, which one undo takes back.
#[test]
fn a_resting_sample_renamed_over_another_is_copied_over_its_file() {
    let root = Temp::new();
    let ours = crate::testing::zoned_sample(drawbar_format::formats::nsmp::codec::Layout::V2, 92);
    let theirs =
        crate::testing::zoned_sample(drawbar_format::formats::nsmp::codec::Layout::V2, 184);
    fs::write(root.at("Kept.nsmp"), &theirs).unwrap();
    fs::write(root.at("Moved.nsmp"), &ours).unwrap();
    let mut session = Session::listed(&root);
    session.ask_all();
    let (kept, moved) = (session.named("Kept.nsmp"), session.named("Moved.nsmp"));
    let workspace = &session.bench.workspace;
    let file = workspace.get(moved).unwrap().rests().unwrap().clone();
    session.tag(&[kept], "Sunday");

    session.bench.act(vec![crate::browser::Act::RenameLocal {
        id: moved,
        name: "Kept.nsmp".into(),
    }]);
    let acts = session.bench.browser.answer("Overwrite");
    session.bench.act(acts);
    session.sync();
    session.let_go();
    session.sync();

    assert!(root.read("Kept.nsmp") == ours);
    assert_eq!(file.take_reads(), [], "nothing read it");
    assert!(
        !root.at("Moved.nsmp").exists(),
        "the file it came from is gone"
    );
    assert!(session.bench.workspace.get(moved).is_none());
    assert_eq!(session.worn(kept), ["Sunday"]);
    let entity = session.bench.workspace.get(kept).unwrap();
    assert!(entity.rests().is_some() && entity.held_whole() == 0);

    session.undo();
    session.settle();
    assert!(
        root.read("Kept.nsmp") == theirs,
        "one undo puts back what was there"
    );
    assert!(root.read("Moved.nsmp") == ours, "and the file it came from");
}

/// A copy over another file that does not land leaves the asset it was moved from, and
/// that asset's file: nothing else holds what it holds.
#[test]
fn a_copy_over_that_does_not_land_keeps_the_file_it_came_from() {
    let root = Temp::new();
    let ours = crate::testing::zoned_sample(drawbar_format::formats::nsmp::codec::Layout::V2, 92);
    let theirs =
        crate::testing::zoned_sample(drawbar_format::formats::nsmp::codec::Layout::V2, 184);
    fs::write(root.at("Kept.nsmp"), &theirs).unwrap();
    fs::write(root.at("Moved.nsmp"), &ours).unwrap();
    let mut session = Session::listed(&root);
    session.ask_all();
    let moved = session.named("Moved.nsmp");

    session.bench.act(vec![crate::browser::Act::RenameLocal {
        id: moved,
        name: "Kept.nsmp".into(),
    }]);
    let acts = session.bench.browser.answer("Overwrite");
    session.bench.act(acts);
    // Saved over outside drawbar before the copy runs, so the copy is refused.
    let outside =
        crate::testing::zoned_sample(drawbar_format::formats::nsmp::codec::Layout::V2, 276);
    fs::write(root.at("Kept.nsmp"), &outside).unwrap();
    session.sync();
    session.sync();

    assert!(root.read("Kept.nsmp") == outside, "not written over");
    assert!(
        root.read("Moved.nsmp") == ours,
        "the file it came from stays"
    );
    let entity = session.bench.workspace.get(moved).expect("the asset stays");
    assert!(entity.kept);
    assert_eq!(session.said("was not overwritten"), 1);
}

/// ⚠️ An overwrite with bytes held whole whose save is refused leaves the asset it was
/// moved from, and that asset's file: until a pass keeps a working copy, nothing else
/// holds what it holds, and a crash before that pass would lose it.
#[test]
fn an_overwrite_whose_save_does_not_land_keeps_the_file_it_came_from() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let (ours, theirs) = (with_gain(&program, "96"), with_gain(&program, "12"));
    fs::write(root.at("Kept.ne5p"), &theirs).unwrap();
    fs::write(root.at("Moved.ne5p"), &ours).unwrap();
    let mut session = Session::open(&root);
    let moved = session.named("Moved.ne5p");

    session.bench.act(vec![crate::browser::Act::RenameLocal {
        id: moved,
        name: "Kept.ne5p".into(),
    }]);
    let acts = session.bench.browser.answer("Overwrite");
    assert!(
        matches!(acts[..], [crate::browser::Act::Overwrite { .. }]),
        "{acts:?}"
    );
    session.bench.act(acts);
    // Saved over outside drawbar before the save runs, so the save is refused.
    let outside = with_gain(&program, "40");
    fs::write(root.at("Kept.ne5p"), [&outside[..], b"!"].concat()).unwrap();
    while !session.settled() {
        assert!(session.next(), "the save answered");
    }
    drop(session);

    assert_eq!(root.read("Moved.ne5p"), ours, "the file it came from stays");
}

/// A save sent before an overwrite answers for itself: the asset the overwrite came from
/// waits for the overwrite's own save, and stays where that one does not land.
#[test]
fn an_overwrite_waits_for_its_own_save_and_not_the_one_before() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let (ours, theirs) = (with_gain(&program, "96"), with_gain(&program, "12"));
    fs::write(root.at("Kept.ne5p"), &theirs).unwrap();
    fs::write(root.at("Moved.ne5p"), &ours).unwrap();
    let mut session = Session::open(&root);
    let (kept, moved) = (session.named("Kept.ne5p"), session.named("Moved.ne5p"));
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.replace_bytes(kept, with_gain(&program, "40"), Cause::User, log);
    workspace.mark_saved(kept);
    assert!(!session.settled(), "the save before is in flight");

    session.bench.act(vec![crate::browser::Act::RenameLocal {
        id: moved,
        name: "Kept.ne5p".into(),
    }]);
    let acts = session.bench.browser.answer("Overwrite");
    session.bench.act(acts);
    assert!(session.next(), "the save before answered");
    assert_eq!(root.read("Kept.ne5p"), with_gain(&program, "40"));
    fs::write(root.at("Kept.ne5p"), b"saved over outside").unwrap();
    while !session.settled() {
        assert!(session.next(), "the overwrite's save answered");
    }
    drop(session);

    assert_eq!(root.read("Moved.ne5p"), ours, "the file it came from stays");
}

impl Session {
    /// Remove what the store let go since the last call, as the app does each frame.
    fn let_go(&mut self) {
        let left = self.store.take_left();
        let acts = left.into_iter().map(crate::browser::Act::Remove).collect();
        self.bench.act(acts);
    }
}

/// The asset an overwrite came from goes, once the overwrite lands, as an asset removed by
/// hand goes: its tab closes and its place in the send queue goes with it.
#[test]
fn an_overwrite_lets_its_source_go_as_a_removal_does() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let (ours, theirs) = (with_gain(&program, "96"), with_gain(&program, "12"));
    fs::write(root.at("Kept.ne5p"), &theirs).unwrap();
    fs::write(root.at("Moved.ne5p"), &ours).unwrap();
    let mut session = Session::open(&root);
    let moved = session.named("Moved.ne5p");
    session.bench.tabs.open(moved);
    let Bench {
        workspace,
        device,
        queue,
        log,
        ..
    } = &mut session.bench;
    let slot = Location { bank: 0, slot: 2 };
    crate::queue::enqueue(
        workspace,
        device,
        queue,
        log,
        moved,
        ObjectClass::Program,
        slot,
    );
    assert!(session.bench.queue.holds(moved), "queued");

    session.bench.act(vec![crate::browser::Act::RenameLocal {
        id: moved,
        name: "Kept.ne5p".into(),
    }]);
    let acts = session.bench.browser.answer("Overwrite");
    session.bench.act(acts);
    session.sync();
    session.let_go();
    session.sync();

    assert!(session.bench.workspace.get(moved).is_none());
    assert!(!session.bench.tabs.holds(moved), "its tab closed");
    assert!(!session.bench.queue.holds(moved), "it left the queue");
    assert!(
        !root.at("Moved.ne5p").exists(),
        "the file it came from is gone"
    );
}

/// An edit made to the asset an overwrite came from while the overwrite was in flight is
/// in nothing the overwrite wrote, so the asset stays, with its edit and its file.
#[test]
fn an_overwrite_keeps_its_source_where_it_was_edited_meanwhile() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let (ours, theirs) = (with_gain(&program, "96"), with_gain(&program, "12"));
    fs::write(root.at("Kept.ne5p"), &theirs).unwrap();
    fs::write(root.at("Moved.ne5p"), &ours).unwrap();
    let mut session = Session::open(&root);
    let moved = session.named("Moved.ne5p");

    session.bench.act(vec![crate::browser::Act::RenameLocal {
        id: moved,
        name: "Kept.ne5p".into(),
    }]);
    let acts = session.bench.browser.answer("Overwrite");
    session.bench.act(acts);
    let meanwhile = with_gain(&program, "40");
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.replace_bytes(moved, meanwhile.clone(), Cause::User, log);
    session.sync();
    session.let_go();
    session.sync();

    assert_eq!(root.read("Kept.ne5p"), ours, "the overwrite landed");
    let entity = session
        .bench
        .workspace
        .get(moved)
        .expect("the source stays");
    assert_eq!(entity.bytes, meanwhile, "with its edit");
    assert_eq!(root.read("Moved.ne5p"), ours, "and its file");
}

#[test]
fn an_overwrite_removes_the_file_it_came_from_once_it_lands() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let (ours, theirs) = (with_gain(&program, "96"), with_gain(&program, "12"));
    fs::write(root.at("Kept.ne5p"), &theirs).unwrap();
    fs::write(root.at("Moved.ne5p"), &ours).unwrap();
    let mut session = Session::open(&root);
    let (kept, moved) = (session.named("Kept.ne5p"), session.named("Moved.ne5p"));

    session.bench.act(vec![crate::browser::Act::RenameLocal {
        id: moved,
        name: "Kept.ne5p".into(),
    }]);
    let acts = session.bench.browser.answer("Overwrite");
    session.bench.act(acts);
    session.sync();
    session.let_go();
    session.sync();

    assert_eq!(root.read("Kept.ne5p"), ours);
    assert!(
        !root.at("Moved.ne5p").exists(),
        "the file it came from is gone"
    );
    assert!(session.bench.workspace.get(moved).is_none());
    assert!(!session.bench.workspace.get(kept).unwrap().is_unsaved());
}

#[test]
fn a_save_asked_of_a_resting_edit_runs_after_its_file_is_read_again_unchanged() {
    let root = Temp::new();
    let (mut session, id, bytes) = resting_sample(&root);
    touch(&root, "Zoned.nsmp");
    session.store.focus(false);
    session.store.focus(true);
    assert!(session.store.scanning(), "a rescan is in flight");

    session.rename_resting(id, "Vibes");
    while session.store.scanning() {
        assert!(session.next(), "the rescan answered");
    }
    session.sync();

    assert!(session.bench.browser.asking().is_none(), "nothing to ask");
    let edited = crate::document::sample::apply(&bytes, &[("name".into(), "Vibes".into())]);
    assert!(root.read("Zoned.nsmp") == edited.unwrap(), "the save ran");
    assert!(!session.bench.workspace.get(id).unwrap().is_unsaved());
}

/// A sample instrument holding an unsaved edit over its file, whose file is saved over
/// outside drawbar, is not read whole to keep the edit apart: it rests in the new file,
/// which its edit follows where it still applies, and drawbar asks what to do.
#[test]
fn a_resting_sample_changed_outside_under_an_edit_is_never_read_whole() {
    let root = Temp::new();
    let (mut session, id, bytes) = resting_sample(&root);
    session.edit_resting(id, &bytes);
    let before = session
        .bench
        .workspace
        .get(id)
        .unwrap()
        .rests()
        .unwrap()
        .clone();
    let theirs =
        crate::testing::zoned_sample(drawbar_format::formats::nsmp::codec::Layout::V2, 184);
    write_later(&root, "Zoned.nsmp", &theirs);

    session.settle();

    assert_eq!(before.take_reads(), [], "nothing read the old file");
    let entity = session.bench.workspace.get(id).unwrap();
    let file = entity.rests().expect("it rests in the file there now");
    assert_eq!(file.len, theirs.len() as u64);
    assert_eq!(entity.held_whole(), 0);
    let (title, _) = session.bench.browser.asking().expect("a question");
    assert!(title.contains("Zoned.nsmp"), "{title}");
}

/// A piano library rooted at each of `roots`, every key mapped to the nearest, each
/// stroke `blocks` blocks of audio.
fn piano_rooted(roots: &[u8], blocks: u16) -> Vec<u8> {
    use drawbar_format::formats::npno::synthetic::{take, Build};
    use drawbar_format::formats::npno::Bank;

    Build {
        version: 0x464,
        channels: 1,
        takes: roots
            .iter()
            .map(|root| take(*root, Bank::Attack, 0, blocks))
            .collect(),
        map: (21..=108)
            .map(|key: u8| {
                let root = roots.iter().min_by_key(|root| root.abs_diff(key));
                (key, *root.expect("a root"))
            })
            .collect(),
    }
    .bytes()
    .expect("the builder lays out a library")
}

/// A library holding a piano library resting in its file under a plan that renames it
/// and drops the strokes rooted at 60, and that plan.
fn planned_piano(root: &Temp) -> (Session, u64, crate::document::piano::Plan) {
    fs::write(root.at("Grand.npno"), piano_rooted(&[48, 60, 72], 4)).unwrap();
    let mut session = Session::listed(root);
    session.ask_all();
    let id = session.only();
    let plan = crate::document::piano::Plan::trimmed("Trimmed", 60, 0);
    let workspace = &mut session.bench.workspace;
    workspace.hold_edit(
        id,
        Some(crate::rewrite::Edit::Piano(plan.clone())),
        Cause::User,
    );
    assert!(workspace.get(id).unwrap().is_unsaved());
    (session, id, plan)
}

#[test]
fn a_save_of_an_edit_over_its_file_is_refused_where_nothing_may_be_written() {
    let (root, _) = newer_drawbar_wrote();
    let (mut session, id, _) = planned_piano(&root);
    assert!(session.store.read_only().is_some());
    assert!(session.bench.workspace.save_edit(id));

    session.sync();

    let workspace = &session.bench.workspace;
    assert!(!workspace.saving_edit(id), "nothing waits on it");
    assert!(workspace.get(id).unwrap().is_unsaved(), "the edit is kept");
}

/// A piano library whose file is saved over outside drawbar under an unsaved plan keeps
/// the plan, made again over the file as it is now, and drawbar asks whose to keep.
/// Keeping mine saves the plan over their file.
#[test]
fn a_plan_over_a_resting_piano_changed_outside_is_made_again_over_theirs() {
    let root = Temp::new();
    let (mut session, id, plan) = planned_piano(&root);
    let theirs = piano_rooted(&[48, 60, 72], 5);
    fs::write(root.at("Grand.npno"), &theirs).unwrap();

    session.settle();

    let workspace = &session.bench.workspace;
    let entity = workspace.get(id).unwrap();
    let file = entity.rests().expect("it rests in their file");
    assert_eq!(file.len, theirs.len() as u64);
    let (over, _) = workspace
        .edit_of(id)
        .expect("the plan applies to their file");
    assert!(std::sync::Arc::ptr_eq(over, file));
    assert!(entity.is_unsaved());
    let (title, answers) = session.bench.browser.asking().expect("a question");
    assert_eq!(title, "“Grand.npno” has changed");
    assert_eq!(
        answers,
        ["Keep my edits", "Keep both", "Use the file on disk"]
    );

    session.bench.browser.answer("Keep my edits");
    assert!(session.bench.workspace.save_edit(id));
    session.sync();
    let made = crate::document::piano::rebuild(&theirs, &plan).unwrap();
    assert!(root.read("Grand.npno") == made, "their file under my plan");
    assert!(!session.bench.workspace.get(id).unwrap().is_unsaved());
}

/// A plan that no longer applies to the file saved over it outside drawbar is kept as
/// it was, unsaved, and drawbar asks whose to keep. It is neither saved nor copied
/// beside the file, and taking theirs lets it go.
#[test]
fn a_plan_that_no_longer_applies_to_its_changed_file_is_kept_until_theirs_is_taken() {
    let root = Temp::new();
    let (mut session, id, plan) = planned_piano(&root);
    // Dropping the strokes rooted at 60 would leave this library none.
    let theirs = piano_rooted(&[60], 4);
    fs::write(root.at("Grand.npno"), &theirs).unwrap();

    session.settle();

    let workspace = &session.bench.workspace;
    assert_eq!(
        workspace.edit(id),
        Some(&crate::rewrite::Edit::Piano(plan)),
        "the plan is kept as it was"
    );
    assert!(workspace.unapplied(id).is_some());
    assert!(workspace.get(id).unwrap().is_unsaved());
    let (title, _) = session.bench.browser.asking().expect("a question");
    assert_eq!(title, "“Grand.npno” has changed");
    assert!(session.said("does not apply to the file as it is now") > 0);

    let acts = session.bench.browser.answer("Keep both");
    session.bench.act(acts);
    session.sync();
    let files: Vec<String> = root
        .names("")
        .into_iter()
        .filter(|name| name != ".drawbar")
        .collect();
    assert_eq!(files, ["Grand.npno"], "nothing was copied");
    assert_eq!(session.said("was not copied"), 1);
    assert!(
        session.bench.workspace.edit(id).is_some(),
        "the plan is still kept"
    );
    assert!(
        !session.bench.workspace.save_edit(id),
        "and cannot be saved"
    );

    session.bench.act(vec![crate::browser::Act::Revert(id)]);
    session.sync();
    let workspace = &session.bench.workspace;
    assert!(workspace.edit(id).is_none());
    assert!(!workspace.get(id).unwrap().is_unsaved());
    assert!(root.read("Grand.npno") == theirs);
}

#[test]
fn a_sample_edit_that_no_longer_applies_to_its_changed_file_is_kept() {
    let root = Temp::new();
    let (mut session, id, _) = resting_sample(&root);
    let sets = vec![("zone3.root_key".to_string(), "C5".to_string())];
    let edit = crate::rewrite::Edit::Sample(sets);
    let workspace = &mut session.bench.workspace;
    workspace.hold_edit(id, Some(edit.clone()), Cause::User);
    assert!(
        workspace.edit_of(id).is_some(),
        "the edit applies to the file"
    );
    let theirs = crate::testing::sample_bytes();
    fs::write(root.at("Zoned.nsmp"), &theirs).unwrap();

    session.settle();

    let workspace = &session.bench.workspace;
    assert_eq!(workspace.edit(id), Some(&edit));
    assert!(workspace.unapplied(id).is_some(), "their file has one zone");
    assert!(workspace.get(id).unwrap().is_unsaved());
    assert!(session.bench.browser.asking().is_some());
}

/// A file saved over outside drawbar with what an unsaved edit of it makes leaves the
/// edit nothing to change, so it is let go and nothing is asked.
#[test]
fn an_edit_their_file_already_holds_is_let_go_without_asking() {
    let root = Temp::new();
    let (mut session, id, bytes) = resting_sample(&root);
    let theirs = session.edit_resting(id, &bytes);
    write_later(&root, "Zoned.nsmp", &theirs);

    session.settle();

    let workspace = &session.bench.workspace;
    assert!(workspace.edit(id).is_none());
    assert!(!workspace.get(id).unwrap().is_unsaved());
    assert!(session.bench.browser.asking().is_none(), "nothing to ask");
}

/// A file saved over outside drawbar with what an unsaved piano plan over it makes leaves
/// the plan nothing to change, so it is let go and nothing is asked.
#[test]
fn a_piano_plan_their_file_already_holds_is_let_go_without_asking() {
    let root = Temp::new();
    let bytes = piano_rooted(&[48, 60, 72], 4);
    fs::write(root.at("Grand.npno"), &bytes).unwrap();
    let mut session = Session::listed(&root);
    session.ask_all();
    let id = session.only();
    let plan = crate::document::piano::Plan::trimmed("Trimmed", 60, 0);
    let theirs = crate::document::piano::rebuild(&bytes, &plan).unwrap();
    let workspace = &mut session.bench.workspace;
    workspace.hold_edit(id, Some(crate::rewrite::Edit::Piano(plan)), Cause::User);
    assert!(workspace.edit_of(id).is_some(), "the plan applies");
    fs::write(root.at("Grand.npno"), &theirs).unwrap();

    session.settle();

    let workspace = &session.bench.workspace;
    assert!(workspace.edit(id).is_none());
    assert!(!workspace.get(id).unwrap().is_unsaved());
    assert!(session.bench.browser.asking().is_none(), "nothing to ask");
}

impl Session {}

#[test]
fn the_demo_sounds_land_as_files_in_their_folder_and_are_not_filed_twice() {
    use crate::demo::{self, published, FOLDER};

    let root = Temp::new();
    let mut first = Session::listed(&root);
    let Bench {
        workspace,
        browser,
        log,
        ..
    } = &mut first.bench;
    let filed = demo::file(published(), workspace, &mut browser.folders, log);
    assert_eq!(filed, demo::FILES.len());
    first.close();
    let mut names: Vec<String> = published().into_iter().map(|(name, _)| name).collect();
    names.sort();
    assert_eq!(root.names(FOLDER), names);
    for (name, bytes) in published() {
        assert_eq!(root.read(&format!("{FOLDER}/{name}")), bytes, "{name}");
    }

    let mut second = Session::listed(&root);
    let unsure = demo::unsure(&published(), &second.bench.workspace);
    assert_eq!(
        unsure.len(),
        demo::FILES.len(),
        "unread, each might be a demo"
    );
    second.read_all();
    assert_eq!(
        demo::unsure(&published(), &second.bench.workspace),
        Vec::<u64>::new()
    );
    let Bench {
        workspace,
        browser,
        log,
        ..
    } = &mut second.bench;
    assert_eq!(
        demo::file(published(), workspace, &mut browser.folders, log),
        0
    );
    second.close();
    assert_eq!(root.names(FOLDER), names);
}

#[test]
fn a_failed_answer_counts_each_step_and_how_it_failed_once() {
    let path = LibPath::parse("Strings/Cello.npno").unwrap();
    let denied = || Err(Failure::Io("permission denied".into()));
    let read = Event::Read(vec![
        (1, denied()),
        (2, denied()),
        (3, Err(Failure::Room(1 << 30))),
    ]);
    assert_eq!(read.faults(), ["read-io", "read-room"].into());
    let saved = Event::Saved {
        id: 1,
        path: path.clone(),
        result: Err(Failure::Moved),
    };
    assert_eq!(saved.faults(), ["save-changed"].into());
    let moved = Event::Moved {
        from: path.clone(),
        to: path,
        result: Err(Failure::Io("taken".into())),
    };
    assert_eq!(moved.faults(), ["move"].into());
    let refused = Event::Committed {
        made: None,
        undoable: false,
        forgot: false,
        finished: None,
        waiting: Waiting::Nothing,
        label: "Tag".into(),
        result: Err("read-only".into()),
    };
    assert_eq!(refused.faults(), ["intent"].into());
}

/// A library of real files, as the user leaves them: three programs, a WAV and a file
/// drawbar does not open.
fn mixed(root: &Temp) {
    let program = Fresh::Program.bytes().unwrap();
    fs::create_dir(root.at("Live")).unwrap();
    fs::write(root.at("Live/Grand.ne5p"), with_gain(&program, "12")).unwrap();
    fs::write(root.at("Live/Organ.ne5p"), with_gain(&program, "24")).unwrap();
    fs::write(root.at("Strings.ne5p"), with_gain(&program, "36")).unwrap();
    fs::write(root.at("cello.wav"), crate::testing::wav_bytes()).unwrap();
    fs::write(root.at("Live/set list.pdf"), b"%PDF").unwrap();
}

/// What each asset of a session wears, by name, leaving out the untagged.
fn tagged(session: &Session) -> Vec<(String, Vec<String>)> {
    let mut tagged: Vec<(String, Vec<String>)> = session
        .bench
        .workspace
        .listed()
        .map(|entity| (entity.name.clone(), session.worn(entity.id)))
        .filter(|(_, worn)| !worn.is_empty())
        .collect();
    tagged.sort();
    tagged
}

fn wears(name: &str, tags: &[&str]) -> (String, Vec<String>) {
    let tags = tags.iter().map(|tag| tag.to_string()).collect();
    (name.to_string(), tags)
}

/// The whole of what the library keeps on toshokan, through the browser's acts: a folder
/// of real files opens as a library, a tag and a tag's rename are each one change, they
/// come back from the folder at the next open, another drawbar's change shows at a
/// refresh and says whose it was, and an undo takes back this session's last change alone.
#[test]
fn tags_are_kept_by_the_library_shared_by_writers_and_undone_one_change_at_a_time() {
    let root = Temp::new();
    mixed(&root);
    let mut first = Session::listed(&root);
    let mut names: Vec<String> = first
        .bench
        .workspace
        .listed()
        .map(|entity| entity.path.as_ref().unwrap().to_string())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "Live/Grand.ne5p",
            "Live/Organ.ne5p",
            "Strings.ne5p",
            "cello.wav"
        ]
    );
    let others: Vec<&str> = first
        .bench
        .browser
        .folders
        .others
        .iter()
        .map(LibPath::as_str)
        .collect();
    assert_eq!(others, ["Live/set list.pdf"], "a hidden file");

    let grand = first.named("Grand.ne5p");
    let organ = first.named("Organ.ne5p");
    first.tag(&[grand], "Sunday");
    first.tag(&[organ], "Sunday");
    first.rename_tag("Sunday", "Gig");
    let both = vec![wears("Grand.ne5p", &["Gig"]), wears("Organ.ne5p", &["Gig"])];
    assert_eq!(tagged(&first), both);
    first.undo();
    let renamed_back = vec![
        wears("Grand.ne5p", &["Sunday"]),
        wears("Organ.ne5p", &["Sunday"]),
    ];
    assert_eq!(tagged(&first), renamed_back, "the rename is one change");
    first.redo();
    assert_eq!(tagged(&first), both);
    first.close();

    let mut first = Session::listed(&root);
    assert_eq!(tagged(&first), both, "read from the folder");
    let strings = first.named("Strings.ne5p");
    first.tag(&[strings], "Loud");

    let mut second = Session::listed(&root);
    let organ = second.named("Organ.ne5p");
    second.tag(&[organ], "Ballad");
    assert_eq!(first.said("changed the tags of"), 0, "not yet read");
    first.refresh();
    assert_eq!(
        first.said("Another drawbar changed the tags of “Organ.ne5p”."),
        1
    );
    let all = vec![
        wears("Grand.ne5p", &["Gig"]),
        wears("Organ.ne5p", &["Ballad", "Gig"]),
        wears("Strings.ne5p", &["Loud"]),
    ];
    assert_eq!(tagged(&first), all);

    first.undo();
    let undone = vec![
        wears("Grand.ne5p", &["Gig"]),
        wears("Organ.ne5p", &["Ballad", "Gig"]),
    ];
    assert_eq!(
        tagged(&first),
        undone,
        "this session's last change, not theirs"
    );
    first.redo();
    assert_eq!(tagged(&first), all);
    first.close();
    second.close();
    let again = Session::listed(&root);
    assert_eq!(
        tagged(&again),
        all,
        "both writers' changes, from the folder"
    );
}

/// A file nothing is said about is no entity, and keeps its id when the library makes it
/// one to tag it, and again when an undo lets that entity go.
#[test]
fn a_file_keeps_its_id_as_it_becomes_an_entity_and_stops_being_one() {
    let root = Temp::new();
    mixed(&root);
    let mut session = Session::listed(&root);
    let grand = session.named("Grand.ne5p");
    assert_eq!(
        session.store.key(grand),
        Some(Key::File(LibPath::parse("Live/Grand.ne5p").unwrap()))
    );
    session.tag(&[grand], "Sunday");
    assert!(
        matches!(session.store.key(grand), Some(Key::Entity(_))),
        "an entity once tagged"
    );
    assert_eq!(session.named("Grand.ne5p"), grand);
    session.undo();
    assert_eq!(
        session.store.key(grand),
        Some(Key::File(LibPath::parse("Live/Grand.ne5p").unwrap())),
        "a file again"
    );
    assert_eq!(session.named("Grand.ne5p"), grand, "the same asset");
    assert_eq!(session.bench.workspace.listed().count(), 4);
    assert!(session.worn(grand).is_empty());
}

/// Untagging an asset takes its tag off it alone; a tag nothing wears any more leaves
/// the list once the library says so.
#[test]
fn a_tag_taken_off_its_last_asset_leaves_the_list() {
    let root = Temp::new();
    mixed(&root);
    let mut session = Session::listed(&root);
    let (grand, organ) = (session.named("Grand.ne5p"), session.named("Organ.ne5p"));
    let tag = session.tag(&[grand, organ], "Sunday");
    session.bench.act(vec![crate::browser::Act::Untag {
        ids: vec![grand],
        tag,
    }]);
    session.decided();
    assert_eq!(tagged(&session), [wears("Organ.ne5p", &["Sunday"])]);
    session.bench.act(vec![crate::browser::Act::RemoveTag(tag)]);
    session.decided();
    assert!(tagged(&session).is_empty());
    assert!(session.bench.browser.tags.all().is_empty());
}

/// Each change to a file is one undo step: undoing a delete, a rename, a save and the
/// file's making puts the folder back as it was before each, and the asset follows its
/// file without a word about changes outside drawbar.
#[test]
fn a_file_made_saved_renamed_and_deleted_is_undone_a_step_at_a_time() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let made = root.read("untitled.ne5p");
    let saved = with_gain(&made, "96");
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.replace_bytes(id, saved.clone(), Cause::User, log);
    workspace.mark_saved(id);
    session.sync();
    let renamed = LibPath::root().join("Renamed.ne5p");
    session.bench.workspace.place(id, renamed);
    session.sync();
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.remove(id, log);
    session.sync();
    assert_eq!(root.names(""), [".drawbar"]);

    session.undo();
    session.refocus();
    assert_eq!(root.read("Renamed.ne5p"), saved, "the delete is undone");
    let back = session.only();
    session.undo();
    session.refocus();
    assert_eq!(root.names(""), [".drawbar", "untitled.ne5p"]);
    assert_eq!(
        session.path(back).as_deref(),
        Some("untitled.ne5p"),
        "the asset follows its file back"
    );
    session.undo();
    session.refocus();
    session.read_all();
    assert_eq!(root.read("untitled.ne5p"), made, "the save is undone");
    assert_eq!(session.bytes(back), made);
    session.undo();
    session.refocus();
    assert_eq!(root.names(""), [".drawbar"], "the making is undone");
    assert_eq!(session.bench.workspace.listed().count(), 0);
    for outside in [" in the library folder.", "changed elsewhere", "appeared"] {
        assert_eq!(session.said(outside), 0, "{outside}");
    }
}

impl Session {
    /// The documents the step Undo takes next saved from their bodies, and did nothing
    /// else.
    fn saved_by_next_undo(&mut self) -> Vec<crate::timeline::Saved> {
        let Went::Library(taken) = self.timeline.undo(&mut Unrecorded) else {
            panic!("the library's step is next");
        };
        let saved = taken.saved().to_vec();
        self.timeline.put_back(Asked::Undo(taken));
        saved
    }
}

fn identity(path: &str, bytes: &[u8]) -> toshokan::Identity {
    identity_of_bytes(&LibPath::parse(path).unwrap(), bytes).expect("a library file")
}

#[test]
fn a_save_step_names_the_document_with_the_file_it_replaced_and_the_file_it_left() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    assert_eq!(session.saved_by_next_undo(), [], "a new file is no save");
    let made = root.read("untitled.ne5p");
    let edited = session.edit(id, "96");
    session.bench.workspace.mark_saved(id);
    session.sync();

    let [saved] = &session.saved_by_next_undo()[..] else {
        panic!("one document is saved");
    };
    let files = |filed: &crate::timeline::Filed| (filed.identity, filed.baseline.bytes().to_vec());
    assert_eq!(saved.id, id);
    assert_eq!(
        files(&saved.before),
        (identity("untitled.ne5p", &made), made)
    );
    assert_eq!(
        files(&saved.after),
        (identity("untitled.ne5p", &edited), edited)
    );
}

#[test]
fn a_save_of_several_files_names_each_and_one_with_another_change_names_none() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (a, b) = (session.create(), session.create());
    session.sync();
    for id in [a, b] {
        session.edit(id, "96");
        session.bench.workspace.mark_saved(id);
    }
    session.sync();
    let saved = session.saved_by_next_undo();
    let ids: Vec<u64> = saved.iter().map(|saved| saved.id).collect();
    assert_eq!(ids, [a, b], "Save 2 files");

    session.edit(a, "12");
    session.bench.workspace.mark_saved(a);
    let renamed = LibPath::root().join("Renamed.ne5p");
    session.bench.workspace.place(b, renamed);
    session.sync();
    assert_eq!(session.saved_by_next_undo(), [], "a save and a rename");
}

#[test]
fn a_save_over_another_sound_or_through_a_resting_file_names_none() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("Kept.ne5p"), with_gain(&program, "12")).unwrap();
    fs::write(root.at("Moved.ne5p"), with_gain(&program, "96")).unwrap();
    let mut session = Session::open(&root);
    let moved = session.named("Moved.ne5p");
    session.bench.act(vec![crate::browser::Act::RenameLocal {
        id: moved,
        name: "Kept.ne5p".into(),
    }]);
    let acts = session.bench.browser.answer("Overwrite");
    session.bench.act(acts);
    session.sync();
    assert_eq!(session.saved_by_next_undo(), [], "an overwrite");

    let root = Temp::new();
    let (mut session, id, _) = resting_sample(&root);
    session.rename_resting(id, "Vibes");
    session.sync();
    assert_eq!(session.saved_by_next_undo(), [], "a rewrite");
}

/// The documents of a session, as the timeline puts back what they held.
struct Held<'a>(&'a mut Bench);

impl Documents for Held<'_> {
    fn holds(&self, id: u64, working: &mut Working) -> bool {
        self.0.workspace.working(id).as_ref() == Some(working)
    }

    fn hold(&mut self, id: u64, working: &Working) -> bool {
        let Bench { workspace, log, .. } = &mut self.0;
        workspace.hold(id, working, log)
    }
}

impl Session {
    /// A program made, written, then edited to `gain` and saved: its id, and the file's
    /// bytes before and after the save.
    fn saved_once(&mut self, gain: &str) -> (u64, Vec<u8>, Vec<u8>) {
        let id = self.create();
        self.sync();
        let made = self.bytes(id);
        let edited = self.edit(id, gain);
        self.bench.workspace.mark_saved(id);
        self.sync();
        (id, made, edited)
    }

    /// Record the edits made since the last call as one step each, as a frame ends.
    fn record(&mut self) {
        for note in self.bench.workspace.take_notes() {
            let after = self.bench.workspace.working(note.id).expect("held");
            let label = format!("Edit “{}”", note.id);
            let gesture = crate::timeline::Gesture::Over;
            self.timeline
                .record(note.id, label, note.before, after, gesture);
        }
    }
}

#[test]
fn a_save_its_undo_and_its_redo_change_what_the_document_holds_nowhere() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, edited) = session.saved_once("96");
    let held = session.bench.workspace.working(id);

    session.undo();
    session.settle();
    assert_eq!(root.read("untitled.ne5p"), made, "the file is as it was");
    assert_eq!(session.bench.workspace.working(id), held);
    assert!(
        session.unsaved(id),
        "the document holds what the file does not"
    );

    session.redo();
    session.settle();
    assert_eq!(root.read("untitled.ne5p"), edited);
    assert_eq!(session.bench.workspace.working(id), held);
    assert!(!session.unsaved(id));
    assert_eq!(session.said("has changed"), 0);
    assert_eq!(session.bench.workspace.saves_unanswered(), 0);
}

#[test]
fn undoing_a_save_under_an_unsaved_edit_asks_nothing_and_keeps_the_edit() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, _) = session.saved_once("96");
    let edit = session.edit(id, "12");

    session.undo();
    session.settle();

    assert_eq!(root.read("untitled.ne5p"), made);
    assert_eq!(session.bytes(id), edit);
    assert!(session.unsaved(id));
    assert_eq!(session.bench.browser.asking(), None);
}

#[test]
fn a_save_undone_at_its_files_length_and_time_still_moves_what_the_document_was_saved_as() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    touch(&root, "untitled.ne5p");
    session.refocus();
    let made = root.read("untitled.ne5p");
    let edited = session.edit(id, "96");
    assert_eq!(made.len(), edited.len());
    session.bench.workspace.mark_saved(id);
    session.sync();
    touch(&root, "untitled.ne5p");
    session.refocus();

    session.undo();
    session.settle();

    let entity = session.bench.workspace.get(id).expect("held");
    assert_eq!(*entity.saved.bytes(), made);
    assert!(entity.is_unsaved());
}

impl Session {
    /// Undo the save step Undo names, and wait for the library's answer to it alone.
    fn undo_answered(&mut self) {
        self.press(false);
        while self.store.changing() {
            assert!(self.next(), "the undo answered");
        }
    }

    /// Wait, folding no answer in, until the library's thread has run through every
    /// command sent. It counts a command as run after it sent the command's last answer.
    fn ran(&self) {
        let patience = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while self.store.writing() {
            let waited = std::time::Instant::now() < patience;
            assert!(waited, "the library ran its commands");
            std::thread::yield_now();
        }
    }

    /// Undo the save of the file at `at`, which leaves it holding `made`, and let
    /// `outside` change the file before the answer is followed.
    fn undo_then(&mut self, root: &Temp, at: &str, made: &[u8], outside: impl FnOnce()) {
        self.press(false);
        self.ran();
        assert_eq!(root.read(at), made, "the undo wrote the file");
        outside();
        self.decided();
        self.settle();
    }
}

#[test]
fn the_undo_of_a_save_moves_what_the_document_was_saved_as_when_the_library_answers() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, edited) = session.saved_once("96");

    session.undo_answered();
    session.written();

    assert_eq!(root.read("untitled.ne5p"), made);
    assert_eq!(session.bytes(id), edited);
    assert_eq!(
        *session.bench.workspace.get(id).expect("held").saved.bytes(),
        made
    );
    assert!(session.unsaved(id));
}

#[test]
fn a_file_changed_right_after_the_undo_of_its_save_asks_and_keeps_the_edit() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, edited) = session.saved_once("96");
    let theirs = with_gain(&edited, "12");

    let write = || write_later(&root, "untitled.ne5p", &theirs);
    session.undo_then(&root, "untitled.ne5p", &made, write);

    assert_eq!(
        session.bytes(id),
        edited,
        "the document keeps what it holds"
    );
    assert!(
        session.bench.browser.asking().is_some(),
        "the user is asked"
    );
}

#[test]
fn a_file_deleted_right_after_the_undo_of_its_save_keeps_its_document_as_missing() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, edited) = session.saved_once("96");

    let delete = || fs::remove_file(root.at("untitled.ne5p")).unwrap();
    session.undo_then(&root, "untitled.ne5p", &made, delete);

    assert_eq!(
        session.bytes(id),
        edited,
        "the document keeps what it holds"
    );
    assert!(session.bench.browser.folders.missing.contains(&id));
}

#[test]
fn a_save_right_after_a_rename_by_copy_lands_without_asking() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session
        .bench
        .workspace
        .place(id, LibPath::root().join("Renamed.ne5p"));
    session.written();
    let edited = session.edit(id, "96");

    session.bench.workspace.mark_saved(id);
    session.written();

    assert_eq!(root.read("Renamed.ne5p"), edited);
    assert!(!session.unsaved(id));
    assert_eq!(session.bench.browser.asking(), None);
}

#[test]
fn another_writers_change_read_with_the_undo_of_a_save_is_followed_as_one() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, edited) = session.saved_once("96");
    session.edit(id, "12");
    let theirs = with_gain(&edited, "40");

    let write = || write_later(&root, "untitled.ne5p", &theirs);
    session.undo_then(&root, "untitled.ne5p", &made, write);

    let entity = session.bench.workspace.get(id).expect("held");
    assert_eq!(*entity.saved.bytes(), theirs);
    assert!(
        session.bench.browser.asking().is_some(),
        "the user is asked"
    );
}

#[test]
fn a_file_the_undo_of_a_save_left_that_cannot_be_read_is_followed_as_one_gone_outside() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, _) = session.saved_once("96");
    let edit = session.edit(id, "12");

    let delete = || fs::remove_file(root.at("untitled.ne5p")).unwrap();
    session.undo_then(&root, "untitled.ne5p", &made, delete);

    assert_eq!(session.said("is missing from the library folder"), 1);
    assert_eq!(session.bytes(id), edit);
}

#[test]
fn a_read_in_flight_when_the_undo_of_a_save_answers_moves_only_the_baseline() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, _) = session.saved_once("96");
    let held = session.bench.workspace.working(id);
    touch(&root, "untitled.ne5p");
    session.store.rescan();
    session.press(false);
    assert!(session.next(), "the rescan answered, and its read is sent");
    assert!(session.store.changing(), "behind the undo");

    session.decided();
    session.settle();

    let entity = session.bench.workspace.get(id).expect("held");
    assert_eq!(*entity.saved.bytes(), made);
    assert_eq!(session.bench.workspace.working(id), held);
    assert!(entity.is_unsaved());
    assert_eq!(session.bench.browser.asking(), None);
}

/// A save sent behind the undo of the save before it expects the file that undo
/// replaced, and is refused. It says so, and the document stays unsaved over the file
/// the undo left, which no question asks about.
#[test]
fn a_save_sent_behind_the_undo_of_a_save_is_refused_and_leaves_the_file_as_the_undo_did() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, _) = session.saved_once("96");

    session.press(false);
    let again = session.edit(id, "12");
    session.bench.workspace.mark_saved(id);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);
    session.decided();
    session.settle();

    assert_eq!(root.read("untitled.ne5p"), made);
    assert_eq!(session.said("was not saved"), 1);
    assert_eq!(session.bytes(id), again);
    let entity = session.bench.workspace.get(id).expect("held");
    assert_eq!(*entity.saved.bytes(), made);
    assert!(entity.is_unsaved());
    assert_eq!(session.bench.browser.asking(), None);
    assert_eq!(session.bench.workspace.saves_unanswered(), 0);
}

#[test]
fn a_save_asked_once_its_undo_is_answered_lands_over_the_file_the_undo_left() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, _, _) = session.saved_once("96");

    session.press(false);
    while session.store.changing() {
        assert!(session.next(), "the undo answered");
    }
    let again = session.edit(id, "12");
    session.bench.workspace.mark_saved(id);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);
    session.settle();

    assert_eq!(root.read("untitled.ne5p"), again);
    assert!(!session.unsaved(id));
    assert_eq!(session.bench.workspace.saves_unanswered(), 0);
    assert_eq!(session.bench.browser.asking(), None);
}

#[test]
fn undo_takes_an_edit_from_beneath_a_save_and_leaves_the_file_as_saved() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session.record();
    let before = session.bench.workspace.working(id);
    let edited = session.edit(id, "96");
    session.record();
    session.bench.workspace.mark_saved(id);
    session.sync();

    let went = session.timeline.undo(&mut Held(&mut session.bench));
    assert_eq!(went, Went::Edit(id));
    assert_eq!(root.read("untitled.ne5p"), edited, "the file is as saved");
    assert_eq!(session.bench.workspace.working(id), before);
    assert!(session.unsaved(id));

    let went = session.timeline.redo(&mut Held(&mut session.bench));
    assert_eq!(went, Went::Edit(id));
    assert_eq!(session.bytes(id), edited);
    assert!(!session.unsaved(id));
}

#[test]
fn an_edit_made_while_the_library_undoes_a_step_ends_its_redo_and_is_undone_first() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session.record();
    session.tag(&[id], "A");
    session.tag(&[id], "B");

    session.press(false);
    session.edit(id, "96");
    session.record();
    session.decided();
    assert_eq!(session.worn(id), ["A"]);
    assert_eq!(session.redo_label(), None, "the edit ended redo");

    let went = session.timeline.undo(&mut Held(&mut session.bench));
    assert_eq!(went, Went::Edit(id));
    session.undo();
    assert_eq!(session.worn(id), Vec::<String>::new());
    session.redo();
    assert_eq!(
        session.worn(id),
        ["A"],
        "the library redoes its own last undo"
    );
}

impl Session {
    /// The names of the library's tags, sorted.
    fn tag_names(&self) -> Vec<String> {
        let tags = self.bench.browser.tags.all().iter();
        let mut names: Vec<String> = tags.map(|tag| tag.name.clone()).collect();
        names.sort();
        names
    }

    /// Make a tag that nothing wears, as New tag… does with nothing picked, and wait
    /// until the library has committed it.
    fn make_tag(&mut self, name: &str) {
        self.bench.browser.tags.make(name).expect("a new tag");
        self.decided();
    }

    /// Remove the tag `name` as the browser does, and wait until it is committed.
    fn remove_tag(&mut self, name: &str) {
        let tags = &self.bench.browser.tags;
        let id = tags
            .all()
            .iter()
            .find(|tag| tag.name == name)
            .expect(name)
            .id;
        self.bench.act(vec![crate::browser::Act::RemoveTag(id)]);
        self.decided();
    }
}

/// A tag that nothing wears is kept by the library as a tag that wears: made, renamed
/// and removed, it is there or gone once drawbar opens the library again, and another
/// drawbar sees it at a refresh.
#[test]
fn a_tag_nothing_wears_is_kept_until_it_is_removed() {
    let root = Temp::new();
    let mut first = Session::listed(&root);
    first.make_tag("Spare");
    first.make_tag("Wedding");
    first.rename_tag("Wedding", "Gig");
    let mut second = Session::listed(&root);
    assert_eq!(second.tag_names(), ["Gig", "Spare"], "read from the folder");
    first.remove_tag("Spare");
    first.close();

    second.refresh();
    assert_eq!(second.tag_names(), ["Gig"], "another drawbar's removal");
    second.close();
    let third = Session::listed(&root);
    assert_eq!(third.tag_names(), ["Gig"]);
}

/// Renaming a tag to the name of another merges the two, here as in the library: one
/// row, worn by the assets of both, which a removal then takes off them all.
#[test]
fn renaming_a_tag_to_another_tags_name_merges_them() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let ids = [session.create(), session.create()];
    session.sync();
    session.tag(&[ids[0]], "Live");
    session.tag(&[ids[1]], "Studio");
    session.rename_tag("Live", "Studio");
    assert_eq!(session.tag_names(), ["Studio"], "one row");
    let studio = session.bench.browser.tags.all()[0].id;
    assert_eq!(session.bench.browser.tags.count(studio), 2);
    assert_eq!(session.worn(ids[0]), ["Studio"]);
    assert_eq!(session.worn(ids[1]), ["Studio"]);

    session.undo();
    assert_eq!(session.tag_names(), ["Live", "Studio"], "undone");
    assert_eq!(session.worn(ids[0]), ["Live"]);
    assert_eq!(session.worn(ids[1]), ["Studio"]);
    session.redo();
    session.remove_tag("Studio");
    assert_eq!(session.tag_names(), Vec::<String>::new());
    assert_eq!(session.worn(ids[0]), Vec::<String>::new());
    assert_eq!(session.worn(ids[1]), Vec::<String>::new());
}

impl Session {
    /// Edit the asset `id` held whole, leaving the edit unsaved.
    fn edit(&mut self, id: u64, gain: &str) -> Vec<u8> {
        let edited = with_gain(&self.bytes(id), gain);
        let Bench { workspace, log, .. } = &mut self.bench;
        workspace.replace_bytes(id, edited.clone(), Cause::User, log);
        edited
    }

    /// Open a view of program slot `at` of `instrument`, holding `bytes`, as a double
    /// click does, and let the store see it.
    fn view_slot(&mut self, instrument: &str, at: Location, bytes: Vec<u8>) -> u64 {
        self.store.attached(Some(instrument.to_string()));
        let origin = Origin::Device {
            class: ObjectClass::Program,
            at,
        };
        let Bench { workspace, log, .. } = &mut self.bench;
        let id = workspace.view("Grand".to_string(), origin, bytes, log);
        self.autosave();
        id
    }

    /// The autosave's pass, and every command it sent run through.
    fn autosave(&mut self) {
        let Bench {
            workspace, browser, ..
        } = &mut self.bench;
        self.store.sync(workspace, browser, Pass::Full);
        self.settle();
    }
}

/// Copy the folder at `from` to `to`, as it is now.
fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        match entry.file_type().unwrap().is_dir() {
            true => copy_tree(&entry.path(), &target),
            false => _ = fs::copy(entry.path(), target).unwrap(),
        }
    }
}

/// An unsaved edit is kept as a draft, outside the library folder, and is there again,
/// still unsaved, when drawbar opens the library after a quit.
#[test]
fn an_unsaved_edit_comes_back_after_a_quit() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    let id = first.create();
    first.sync();
    let file = root.read("untitled.ne5p");
    let edited = first.edit(id, "96");
    first.close();
    assert_eq!(root.read("untitled.ne5p"), file, "the file is not written");

    let second = Session::open(&root);
    let id = second.only();
    let entity = second.bench.workspace.get(id).unwrap();
    assert!(entity.is_unsaved());
    assert!(second.bytes(id) == edited);
    assert_eq!(second.said("has the unsaved edit it had"), 1);
    assert_eq!(second.said("appeared"), 0, "what was there is not news");
}

/// Opening a library and keeping an unsaved edit of one of its files writes nothing in
/// its folder: the edit is kept in this install's own state.
#[test]
fn keeping_an_unsaved_edit_writes_nothing_in_the_folder() {
    let root = Temp::new();
    fs::write(root.at("a.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut first = Session::open(&root);
    let a = first.named("a.ne5p");
    let edited = first.edit(a, "96");
    first.autosave();
    first.close();
    assert_eq!(root.names(""), ["a.ne5p"], "nothing beside the file");

    let again = Session::open(&root);
    assert!(again.bytes(again.named("a.ne5p")) == edited);
}

/// A whole view sent mid-session, as when most of what is shown changed at once, keeps
/// every asset shown before with its id, its tags and its unsaved edit, and adds the rest.
#[test]
fn a_whole_view_mid_session_keeps_what_was_shown_and_adds_the_rest() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session.tag(&[id], "Live");
    let edited = session.edit(id, "96");
    fs::create_dir(root.at("Many")).unwrap();
    for i in 0..1100 {
        fs::write(root.at(&format!("Many/{i:04}.pdf")), b"%PDF").unwrap();
    }
    session.settle();
    let shown = session.store.shown().expect("shown");
    let shown = (shown.files.len(), shown.others().len());
    assert_eq!(shown, (1, 1100), "every file is shown once");
    let entity = session
        .bench
        .workspace
        .get(id)
        .expect("the asset keeps its id");
    assert!(entity.is_unsaved());
    assert!(session.bytes(id) == edited);
    assert_eq!(session.worn(id), ["Live"]);
    assert_eq!(session.bench.browser.folders.others.len(), 1100);
    assert_eq!(session.said("” was deleted."), 0);
}

/// A library that stops answering in the middle of a command is asked about once it has
/// shown no life for a while, and letting it go names the edits it could not keep
/// rather than waiting for it.
#[test]
fn a_library_that_stops_answering_is_asked_about_and_let_go() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session.edit(id, "96");
    session.store.patience(std::time::Duration::from_millis(50));
    session.store.fault(Fault::Stall);
    session.store.rescan();
    std::thread::sleep(std::time::Duration::from_millis(100));
    session.poll();
    let (title, answers) = session.bench.browser.asking().expect("asked");
    assert_eq!(title, "The library is not answering");
    assert_eq!(answers, ["Keep waiting", "Close and reopen"]);
    let Bench {
        workspace,
        browser,
        queue,
        log,
        ..
    } = &mut session.bench;
    session
        .store
        .close(workspace, browser, queue, &mut session.timeline, log);
    let said = session.said("could not be written, since the library stopped answering");
    assert_eq!(said, 1, "the edit is named");
}

#[test]
fn a_library_whose_thread_panics_leaves_a_report_naming_where_that_is_offered() {
    let reports = Temp::new();
    crate::crash::keep_here(Some(reports.0.clone()));
    let root = Temp::new();
    let mut session = Session::open(&root);
    session.store.fault(Fault::Trap);
    session.store.rescan();
    for _ in 0..1000 {
        if session.store.stopped().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    crate::crash::keep_here(None);
    assert!(session.store.stopped().is_some(), "the thread stopped");
    let offered = crate::crash::Watch::at(Some(reports.0.clone())).due();
    let offered = offered.expect("a report is offered");
    let native = std::path::Path::new(file!()).with_file_name("native.rs");
    let at = format!("location: {}:", native.display());
    assert!(offered.report.contains(&at), "{at} in {}", offered.report);
    assert!(
        offered.report.contains("thread: library\n"),
        "{}",
        offered.report
    );
    assert!(
        offered
            .report
            .contains("the library's thread was made to fault"),
        "{}",
        offered.report
    );
}

#[test]
fn a_library_whose_thread_stops_says_so_and_is_let_go() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session.edit(id, "96");
    session.store.fault(Fault::Trap);
    session.store.rescan();
    for _ in 0..1000 {
        if session.store.stopped().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(session.store.stopped().is_some(), "the thread stopped");
    let Bench {
        workspace,
        browser,
        queue,
        log,
        ..
    } = &mut session.bench;
    session
        .store
        .close(workspace, browser, queue, &mut session.timeline, log);
    let said = session.said("could not be written, since the library stopped answering");
    assert_eq!(said, 1, "the edit is named");
}

/// An unsaved edit comes back at open though the local root cannot keep the identities
/// the first scan read: the scan goes on without them.
#[cfg(unix)]
#[test]
fn an_unsaved_edit_comes_back_though_the_identities_read_cannot_be_kept() {
    use std::os::unix::fs::PermissionsExt;

    let root = Temp::new();
    let mut first = Session::open(&root);
    let id = first.create();
    first.sync();
    let edited = first.edit(id, "96");
    first.close();
    // A file whose time moved has its identity read and kept, which a local root that
    // cannot be written fails.
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(60);
    let file = fs::File::options()
        .write(true)
        .open(root.at("untitled.ne5p"))
        .unwrap();
    file.set_modified(later).unwrap();
    let mode = |mode| fs::set_permissions(root.local(), fs::Permissions::from_mode(mode));
    mode(0o555).unwrap();

    let mut second = Session::listed(&root);
    mode(0o755).unwrap();
    assert_eq!(
        second.said("reading the library again"),
        0,
        "the scan went on"
    );
    second.read_all();
    let id = second.only();
    assert!(second.bench.workspace.get(id).unwrap().is_unsaved());
    assert!(second.bytes(id) == edited);
}

/// The autosave keeps an unsaved edit as a draft, so a drawbar stopped without a quit
/// finds it again, from the folder and this install's own state as it left them.
#[test]
fn an_unsaved_edit_the_autosave_kept_survives_a_crash() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    let id = first.create();
    first.sync();
    let edited = first.edit(id, "96");
    first.autosave();
    let crashed = Temp::new();
    copy_tree(&root.0, &crashed.0);
    copy_tree(&root.local(), &crashed.local());

    let second = Session::open(&crashed);
    let id = second.only();
    assert!(second.bench.workspace.get(id).unwrap().is_unsaved());
    assert!(second.bytes(id) == edited);
}

/// A draft over a file that changed outside drawbar since is shown over the file as it
/// is now, and drawbar asks which to keep.
#[test]
fn an_unsaved_edit_over_a_file_changed_since_asks_which_to_keep() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    let id = first.create();
    first.sync();
    let file = root.read("untitled.ne5p");
    let edited = first.edit(id, "96");
    first.close();
    fs::write(root.at("untitled.ne5p"), with_gain(&file, "12")).unwrap();

    let second = Session::open(&root);
    let id = second.only();
    assert!(second.bytes(id) == edited, "the edit shows");
    let (title, answers) = second.bench.browser.asking().expect("a question is asked");
    assert_eq!(title, "“untitled.ne5p” has changed");
    assert_eq!(
        answers,
        ["Keep my edits", "Keep both", "Use the file on disk"]
    );
}

/// An unsaved edit of a slot's view is kept by the slot, outside the library folder,
/// and is there again when the same instrument's slot is viewed after a quit.
#[test]
fn a_slot_views_unsaved_edit_comes_back_when_the_slot_is_viewed_again() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let at = Location::from_user(2, 7);
    let mut first = Session::open(&root);
    let id = first.view_slot("N1", at, program.clone());
    let edited = first.edit(id, "96");
    first.close();
    assert_eq!(
        root.names(""),
        Vec::<String>::new(),
        "nothing is written in the folder"
    );

    let mut second = Session::open(&root);
    let other = second.view_slot("N2", at, program.clone());
    assert!(second.bytes(other) == program, "another instrument's slot");
    let elsewhere = second.view_slot("N1", Location::from_user(2, 8), program.clone());
    assert!(second.bytes(elsewhere) == program, "another slot");
    let id = second.view_slot("N1", at, program.clone());
    assert!(second.bench.workspace.get(id).unwrap().is_unsaved());
    assert!(second.bytes(id) == edited);
    assert_eq!(second.said("has the unsaved edit it had"), 1);
    assert_eq!(second.said("appeared"), 0, "what was there is not news");
}

#[test]
fn a_slot_views_unsaved_edit_the_autosave_kept_survives_a_crash() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let at = Location::from_user(1, 1);
    let mut first = Session::open(&root);
    let id = first.view_slot("N1", at, program.clone());
    let edited = first.edit(id, "96");
    first.autosave();
    let crashed = Temp::new();
    copy_tree(&root.0, &crashed.0);
    copy_tree(&root.local(), &crashed.local());

    let mut second = Session::open(&crashed);
    let id = second.view_slot("N1", at, program);
    assert!(second.bytes(id) == edited);
}

/// A slot view's edit this install's own state could not keep is kept by the next
/// autosave once it can, and is there again after a quit.
#[cfg(unix)]
#[test]
fn a_slot_views_edit_the_autosave_failed_to_keep_is_kept_by_the_next() {
    use std::os::unix::fs::PermissionsExt;

    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let at = Location::from_user(1, 1);
    let mut first = Session::open(&root);
    let id = first.view_slot("N1", at, program.clone());
    first.edit(id, "96");
    first.autosave();
    let kept = root.local().join("unsaved");
    let mode = |mode| fs::set_permissions(&kept, fs::Permissions::from_mode(mode));
    mode(0o555).unwrap();
    let edited = first.edit(id, "12");
    first.autosave();
    mode(0o755).unwrap();
    assert_eq!(
        first.said("could not be kept for later"),
        1,
        "the keep failed"
    );
    first.autosave();
    first.close();

    let mut second = Session::open(&root);
    let id = second.view_slot("N1", at, program);
    assert!(second.bytes(id) == edited, "the latest edit");
}

/// A slot view's edit kept loses nothing at a tab's close, and one whose keep has not
/// landed does.
#[test]
fn a_slot_views_edit_whose_keep_has_not_landed_is_losing() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let mut session = Session::open(&root);
    let id = session.view_slot("N1", Location::from_user(1, 1), program);
    session.edit(id, "96");
    session.autosave();
    let Bench {
        workspace, browser, ..
    } = &session.bench;
    assert!(!session.store.losing(workspace, browser), "once kept");

    session.edit(id, "12");
    session.store.fault(Fault::Stall);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Full);
    let losing = session.store.losing(workspace, browser);
    session.let_go_stalled();
    assert!(losing, "while the keep of the next edit is stalled");
}

impl Session {
    /// Close a library whose thread never finishes the command it took, once it is
    /// asked about: a library not asked about would be waited for.
    fn let_go_stalled(mut self) {
        self.store.patience(std::time::Duration::ZERO);
        for _ in 0..1000 {
            self.poll();
            if self.bench.browser.asking().is_some() {
                return self.close();
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("the stalled library was never asked about");
    }

    /// The autosave's pass, with nothing it sent answered yet.
    fn autosave_unanswered(&mut self) {
        let Bench {
            workspace, browser, ..
        } = &mut self.bench;
        self.store.sync(workspace, browser, Pass::Full);
    }
}

/// A slot view reverted while the keep of its edit is in flight lets go of that edit,
/// so a drawbar stopped without a quit does not bring it back.
#[test]
fn a_slot_view_reverted_while_its_keep_is_in_flight_leaves_no_kept_edit() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let at = Location::from_user(1, 1);
    let mut first = Session::open(&root);
    let id = first.view_slot("N1", at, program.clone());
    first.edit(id, "96");
    first.autosave_unanswered();
    let Bench { workspace, log, .. } = &mut first.bench;
    workspace.revert(id, log);
    first.autosave();
    let crashed = Temp::new();
    copy_tree(&root.0, &crashed.0);
    copy_tree(&root.local(), &crashed.local());

    let mut second = Session::open(&crashed);
    let id = second.view_slot("N1", at, program);
    assert!(!second.bench.workspace.get(id).unwrap().is_unsaved());
    assert_eq!(second.said("has the unsaved edit it had"), 0);
}

/// The answer to an older keep, folded in after a newer edit, marks only the older
/// edit kept: the newer one, whose own keep failed, is kept by the next autosave.
#[test]
fn an_older_keeps_answer_never_marks_a_newer_edit_kept() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let at = Location::from_user(1, 1);
    let mut first = Session::open(&root);
    let id = first.view_slot("N1", at, program.clone());
    first.edit(id, "96");
    first.store.fault(Fault::Next(Box::new(Fault::Unread)));
    first.autosave_unanswered();
    let newer = first.edit(id, "12");
    first.autosave_unanswered();
    first.settle();
    let Bench {
        workspace, browser, ..
    } = &first.bench;
    assert!(
        first.store.losing(workspace, browser),
        "the newer edit is not kept"
    );
    first.autosave();
    let Bench {
        workspace, browser, ..
    } = &first.bench;
    assert!(!first.store.losing(workspace, browser), "kept once resent");
    first.close();

    let mut second = Session::open(&root);
    let id = second.view_slot("N1", at, program);
    assert!(second.bytes(id) == newer);
}

#[cfg(unix)]
#[test]
fn a_keep_that_keeps_failing_is_said_once_per_run_of_failures() {
    use std::os::unix::fs::PermissionsExt;

    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let mut session = Session::open(&root);
    let id = session.view_slot("N1", Location::from_user(1, 1), program);
    session.edit(id, "96");
    session.autosave();
    let kept = root.local().join("unsaved");
    let mode = |mode| fs::set_permissions(&kept, fs::Permissions::from_mode(mode));
    let failing = "could not be kept for later";
    mode(0o555).unwrap();
    session.edit(id, "12");
    for _ in 0..3 {
        session.autosave();
    }
    assert_eq!(session.said(failing), 1, "the first failure only");
    mode(0o755).unwrap();
    session.autosave();
    mode(0o555).unwrap();
    session.edit(id, "24");
    session.autosave();
    mode(0o755).unwrap();
    assert_eq!(session.said(failing), 2, "again after a keep succeeded");
}

/// A slot view's kept edit, over a slot that holds something else since, is shown over
/// the view, and drawbar asks which to keep.
#[test]
fn a_slot_views_unsaved_edit_over_a_slot_changed_since_asks_which_to_keep() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let at = Location::from_user(1, 1);
    let mut first = Session::open(&root);
    let id = first.view_slot("N1", at, program.clone());
    let edited = first.edit(id, "96");
    first.close();

    let mut second = Session::open(&root);
    let id = second.view_slot("N1", at, with_gain(&program, "12"));
    assert!(second.bytes(id) == edited, "the edit shows");
    let (title, answers) = second.bench.browser.asking().expect("a question is asked");
    assert_eq!(title, "“Grand” changed on the instrument");
    assert_eq!(
        answers,
        ["Keep my edits", "Keep both", "Use what the slot holds"]
    );
}

/// A slot view edited before the edit an earlier session kept of its slot is read
/// asks which to keep, and nothing kept is lost without being asked.
#[test]
fn a_slot_view_edited_before_its_kept_edit_is_read_asks_which_to_keep() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let at = Location::from_user(1, 1);
    let mut first = Session::open(&root);
    let id = first.view_slot("N1", at, program.clone());
    let earlier = first.edit(id, "96");
    first.close();

    let mut second = Session::open(&root);
    second.store.attached(Some("N1".to_string()));
    let origin = Origin::Device {
        class: ObjectClass::Program,
        at,
    };
    let Bench { workspace, log, .. } = &mut second.bench;
    let id = workspace.view("Grand".to_string(), origin, program.clone(), log);
    let mine = second.edit(id, "12");
    second.autosave();
    assert!(
        second.bytes(id) == mine,
        "nothing is put over the edit unasked"
    );
    let (title, answers) = second.bench.browser.asking().expect("a question is asked");
    assert_eq!(title, "“Grand” has unsaved edits from before");
    assert_eq!(
        answers,
        ["Keep these", "Keep both", "Use the earlier edits"]
    );
    let acts = second.bench.browser.answer("Use the earlier edits");
    second.bench.act(acts);
    assert!(second.bytes(id) == earlier, "the earlier edit");
    assert!(second.bench.workspace.get(id).unwrap().is_unsaved());
}

#[test]
fn keep_both_of_a_kept_slot_edit_files_the_earlier_edit_under_the_sound_name() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let at = Location::from_user(1, 1);
    let mut first = Session::open(&root);
    let id = first.view_slot("N1", at, program.clone());
    let earlier = first.edit(id, "96");
    first.close();

    let mut second = Session::open(&root);
    second.store.attached(Some("N1".to_string()));
    let origin = Origin::Device {
        class: ObjectClass::Program,
        at,
    };
    let Bench { workspace, log, .. } = &mut second.bench;
    let id = workspace.view("Grand".to_string(), origin, program.clone(), log);
    let named = crate::workspace::library_filename(workspace.get(id).unwrap());
    second.edit(id, "12");
    second.autosave();
    let acts = second.bench.browser.answer("Keep both");
    second.bench.act(acts);
    second.sync();
    assert!(named.starts_with("Grand."), "{named}");
    assert!(root.names("").contains(&named), "{:?}", root.names(""));
    assert!(
        root.read(&named) == earlier,
        "{named} holds the earlier edit"
    );
}

/// A slot view whose edit was sent, or let go of, leaves no edit for the next view.
#[test]
fn a_slot_view_sent_leaves_no_kept_edit() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let at = Location::from_user(1, 1);
    let mut first = Session::open(&root);
    let id = first.view_slot("N1", at, program.clone());
    let edited = first.edit(id, "96");
    first.autosave();
    first.bench.workspace.mark_saved(id);
    first.autosave();
    first.close();

    let mut second = Session::open(&root);
    let id = second.view_slot("N1", at, edited.clone());
    assert!(!second.bench.workspace.get(id).unwrap().is_unsaved());
    assert_eq!(second.said("has the unsaved edit it had"), 0);
}

/// Saving an edit lets its draft go: the next open finds the file as it was saved, and
/// nothing unsaved.
#[test]
fn a_saved_edit_leaves_no_draft() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    let id = first.create();
    first.sync();
    let edited = first.edit(id, "96");
    first.autosave();
    first.bench.workspace.mark_saved(id);
    first.sync();
    first.autosave();
    first.close();

    let second = Session::open(&root);
    let id = second.only();
    assert!(!second.bench.workspace.get(id).unwrap().is_unsaved());
    assert!(second.bytes(id) == edited);
    assert_eq!(second.said("has the unsaved edit it had"), 0);
}

/// An edit held of a sample instrument resting in its file comes back as that edit,
/// over the file, which is not read whole.
#[test]
fn an_edit_of_a_resting_sample_comes_back_as_an_edit() {
    let root = Temp::new();
    let (mut first, id, _) = resting_sample(&root);
    let sets = vec![("name".to_string(), "Vibes".to_string())];
    let edit = crate::rewrite::Edit::Sample(sets);
    first
        .bench
        .workspace
        .hold_edit(id, Some(edit.clone()), Cause::User);
    first.close();

    let (second, id, _) = resting_sample_again(&root);
    let workspace = &second.bench.workspace;
    assert!(workspace.get(id).unwrap().rests().is_some());
    assert_eq!(workspace.kept_edit(id).map(|(held, _)| held), Some(&edit));
}

/// An edit made of a sample instrument that rested in its file as the library opened, and
/// one made after that edit came back, are each the edit a crash leaves.
#[test]
fn an_edit_of_a_sample_found_at_open_is_kept_each_time_it_changes() {
    let root = Temp::new();
    let (mut first, id, _) = resting_sample(&root);
    let named = |name: &str| crate::rewrite::Edit::Sample(vec![("name".into(), name.into())]);
    let hold = |session: &mut Session, id, name| {
        let workspace = &mut session.bench.workspace;
        workspace.hold_edit(id, Some(named(name)), Cause::User);
        session.autosave();
        let crashed = Temp::new();
        copy_tree(&root.0, &crashed.0);
        copy_tree(&root.local(), &crashed.local());
        let (after, id, _) = resting_sample_again(&crashed);
        let kept = after.bench.workspace.kept_edit(id);
        assert_eq!(kept.map(|(edit, _)| edit), Some(&named(name)));
    };
    hold(&mut first, id, "Vibes");
    first.close();
    let (mut second, id, _) = resting_sample_again(&root);
    hold(&mut second, id, "Marimba");
}

/// An edit that came back at open and is reverted is let go of, though the library
/// closes before the edit was kept again.
#[test]
fn an_edit_that_came_back_and_is_reverted_does_not_come_back_again() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    let id = first.create();
    first.sync();
    let filed = first.bytes(id);
    first.edit(id, "96");
    first.close();

    let mut second = Session::open(&root);
    let id = second.only();
    assert!(second.unsaved(id), "the edit came back");
    second.revert(id);
    second.close();

    let third = Session::open(&root);
    let id = third.only();
    assert!(!third.unsaved(id));
    assert!(third.bytes(id) == filed);
}

/// An unsaved edit of a take's marks comes back as the take, over the file read again,
/// which still holds what it held.
#[test]
fn an_edit_of_a_takes_marks_comes_back_as_the_take() {
    use crate::document::wav::Take;
    use drawbar_format::wav;
    let root = Temp::new();
    let marks = wav::Marks {
        regions: vec![wav::Region {
            start: 1_000,
            frames: 8_000,
            label: "060-b0-v22".into(),
        }],
        loops: Vec::new(),
    };
    let file = wav::with_marks(&crate::testing::wav_bytes(), &marks).unwrap();
    fs::write(root.at("take.wav"), &file).unwrap();
    let mut first = Session::open(&root);
    let id = first.named("take.wav");
    let mut take = Take::of(&file).unwrap();
    take.marks.regions[0].label = "060-b0-v90".into();
    first
        .bench
        .workspace
        .hold_take(id, take.clone(), Cause::User);
    first.close();

    let second = Session::open(&root);
    let id = second.named("take.wav");
    let workspace = &second.bench.workspace;
    assert!(workspace.get(id).unwrap().is_unsaved());
    assert_eq!(workspace.take(id).map(|(held, _)| held), Some(&take));
    assert!(second.bytes(id) == file, "the file, the take apart from it");
    assert!(root.read("take.wav") == file, "the file is not written");
}

/// A take of one hit, `region` frames long, and a kind and marks a Detect might write
/// over it, as the format's own writers write them.
fn takes_written(region: u32) -> (Vec<u8>, crate::document::wav::Take, Vec<u8>) {
    use drawbar_format::wav;
    let one = |label: &str| wav::Marks {
        regions: vec![wav::Region {
            start: 1_000,
            frames: region,
            label: label.into(),
        }],
        loops: Vec::new(),
    };
    let file = wav::with_marks(&crate::testing::wav_bytes(), &one("060-b0-v22")).unwrap();
    let settings = wav::Settings {
        kind: Some("wurlitzer".into()),
        ..wav::Settings::default()
    };
    let marks = one("060-b0-v90");
    let written = wav::with_marks(&wav::with_settings(&file, &settings).unwrap(), &marks);
    let take = crate::document::wav::Take::new(marks, settings);
    (file, take, written.unwrap())
}

impl Session {
    /// Write `takes` over their WAVs as a session does, wait for the change, and
    /// return how the write ended.
    fn write_takes(&mut self, takes: Vec<(u64, crate::document::wav::Take)>) -> super::Outcome {
        let Bench { workspace, log, .. } = &mut self.bench;
        let ticket = self.store.write_takes(takes, None, workspace, log);
        self.settle();
        let mut written = self.store.take_written();
        assert_eq!(written.len(), 1, "one answer for the write");
        let written = written.remove(0);
        assert_eq!(written.ticket, ticket);
        written.outcome
    }
}

/// The reasons a write of takes was refused, by WAV.
fn refused(outcome: super::Outcome) -> Vec<(u64, super::Why)> {
    let super::Outcome::Refused(refused) = outcome else {
        panic!("{outcome:?} was not refused");
    };
    refused
        .into_iter()
        .map(|refusal| (refusal.id, refusal.why))
        .collect()
}

/// Takes written over many WAVs land in their files as one change, their audio read by
/// range and not held, and one Undo puts every file back.
#[test]
fn takes_written_over_wavs_are_one_change_one_undo_takes_back() {
    let root = Temp::new();
    let (a, take_a, written_a) = takes_written(8_000);
    let (b, take_b, written_b) = takes_written(9_000);
    fs::write(root.at("a.wav"), &a).unwrap();
    fs::write(root.at("b.wav"), &b).unwrap();
    let mut session = Session::listed(&root);
    let ids = ["a.wav", "b.wav"].map(|name| session.named(name));
    let outcome = session.write_takes(vec![(ids[0], take_a), (ids[1], take_b)]);
    assert_eq!(outcome, super::Outcome::Landed(ids.to_vec()));
    assert!(root.read("a.wav") == written_a && root.read("b.wav") == written_b);
    assert_eq!(session.bench.workspace.held_whole(), 0, "no audio is held");
    assert_eq!(session.undo_label().as_deref(), Some("Undo Save 2 files"));

    session.undo();
    session.settle();
    assert!(
        root.read("a.wav") == a && root.read("b.wav") == b,
        "both put back"
    );
}

/// Takes written over WAVs one of which was replaced on disk, at another length, since
/// drawbar last looked write nothing: every file keeps what it held, the one changed is
/// named, and there is nothing to undo.
#[test]
fn takes_written_over_a_wav_changed_on_disk_write_nothing() {
    let root = Temp::new();
    let (file, take, _) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    fs::write(root.at("b.wav"), &file).unwrap();
    let mut session = Session::listed(&root);
    let [a, b] = ["a.wav", "b.wav"].map(|name| session.named(name));
    let (theirs, ..) = takes_written(20_000);
    let mut grown = [theirs, b"JUNK\x02\0\0\0ab".to_vec()].concat();
    let riff = (grown.len() - 8) as u32;
    grown[4..8].copy_from_slice(&riff.to_le_bytes());
    fs::write(root.at("a.wav"), &grown).unwrap();
    let outcome = session.write_takes(vec![(a, take.clone()), (b, take)]);
    let refused = refused(outcome);
    assert!(
        matches!(&refused[..], [(id, super::Why::Failed(why))] if *id == a && why.contains("has changed")),
        "{refused:?}"
    );
    assert!(root.read("a.wav") == grown, "theirs stays");
    assert!(root.read("b.wav") == file, "nothing else is written");
    assert_eq!(session.undo_label(), None, "nothing to undo");
    assert_eq!(session.said("Not written: “a.wav”"), 1);
}

/// Takes that include a WAV holding an unsaved edit, and one drawbar holds no asset
/// for, write nothing, and those are named with why.
#[test]
fn takes_with_one_over_a_wav_with_an_unsaved_edit_write_nothing() {
    let root = Temp::new();
    let (file, take, _) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    fs::write(root.at("b.wav"), &file).unwrap();
    let mut session = Session::open(&root);
    let [a, b] = ["a.wav", "b.wav"].map(|name| session.named(name));
    let mut mine = take.clone();
    mine.settings.kind = Some("grand".into());
    session.bench.workspace.hold_take(a, mine, Cause::User);
    let gone = a + b + 1;
    let outcome = session.write_takes(vec![(a, take.clone()), (b, take.clone()), (gone, take)]);
    assert_eq!(
        refused(outcome),
        [(a, super::Why::Unsaved), (gone, super::Why::Gone)]
    );
    assert!(root.read("a.wav") == file && root.read("b.wav") == file);
    assert_eq!(session.undo_label(), None);
    assert_eq!(
        session.said("Not written: “a.wav”: it has unsaved edits"),
        1
    );
}

/// Takes over a WAV whose save is asked and not yet written are refused, and the save
/// lands whole: no take goes over the file under it.
#[test]
fn takes_over_a_wav_whose_save_is_on_its_way_are_refused() {
    let root = Temp::new();
    let (file, take, _) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    let mut session = Session::open(&root);
    let a = session.named("a.wav");
    let mut mine = take.clone();
    mine.settings.kind = Some("grand".into());
    session
        .bench
        .workspace
        .hold_take(a, mine.clone(), Cause::User);
    session.bench.workspace.mark_saved(a);
    assert_eq!(
        refused(session.write_takes(vec![(a, take)])),
        [(a, super::Why::Saving)]
    );
    session.sync();
    assert!(
        root.read("a.wav") == mine.lay(&file).unwrap(),
        "the save, whole"
    );
}

/// A WAV edited while its take is written is read again as a file changed outside,
/// and the edit stays, unsaved over what was written.
#[test]
fn a_wav_edited_while_its_take_is_written_follows_its_file_as_changed_outside() {
    let root = Temp::new();
    let (file, take, written) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    let mut session = Session::open(&root);
    let a = session.named("a.wav");
    let Bench { workspace, log, .. } = &mut session.bench;
    session
        .store
        .write_takes(vec![(a, take)], None, workspace, log);
    let mut mine = crate::document::wav::Take::of(&file).unwrap();
    mine.settings.clean = Some(false);
    session.bench.workspace.hold_take(a, mine, Cause::User);
    session.settle();
    while session.store.rechecking() {
        assert!(session.next(), "the read again answered");
    }
    let written_once = session.store.take_written();
    assert_eq!(written_once[0].outcome, super::Outcome::Landed(vec![a]));
    assert!(root.read("a.wav") == written);
    let entity = session.bench.workspace.get(a).unwrap();
    assert!(entity.is_unsaved(), "the edit stays");
    assert!(
        *entity.saved.bytes() == written,
        "saved as what was written"
    );
}

/// Takes whose change's answer is lost are answered once, as not known to be written,
/// and their files are read again.
#[test]
fn takes_whose_answer_is_lost_are_answered_once_as_not_known() {
    let root = Temp::new();
    let (file, take, _) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    fs::write(root.at("b.wav"), &file).unwrap();
    let mut session = Session::listed(&root);
    let [a, b] = ["a.wav", "b.wav"].map(|name| session.named(name));
    session.store.fault(Fault::Unread);
    let outcome = session.write_takes(vec![(a, take.clone()), (b, take)]);
    assert_eq!(outcome, super::Outcome::Unknown(vec![a, b]));
    session.settle();
    assert_eq!(session.store.take_written(), [], "answered once");
    assert_eq!(session.said("2 WAVs may not have been written."), 1);
}

/// Takes waiting on a library whose thread stops are answered as not known to be
/// written.
#[test]
fn takes_waiting_on_a_library_that_stops_are_answered_as_not_known() {
    let root = Temp::new();
    let (file, take, _) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    let mut session = Session::listed(&root);
    let a = session.named("a.wav");
    session.store.fault(Fault::Trap);
    let Bench { workspace, log, .. } = &mut session.bench;
    let ticket = session
        .store
        .write_takes(vec![(a, take)], None, workspace, log);
    for _ in 0..1000 {
        if session.store.stopped().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(session.store.stopped().is_some(), "the thread stopped");
    session.poll();
    let written = session.store.take_written();
    let unknown = super::Outcome::Unknown(vec![a]);
    assert!(
        matches!(&written[..], [one] if one.ticket == ticket && one.outcome == unknown),
        "{written:?}"
    );
    session.poll();
    assert_eq!(session.store.take_written(), [], "answered once");
}

/// Takes whose change fails partway, its files put in place only in part, are answered
/// as not known to be written, and the next write finishes the change.
#[test]
fn takes_whose_change_stops_partway_are_answered_as_not_known() {
    let root = Temp::new();
    let (file, take, written) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    fs::write(root.at("b.wav"), &file).unwrap();
    let mut session = Session::listed(&root);
    let [a, b] = ["a.wav", "b.wav"].map(|name| session.named(name));
    session.store.fault(Fault::Refuse(|io| puts(io, "b.wav")));
    let outcome = session.write_takes(vec![(a, take.clone()), (b, take)]);
    assert_eq!(outcome, super::Outcome::Unknown(vec![a, b]));
    session.make_tag("Sunday");
    session.settle();
    assert!(root.read("a.wav") == written && root.read("b.wav") == written);
}

/// Writes of takes in two libraries one after the other are told apart by their
/// tickets, and an answer given as a library is let go is handed over.
#[test]
fn a_write_of_takes_answered_as_its_library_goes_is_handed_over() {
    let root = Temp::new();
    let (file, take, _) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    let mut first = Session::listed(&root);
    let a = first.named("a.wav");
    first.store.fault(Fault::Stall);
    let Bench { workspace, log, .. } = &mut first.bench;
    let ticket = first
        .store
        .write_takes(vec![(a, take.clone())], None, workspace, log);
    first.store.patience(std::time::Duration::ZERO);
    let Session {
        store,
        mut timeline,
        mut bench,
    } = first;
    let Bench {
        workspace,
        browser,
        queue,
        log,
        ..
    } = &mut bench;
    let handed = store.hand_over(workspace, browser, queue, &mut timeline, log);
    let unknown = super::Outcome::Unknown(vec![a]);
    assert!(
        matches!(&handed[..], [one] if one.ticket == ticket && one.outcome == unknown),
        "{handed:?}"
    );

    let mut second = Session::listed(&root);
    let a = second.named("a.wav");
    let Bench { workspace, log, .. } = &mut second.bench;
    let next = second
        .store
        .write_takes(vec![(a, take)], None, workspace, log);
    assert_ne!(next, ticket, "a new library's ticket is another");
}

/// A WAV edited and saved while its take is written, that save waiting behind the
/// write, is read again when the write lands, before its save goes: the file keeps the
/// take, and the edit stays, unsaved over it, to be kept or let go.
#[test]
fn a_wav_saved_while_its_take_is_written_keeps_the_take_and_the_edit() {
    let root = Temp::new();
    let (file, take, written) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    let mut session = Session::open(&root);
    let a = session.named("a.wav");
    let Bench { workspace, log, .. } = &mut session.bench;
    session
        .store
        .write_takes(vec![(a, take)], None, workspace, log);
    let mut mine = crate::document::wav::Take::of(&file).unwrap();
    mine.settings.clean = Some(false);
    session.bench.workspace.hold_take(a, mine, Cause::User);
    session.bench.workspace.mark_saved(a);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);
    while !session.store.rechecking() {
        assert!(session.next(), "the write answered");
    }
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);
    while session.store.rechecking() {
        assert!(session.next(), "the read again answered");
    }
    session.sync();
    assert!(root.read("a.wav") == written, "the take is kept");
    let entity = session.bench.workspace.get(a).unwrap();
    assert!(entity.is_unsaved(), "the edit stays");
    assert!(*entity.saved.bytes() == written);
}

/// A save held behind the read again that follows a write of takes is not lost at a
/// quit: the quit waits for the read, and the edit survives it.
#[test]
fn a_save_held_behind_a_read_again_survives_a_quit() {
    let root = Temp::new();
    let (file, take, written) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    let mut session = Session::open(&root);
    let a = session.named("a.wav");
    let Bench { workspace, log, .. } = &mut session.bench;
    session
        .store
        .write_takes(vec![(a, take)], None, workspace, log);
    let mut mine = crate::document::wav::Take::of(&file).unwrap();
    mine.settings.clean = Some(false);
    session
        .bench
        .workspace
        .hold_take(a, mine.clone(), Cause::User);
    session.bench.workspace.mark_saved(a);
    while !session.store.rechecking() {
        assert!(session.next(), "the write answered");
    }
    session.close();

    let again = Session::open(&root);
    let a = again.named("a.wav");
    let entity = again.bench.workspace.get(a).unwrap();
    let held = (again.bench.workspace.take(a)).map(|(take, _)| take.clone());
    let saved = root.read("a.wav") == mine.lay(&written).unwrap();
    let ours = crate::document::wav::Take::of(&entity.bytes).ok();
    let ours = held
        .or(ours)
        .is_some_and(|ours| ours.settings == mine.settings);
    let kept = entity.is_unsaved() && ours;
    assert!(saved || kept, "the edit is saved or kept");
}

/// A WAV a take was written over is let go of for room again, once read.
#[test]
fn a_wav_a_take_was_written_over_is_let_go_of_for_room() {
    let root = Temp::new();
    let (file, take, written) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    fs::write(root.at("b.wav"), &file).unwrap();
    let len = written.len() as u64;
    let mut session = Session::within(&root, len + len / 2);
    let [a, b] = ["a.wav", "b.wav"].map(|name| session.named(name));
    assert_eq!(
        session.write_takes(vec![(a, take)]),
        super::Outcome::Landed(vec![a])
    );
    session.bench.workspace.hurry(a);
    session.answer_reads();
    assert!(session.bench.workspace.get(a).unwrap().bytes == written);
    for _ in 0..2 {
        session.bench.workspace.poll(&mut session.bench.log);
    }
    session.bench.workspace.hurry(b);
    session.answer_reads();
    let workspace = &session.bench.workspace;
    assert!(!workspace.get(b).unwrap().unread(), "b is read");
    assert!(workspace.get(a).unwrap().unread(), "a is let go of for it");
}

/// A clean WAV held open whose write of takes is not known to have landed is read
/// again and takes what its file holds, with nothing unsaved.
#[test]
fn a_clean_wav_whose_take_may_have_been_written_takes_its_file() {
    let root = Temp::new();
    let (file, take, written) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    let mut session = Session::open(&root);
    let a = session.named("a.wav");
    session.store.fault(Fault::Unread);
    let outcome = session.write_takes(vec![(a, take)]);
    assert_eq!(outcome, super::Outcome::Unknown(vec![a]));
    session.settle();
    while session.store.rechecking() {
        assert!(session.next(), "the read again answered");
    }
    let entity = session.bench.workspace.get(a).unwrap();
    assert!(!entity.is_unsaved(), "nothing unsaved");
    assert!(
        entity.unread() || entity.bytes == written,
        "the file as written"
    );
}

/// A library that may not be written writes no take, and says so, whatever is asked.
#[test]
fn a_read_only_library_writes_no_take() {
    let (root, _) = newer_drawbar_wrote();
    let (file, take, _) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    let mut session = Session::open(&root);
    assert!(session.store.read_only().is_some());
    let a = session.named("a.wav");
    assert_eq!(
        refused(session.write_takes(vec![(a, take)])),
        [(a, super::Why::ReadOnly)]
    );
    assert!(root.read("a.wav") == file);
    assert_eq!(refused(session.write_takes(Vec::new())), []);
    assert_eq!(
        session.said("Not written: ."),
        0,
        "nothing named, nothing said"
    );
}

/// A WAV whose unsaved edit is kept from before, and not yet put back, and one whose
/// move is asked, are refused.
#[test]
fn takes_over_a_wav_with_a_kept_edit_or_a_move_asked_are_refused() {
    let root = Temp::new();
    let (file, take, _) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    fs::write(root.at("b.wav"), &file).unwrap();
    let mut first = Session::open(&root);
    let a = first.named("a.wav");
    let mut mine = take.clone();
    mine.settings.kind = Some("grand".into());
    first.bench.workspace.hold_take(a, mine, Cause::User);
    first.close();

    let mut second = Session::listed(&root);
    let [a, b] = ["a.wav", "b.wav"].map(|name| second.named(name));
    let path = LibPath::parse("c.wav").unwrap();
    second.bench.workspace.place(b, path);
    let outcome = second.write_takes(vec![(a, take.clone()), (b, take)]);
    assert_eq!(
        refused(outcome),
        [(a, super::Why::Unsaved), (b, super::Why::Saving)]
    );
    assert!(root.read("a.wav") == file);
}

/// A WAV whose take changes nothing, in a write refused for another, is told it was not
/// written, and stays as it is held.
#[test]
fn an_unchanged_wav_in_a_refused_write_is_not_told_it_was_written() {
    let root = Temp::new();
    let (file, take, _) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    fs::write(root.at("b.wav"), &file).unwrap();
    let mut session = Session::open(&root);
    let [a, b] = ["a.wav", "b.wav"].map(|name| session.named(name));
    let (theirs, ..) = takes_written(20_000);
    let mut grown = [theirs, b"JUNK\x02\0\0\0ab".to_vec()].concat();
    let riff = (grown.len() - 8) as u32;
    grown[4..8].copy_from_slice(&riff.to_le_bytes());
    fs::write(root.at("b.wav"), &grown).unwrap();
    let same = crate::document::wav::Take::of(&file).unwrap();
    let outcome = session.write_takes(vec![(a, same), (b, take)]);
    assert_eq!(refused(outcome).len(), 1);
    assert!(!session.store.rechecking(), "nothing is read again");
    let entity = session.bench.workspace.get(a).unwrap();
    assert!(!entity.unread() && entity.bytes == file);
}

/// A WAV only listed, never read, is known to hold what it was listed as, so a take may
/// be written over it.
#[test]
fn a_wav_only_listed_may_have_a_take_written_over_it() {
    let root = Temp::new();
    let (file, ..) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    let session = Session::listed(&root);
    let a = session.named("a.wav");
    let workspace = &session.bench.workspace;
    assert!(workspace.get(a).unwrap().unread());
    let saved = workspace.get(a).unwrap().saved.stamp();
    assert_eq!(session.store.writable_at(a, workspace), (Some(saved), true));
}

impl Session {
    /// Write `take` over `id` where something else is under way over its file, and check
    /// that nothing is written: the write is refused and the file holds what it held.
    fn refuses_take(&mut self, root: &Temp, name: &str, take: crate::document::wav::Take) {
        let id = self.named(name);
        let held = fs::read(root.at(name)).ok();
        let Bench { workspace, log, .. } = &mut self.bench;
        let ticket = self
            .store
            .write_takes(vec![(id, take)], None, workspace, log);
        let written = self.store.take_written();
        let refused = matches!(
            &written[..],
            [one] if one.ticket == ticket && matches!(one.outcome, super::Outcome::Refused(_))
        );
        assert!(refused, "{written:?}");
        assert!(fs::read(root.at(name)).ok() == held, "{name} is as it was");
    }
}

#[test]
fn a_take_is_not_written_over_a_wav_a_copy_arrives_over() {
    let root = Temp::new();
    let (file, take, _) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    fs::write(root.at("b.wav"), &file).unwrap();
    let mut session = Session::listed(&root);
    let [a, b] = ["a.wav", "b.wav"].map(|name| session.named(name));
    let len = file.len() as u64;
    session
        .bench
        .workspace
        .arrive_over(a, super::CopyOf::Asset(b), len);
    session.refuses_take(&root, "a.wav", take);
}

#[test]
fn a_take_is_not_written_over_a_wav_another_is_moved_over() {
    let root = Temp::new();
    let (file, take, _) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    let sample = crate::testing::zoned_sample(drawbar_format::formats::nsmp::codec::Layout::V2, 92);
    fs::write(root.at("Zoned.nsmp"), &sample).unwrap();
    let mut session = Session::listed(&root);
    session.ask_all();
    let [a, zoned] = ["a.wav", "Zoned.nsmp"].map(|name| session.named(name));
    assert!(session.bench.workspace.move_over(a, zoned));
    session.refuses_take(&root, "a.wav", take);
}

#[test]
fn a_take_is_not_written_over_a_wav_saved_over_another() {
    let root = Temp::new();
    let (file, take, _) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    fs::write(root.at("b.wav"), &file).unwrap();
    let mut session = Session::open(&root);
    let [a, b] = ["a.wav", "b.wav"].map(|name| session.named(name));
    let mut over = file.clone();
    over.extend_from_slice(b"junk");
    let riff = (over.len() - 8) as u32;
    over[4..8].copy_from_slice(&riff.to_le_bytes());
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.save_over(b, over, Some(a), log);
    session.refuses_take(&root, "a.wav", take);
}

#[test]
fn a_take_is_not_written_over_a_wav_whose_save_waits_to_finish() {
    let root = Temp::new();
    let (file, take, _) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    let mut session = Session::open(&root);
    let a = session.named("a.wav");
    session.store.fault(Fault::Refuse(|io| puts(io, "a.wav")));
    let mut mine = take.clone();
    mine.settings.kind = Some("grand".into());
    session.bench.workspace.hold_take(a, mine, Cause::User);
    session.bench.workspace.mark_saved(a);
    session.sync();
    session.refuses_take(&root, "a.wav", take);
}

#[test]
fn a_take_is_not_written_over_a_wav_being_read_again() {
    let root = Temp::new();
    let (file, take, _) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    let mut session = Session::open(&root);
    let (theirs, ..) = takes_written(9_000);
    write_later(&root, "a.wav", &theirs);
    session.store.rescan();
    while !session.store.rechecking() {
        assert!(session.next(), "the rescan answered");
    }
    session.refuses_take(&root, "a.wav", take);
}

#[test]
fn a_take_is_not_written_over_a_wav_whose_saves_undo_waits() {
    let root = Temp::new();
    let (file, take, _) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    let mut session = Session::open(&root);
    let a = session.named("a.wav");
    let mut mine = take.clone();
    mine.settings.kind = Some("grand".into());
    session.bench.workspace.hold_take(a, mine, Cause::User);
    session.bench.workspace.mark_saved(a);
    session.sync();
    assert_eq!(session.undo_label().as_deref(), Some("Undo Save “a.wav”"));
    session.press(false);
    session.refuses_take(&root, "a.wav", take);
}

/// A write that names a WAV twice is refused, and nothing is written.
#[test]
fn takes_naming_a_wav_twice_write_nothing() {
    let root = Temp::new();
    let (file, take, _) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    let mut session = Session::listed(&root);
    let a = session.named("a.wav");
    let outcome = session.write_takes(vec![(a, take.clone()), (a, take)]);
    assert_eq!(refused(outcome), [(a, super::Why::Twice)]);
    assert!(root.read("a.wav") == file);
}

/// A take a WAV already marks and states is not written: nothing is staged or kept for
/// Undo, and the write lands.
#[test]
fn a_take_a_wav_already_holds_is_not_written() {
    let root = Temp::new();
    let (file, ..) = takes_written(8_000);
    fs::write(root.at("a.wav"), &file).unwrap();
    let mut session = Session::listed(&root);
    let a = session.named("a.wav");
    let before = fs::metadata(root.at("a.wav")).unwrap().modified().unwrap();
    let same = crate::document::wav::Take::of(&file).unwrap();
    assert_eq!(
        session.write_takes(vec![(a, same)]),
        super::Outcome::Landed(vec![a])
    );
    let after = fs::metadata(root.at("a.wav")).unwrap().modified().unwrap();
    assert_eq!(after, before, "the file is not written");
    assert!(root.read("a.wav") == file);
    assert_eq!(session.undo_label(), None, "nothing to undo");
}

/// A WAV of one note, unmarked, stating it is a member of a session of one note per WAV
/// as Create writes one, and a line no version knows yet.
fn session_member(note: u8) -> Vec<u8> {
    use drawbar_format::wav;
    let settings = wav::Settings {
        shape: Some(drawbar_format::take::folder::SetShape::PerNote),
        floor: Some(drawbar_format::take::detect::Floor::OneNote),
        others: vec!["later=1".to_string()],
        ..wav::Settings::default()
    };
    let bytes = crate::newpiano::tests::take(&[(note, -6.0)]);
    wav::with_settings(&bytes, &settings).unwrap()
}

/// Detect run over every WAV of `ids`, each unmarked, and the takes it makes, of what
/// `sessions` knows the WAVs state.
fn session_detected(
    session: &Session,
    ids: &[u64],
    sessions: &crate::sessions::Sessions,
) -> Vec<(u64, crate::document::wav::Take)> {
    use crate::detecting::{Detecting, Polled, Wav};
    let workspace = &session.bench.workspace;
    let wavs = (ids.iter())
        .map(|id| {
            let entity = workspace.get(*id).unwrap();
            Wav {
                id: *id,
                name: entity.name.clone(),
                stamp: entity.bytes_stamp,
                size: entity.size(),
                marked: false,
                held: Vec::new(),
                released: Vec::new(),
            }
        })
        .collect();
    let shape = drawbar_format::take::folder::SetShape::PerNote.into();
    let mut detecting = Detecting::start(wavs, shape, drawbar_format::take::plan::MIN_SNR_DB);
    let ctx = eframe::egui::Context::default();
    let found = loop {
        match detecting.poll(&ctx, |wav| crate::sessions::read_held(workspace, wav)) {
            Polled::Done(found) => break found.unwrap(),
            Polled::Running(_) => std::thread::sleep(std::time::Duration::from_millis(1)),
        }
    };
    crate::sessions::detected_takes(detecting.wavs(), &found, None, workspace, sessions)
        .unwrap()
        .expect("every WAV is read")
}

/// A session's Detect writes what it finds into every WAV's file as one change, which
/// the history names Detect, and one Undo puts every file back.
#[test]
fn a_session_detect_writes_its_wavs_and_one_undo_takes_it_back() {
    let root = Temp::new();
    let names = ["Ivy_C3.wav", "Ivy_D3.wav", "Ivy_E3.wav"];
    let files = [48, 50, 52].map(session_member);
    for (name, file) in names.iter().zip(&files) {
        fs::write(root.at(name), file).unwrap();
    }
    let mut session = Session::open(&root);
    let ids = names.map(|name| session.named(name));
    let takes = session_detected(&session, &ids, &crate::sessions::Sessions::default());
    assert_eq!(takes.len(), 3, "a take for every WAV");
    let Bench { workspace, log, .. } = &mut session.bench;
    session
        .store
        .write_takes(takes, Some("Detect"), workspace, log);
    session.settle();
    let outcome = session.store.take_written().remove(0).outcome;
    assert_eq!(outcome, super::Outcome::Landed(ids.to_vec()));
    for (name, note) in names.iter().zip(["048", "050", "052"]) {
        let written = root.read(name);
        let marks = drawbar_format::wav::read_marks(&written).unwrap();
        let labels: Vec<&str> = marks.regions.iter().map(|r| r.label.as_str()).collect();
        assert!(
            !labels.is_empty() && labels.iter().all(|label| label.starts_with(note)),
            "{name} marks its note: {labels:?}"
        );
        let settings = drawbar_format::wav::read_settings(&written).unwrap();
        assert_eq!(
            settings.shape,
            Some(drawbar_format::take::folder::SetShape::PerNote),
            "{name} keeps its shape"
        );
    }
    assert!(ids
        .iter()
        .all(|id| !session.bench.workspace.get(*id).unwrap().is_unsaved()));
    assert_eq!(session.undo_label().as_deref(), Some("Undo Detect"));

    session.undo();
    session.settle();
    for (name, file) in names.iter().zip(&files) {
        assert!(root.read(name) == *file, "{name} is put back");
    }
}

/// A session's Detect, of WAVs the library skimmed as it opened, keeps every setting
/// it does not change: the one-note floor, and lines it does not know.
#[test]
fn a_session_detect_keeps_the_settings_it_does_not_change() {
    use drawbar_format::wav;
    let root = Temp::new();
    fs::create_dir_all(root.at("Ivy")).unwrap();
    let files = [48, 50].map(session_member);
    for (name, file) in ["Ivy/C3.wav", "Ivy/D3.wav"].iter().zip(&files) {
        fs::write(root.at(name), file).unwrap();
    }
    let mut session = Session::listed(&root);
    let ivy = (session.bench.browser.folders)
        .id_of(&LibPath::parse("Ivy").unwrap())
        .unwrap();
    for _ in 0..100 {
        let Bench {
            workspace, browser, ..
        } = &mut session.bench;
        browser.sessions.refresh(&browser.folders, workspace);
        if browser.sessions.holds(ivy) {
            break;
        }
        session.poll();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert!(session.bench.browser.sessions.holds(ivy), "skimmed");
    session.ask_all();
    let ids = ["C3.wav", "D3.wav"].map(|name| session.named(name));
    let takes = session_detected(&session, &ids, &session.bench.browser.sessions);
    assert_eq!(takes.len(), 2);
    let outcome = session.write_takes(takes);
    assert_eq!(outcome, super::Outcome::Landed(ids.to_vec()));
    for name in ["Ivy/C3.wav", "Ivy/D3.wav"] {
        let written = root.read(name);
        assert!(
            !wav::read_marks(&written).unwrap().regions.is_empty(),
            "{name} is marked"
        );
        let settings = wav::read_settings(&written).unwrap();
        assert_eq!(
            (settings.floor, settings.others),
            (
                Some(drawbar_format::take::detect::Floor::OneNote),
                vec!["later=1".to_string()]
            ),
            "{name}"
        );
    }
}

/// A session's Detect over a member holding unsaved hand edits writes nothing, keeps
/// the edits, and names the member.
#[test]
fn a_session_detect_over_a_member_with_hand_edits_writes_nothing_and_names_it() {
    let root = Temp::new();
    let names = ["Ivy_C3.wav", "Ivy_D3.wav"];
    let files = [48, 50].map(session_member);
    for (name, file) in names.iter().zip(&files) {
        fs::write(root.at(name), file).unwrap();
    }
    let mut session = Session::open(&root);
    let ids = names.map(|name| session.named(name));
    let mut mine = crate::document::wav::Take::of(&files[0]).unwrap();
    mine.settings.kind = Some("grand".into());
    (session.bench.workspace).hold_take(ids[0], mine.clone(), Cause::User);
    let takes = session_detected(&session, &ids, &crate::sessions::Sessions::default());
    let outcome = session.write_takes(takes);
    assert_eq!(refused(outcome), [(ids[0], super::Why::Unsaved)]);
    for (name, file) in names.iter().zip(&files) {
        assert!(root.read(name) == *file, "{name} is left");
    }
    let workspace = &session.bench.workspace;
    assert_eq!(workspace.take(ids[0]).map(|(held, _)| held), Some(&mine));
    assert_eq!(session.undo_label(), None, "no change to undo");
}

/// The library `resting_sample` made, opened again.
fn resting_sample_again(root: &Temp) -> (Session, u64, ()) {
    let mut session = Session::listed(root);
    session.ask_all();
    let id = session.only();
    (session, id, ())
}

/// A library past ten thousand entries is listed whole, however deep its files are, and
/// a file drawbar holds keeps its tags wherever it is. A folder whose name starts with a
/// dot is not listed at all.
#[test]
fn a_large_tree_is_listed_whole() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    for dir in ["a", "b", "c", "c/d", ".git"] {
        fs::create_dir(root.at(dir)).unwrap();
    }
    fs::write(root.at("top.ne5p"), &program).unwrap();
    fs::write(root.at("c/d/kept.ne5p"), with_gain(&program, "12")).unwrap();
    fs::write(root.at(".git/hidden.ne5p"), &program).unwrap();
    let mut first = Session::listed(&root);
    let kept = first.named("kept.ne5p");
    first.tag(&[kept], "Sunday");
    first.close();

    const PAST: usize = 10_001;
    for n in 0..PAST {
        fs::write(root.at(&format!("a/{n:05}.jpg")), b"").unwrap();
    }
    fs::write(root.at("b/deep.ne5p"), &program).unwrap();
    let session = Session::listed(&root);
    let folders = &session.bench.browser.folders;
    assert!(folders.unwalked.is_empty(), "{:?}", folders.unwalked);
    assert_eq!(folders.others.len(), PAST);
    let mut names: Vec<&str> = session
        .bench
        .workspace
        .listed()
        .map(|entity| entity.name.as_str())
        .collect();
    names.sort();
    assert_eq!(names, ["deep.ne5p", "kept.ne5p", "top.ne5p"]);
    assert_eq!(tagged(&session), [wears("kept.ne5p", &["Sunday"])]);
    let dirs: Vec<&str> = folders.all().iter().map(|dir| dir.path.as_str()).collect();
    assert_eq!(dirs, ["a", "b", "c", "c/d"]);
}

/// Many folders drawbar may not read are reported in one line that names the first few
/// and counts the rest.
#[cfg(unix)]
#[test]
fn many_folders_that_cannot_be_read_are_named_a_few_at_a_time() {
    use std::os::unix::fs::PermissionsExt;

    let root = Temp::new();
    let locked = ["A", "B", "C", "D", "E"];
    let mode = |mode| {
        for dir in locked {
            fs::set_permissions(root.at(dir), fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    for dir in locked {
        fs::create_dir(root.at(dir)).unwrap();
    }
    mode(0o000);
    let session = Session::listed(&root);
    mode(0o755);
    assert_eq!(
        session.said("drawbar could not read “A”, “B”, “C” and 2 more, so"),
        1
    );
}

/// A folder drawbar may not read is reported and left out, and the rest of the library
/// opens; once it can be read, a rescan lists what is in it.
#[cfg(unix)]
#[test]
fn a_folder_that_cannot_be_read_is_reported_and_the_rest_opens() {
    use std::os::unix::fs::PermissionsExt;

    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::create_dir(root.at("Locked")).unwrap();
    fs::write(root.at("Locked/inside.ne5p"), &program).unwrap();
    fs::write(root.at("outside.ne5p"), &program).unwrap();
    let mode = |mode| {
        let locked = fs::Permissions::from_mode(mode);
        fs::set_permissions(root.at("Locked"), locked).unwrap();
    };
    mode(0o000);
    let mut session = Session::listed(&root);
    mode(0o755);
    let names = |session: &Session| {
        let listed = session.bench.workspace.listed();
        let mut names: Vec<String> = listed.map(|entity| entity.name.clone()).collect();
        names.sort();
        names
    };
    assert_eq!(names(&session), ["outside.ne5p"]);
    let unwalked: Vec<&str> = session
        .bench
        .browser
        .folders
        .unwalked
        .iter()
        .map(LibPath::as_str)
        .collect();
    assert_eq!(unwalked, ["Locked"]);
    assert_eq!(session.said("drawbar could not read “Locked”"), 1);

    session.refocus();
    assert_eq!(names(&session), ["inside.ne5p", "outside.ne5p"]);
    assert!(session.bench.browser.folders.unwalked.is_empty());
}

/// A folder or file made elsewhere whose name ends in a dot or a space is refused by name
/// on Windows, which drops that end and would open another entry.
#[cfg(windows)]
#[test]
fn a_name_windows_drops_the_end_of_is_refused_by_name() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let exact = |name: &str| std::path::PathBuf::from(format!(r"\\?\{}\{name}", root.0.display()));
    for dir in ["dotdir.", "spacedir "] {
        fs::create_dir(exact(dir)).unwrap();
        fs::write(exact(&format!(r"{dir}\inside.ne5p")), &program).unwrap();
    }
    for file in ["outside.ne5p", "tdot.ne5p.", "tspace.ne5p "] {
        fs::write(exact(file), &program).unwrap();
    }
    let session = Session::listed(&root);
    let listed: Vec<&str> = session
        .bench
        .workspace
        .listed()
        .map(|e| &e.name[..])
        .collect();
    assert_eq!(listed, ["outside.ne5p"]);
    let folders = &session.bench.browser.folders;
    let unwalked: Vec<&str> = folders.unwalked.iter().map(LibPath::as_str).collect();
    assert_eq!(unwalked, ["dotdir.", "spacedir "]);
    for said in [
        "drawbar could not read “dotdir.”: it ends with a dot, which Windows drops.",
        "drawbar could not read “spacedir ”: it ends with a space, which Windows drops.",
    ] {
        assert_eq!(session.said(said), 1, "{said}");
    }
    let hidden: Vec<&str> = folders.others.iter().map(LibPath::as_str).collect();
    assert_eq!(hidden, ["tdot.ne5p.", "tspace.ne5p "]);
}

/// A tagged file changed since and that drawbar may not read is reported and left out,
/// and the rest of the library opens; once it can be read, a rescan lists it.
#[cfg(unix)]
#[test]
fn a_changed_tagged_file_that_cannot_be_read_is_reported_and_the_rest_opens() {
    use std::os::unix::fs::PermissionsExt;

    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("Song.ne5p"), &program).unwrap();
    let mut first = Session::listed(&root);
    let song = first.named("Song.ne5p");
    first.tag(&[song], "Live");
    first.close();
    let mut changed = program.clone();
    changed[program.len() / 2] ^= 1;
    write_later(&root, "Song.ne5p", &changed);
    fs::write(root.at("Other.ne5p"), &program).unwrap();
    let mode = |mode| {
        let locked = fs::Permissions::from_mode(mode);
        fs::set_permissions(root.at("Song.ne5p"), locked).unwrap();
    };
    mode(0o000);
    let mut session = Session::listed(&root);
    mode(0o644);
    let names = |session: &Session| {
        let listed = session.bench.workspace.listed();
        let mut names: Vec<String> = listed.map(|entity| entity.name.clone()).collect();
        names.sort();
        names
    };
    assert_eq!(names(&session), ["Other.ne5p"]);
    assert_eq!(session.said("drawbar could not read “Song.ne5p”"), 1);

    session.refocus();
    assert_eq!(names(&session), ["Other.ne5p", "Song.ne5p"]);
    assert!(session.bench.browser.folders.unwalked.is_empty());
}

/// Another drawbar's history that cannot be read is said once a session in the activity
/// log, and what it holds shows once it can be read.
#[cfg(unix)]
#[test]
fn another_drawbars_history_that_cannot_be_read_is_said_once_a_session() {
    use std::os::unix::fs::PermissionsExt;

    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut here = Session::listed(&root);
    let grand = here.named("Grand.ne5p");
    here.tag(&[grand], "Live");
    here.close();
    let writers = root.at(".drawbar/library/writers.2");
    let theirs = fs::read_dir(&writers)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let files: Vec<_> = fs::read_dir(&theirs)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_file())
        .collect();
    let mode = |mode| {
        for file in &files {
            fs::set_permissions(file, fs::Permissions::from_mode(mode)).unwrap();
        }
    };
    mode(0o000);
    let local = Temp::new();
    let mut there = Session::elsewhere(&root, &local);
    there.refocus();
    mode(0o644);
    let said = "which another drawbar wrote, so the changes in it are not shown yet";
    assert_eq!(there.said(said), files.len(), "once a session");
    assert_eq!(tagged(&there), []);

    there.refocus();
    assert_eq!(tagged(&there), [wears("Grand.ne5p", &["Live"])]);
}

/// A tagged file deleted outside drawbar stays a lost row under one id, rescan after
/// rescan, until the user forgets it; the row goes once the library has let it go.
#[test]
fn a_lost_row_keeps_its_id_until_it_is_forgotten() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    let id = first.create();
    first.tag(&[id], "Sunday");
    first.close();
    fs::remove_file(root.at("untitled.ne5p")).unwrap();

    let mut session = Session::listed(&root);
    let lost = |session: &Session| -> Vec<u64> {
        let lost = session.bench.browser.folders.lost().iter();
        lost.map(|lost| lost.id).collect()
    };
    let [row] = lost(&session)[..] else {
        panic!("one row is lost: {:?}", lost(&session));
    };
    session.refocus();
    session.refocus();
    assert_eq!(lost(&session), [row], "the same id");

    session.bench.act(vec![crate::browser::Act::Forget(row)]);
    assert_eq!(lost(&session), [row], "shown until the library lets it go");
    session.decided();
    assert_eq!(lost(&session), Vec::<u64>::new());
    session.close();
    let again = Session::listed(&root);
    assert_eq!(lost(&again), Vec::<u64>::new());
}

#[test]
fn undo_after_deleting_a_missing_edited_file_brings_back_no_file() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session.edit(id, "96");
    fs::remove_file(root.at("untitled.ne5p")).unwrap();
    session.refocus();
    assert!(session.bench.browser.folders.missing.contains(&id));

    session.bench.act(vec![crate::browser::Act::Remove(id)]);
    session.decided();
    session.settle();
    session.undo();
    session.settle();
    assert!(!root.at("untitled.ne5p").exists());
}

/// A tagged asset whose file went while the library was open is missing, and deleting it
/// lets the library go of it with its tags: no lost row stands in for it.
#[test]
fn a_missing_tagged_asset_deleted_leaves_no_lost_row() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.tag(&[id], "Sunday");
    fs::remove_file(root.at("untitled.ne5p")).unwrap();
    session.refocus();
    assert!(
        session.bench.browser.folders.missing.contains(&id),
        "missing"
    );

    session.bench.act(vec![crate::browser::Act::Remove(id)]);
    session.decided();
    session.settle();
    assert_eq!(
        session.bench.browser.folders.lost().len(),
        0,
        "nothing lost"
    );
    session.close();
    let again = Session::listed(&root);
    assert_eq!(again.bench.browser.folders.lost().len(), 0, "nothing lost");
}

/// A rename that changes only case, on a disk that ignores case, leaves one asset with its
/// tags under the new name, rescan after rescan, and deleting it leaves nothing behind.
/// A disk that tells case apart has nothing to show here.
#[test]
fn a_rename_of_case_alone_leaves_one_asset() {
    let root = Temp::new();
    fs::write(root.at("probe"), b"").unwrap();
    if !root.at("PROBE").exists() {
        return;
    }
    fs::remove_file(root.at("probe")).unwrap();
    let mut session = Session::open(&root);
    let id = session.create();
    session.place_at(id, "c3.ne5p");
    session.sync();
    let untagged = session.create();
    session.place_at(untagged, "d3.ne5p");
    session.sync();
    session.tag(&[id], "Sunday");
    session.place_at(id, "C3.ne5p");
    session.place_at(untagged, "D3.ne5p");
    session.sync();
    session.refocus();
    session.refocus();

    let mut names: Vec<String> = session
        .bench
        .workspace
        .listed()
        .map(|entity| entity.name.clone())
        .collect();
    names.sort();
    assert_eq!(names, ["C3.ne5p", "D3.ne5p"], "one asset each");
    assert_eq!(root.names(""), [".drawbar", "C3.ne5p", "D3.ne5p"]);
    assert_eq!(tagged(&session), [wears("C3.ne5p", &["Sunday"])]);
    assert_eq!(session.said(" in the library folder."), 0);

    for id in [id, untagged] {
        let Bench { workspace, log, .. } = &mut session.bench;
        workspace.remove(id, log);
    }
    session.sync();
    session.refocus();
    assert_eq!(root.names(""), [".drawbar"]);
    assert_eq!(session.bench.workspace.listed().count(), 0);
}

impl Session {
    /// Put the asset `id`'s file at `name` in the top level, as a rename does.
    fn place_at(&mut self, id: u64, name: &str) {
        let path = LibPath::root().join(name);
        self.bench.workspace.place(id, path);
    }
}

/// Each answer is taken in by what it changed, and what drawbar shows after it is what a
/// fresh open of the library shows.
#[test]
fn each_answer_lists_what_the_whole_view_lists() {
    let root = Temp::new();
    fs::write(root.at("outside.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    fs::write(
        root.at("gone.ne5p"),
        with_gain(&Fresh::Program.bytes().unwrap(), "12"),
    )
    .unwrap();
    fs::write(root.at("notes.pdf"), b"notes").unwrap();
    let mut session = Session::open(&root);
    let step = |session: &mut Session, what: &str| {
        let fresh = Session::listed(&root);
        assert_eq!(session.store.shown(), fresh.store.shown(), "after {what}");
        fresh.close();
    };
    let id = session.create();
    session.sync();
    step(&mut session, "a save");
    let outside = session.named("outside.ne5p");
    session.tag(&[id, outside], "Sunday");
    step(&mut session, "a tag");
    session.place_at(id, "moved.ne5p");
    session.sync();
    step(&mut session, "a move");
    session.undo();
    step(&mut session, "an undo");
    session.redo();
    step(&mut session, "a redo");
    let other = Temp::new();
    let mut theirs = Session::elsewhere(&root, &other);
    let moved = theirs.named("moved.ne5p");
    theirs.tag(&[moved], "Theirs");
    theirs.place_at(moved, "theirs.ne5p");
    theirs.sync();
    theirs.close();
    session.refresh();
    step(&mut session, "a refresh after another drawbar's changes");
    fs::write(root.at("more.pdf"), b"more").unwrap();
    fs::remove_file(root.at("gone.ne5p")).unwrap();
    session.settle();
    step(&mut session, "a rescan");
    session.remove_tag("Sunday");
    step(&mut session, "a tag removed");
    let names = |session: &Session| {
        let mut names: Vec<(String, Vec<String>)> = session
            .bench
            .workspace
            .listed()
            .map(|entity| {
                (
                    session.path(entity.id).unwrap_or_default(),
                    session.worn(entity.id),
                )
            })
            .collect();
        names.sort();
        names
    };
    let shown = names(&session);
    let others = session.bench.browser.folders.others.clone();
    session.close();
    let fresh = Session::open(&root);
    assert_eq!(names(&fresh), shown, "the assets and their tags");
    assert_eq!(
        fresh.bench.browser.folders.others, others,
        "the files drawbar does not open"
    );
}

/// A refresh answers only once what it read is shown, even while a file an undo
/// changed is still being read again.
#[test]
fn a_refresh_shows_another_drawbars_change_while_an_undone_file_is_read_again() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session.edit(id, "96");
    session.bench.workspace.mark_saved(id);
    session.sync();
    session.undo();
    let other = Temp::new();
    let mut theirs = Session::elsewhere(&root, &other);
    let file = theirs.named("untitled.ne5p");
    theirs.tag(&[file], "Theirs");
    theirs.sync();
    theirs.close();
    session.refresh();

    assert_eq!(
        session.worn(id),
        ["Theirs"],
        "the tag the other drawbar put on"
    );
}

/// A tagged file saved in drawbar and then moved outside it keeps its tags at its new
/// name: the library knows it by what drawbar wrote.
#[test]
fn a_tagged_file_saved_then_moved_outside_keeps_its_tags() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session.tag(&[id], "Sunday");
    session.edit(id, "96");
    session.bench.workspace.mark_saved(id);
    session.sync();
    fs::create_dir(root.at("Moved")).unwrap();
    fs::rename(root.at("untitled.ne5p"), root.at("Moved/kept.ne5p")).unwrap();
    session.refocus();

    assert_eq!(session.path(id).as_deref(), Some("Moved/kept.ne5p"));
    assert_eq!(tagged(&session), [wears("kept.ne5p", &["Sunday"])]);
}

/// A folder restored from a backup is shown as it is at the next read: what the backup
/// does not hold is gone.
#[test]
fn a_folder_restored_from_a_backup_is_shown_as_it_is() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    first.create();
    first.close();
    let backup = Temp::new();
    copy_tree(&root.0, &backup.0);

    let mut second = Session::open(&root);
    second.tag(&[second.only()], "Sunday");
    second.close();
    fs::remove_dir_all(&root.0).unwrap();
    copy_tree(&backup.0, &root.0);

    let mut third = Session::listed(&root);
    assert_eq!(tagged(&third), Vec::<(String, Vec<String>)>::new());
    third.settle();
    assert_eq!(tagged(&third), Vec::<(String, Vec<String>)>::new());
}

/// A file another drawbar tagged since this one last looked is tagged again on the
/// entity that one made, and is not made an entity a second time.
#[test]
fn a_file_tagged_by_another_drawbar_meanwhile_is_tagged_on_its_entity() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut first = Session::listed(&root);
    let mut second = Session::listed(&root);
    let grand = second.named("Grand.ne5p");
    second.tag(&[grand], "Ballad");
    let grand = first.named("Grand.ne5p");
    first.tag(&[grand], "Sunday");

    assert_eq!(tagged(&first), [wears("Grand.ne5p", &["Ballad", "Sunday"])]);
    second.refresh();
    assert_eq!(
        tagged(&second),
        [wears("Grand.ne5p", &["Ballad", "Sunday"])]
    );
}

/// A tag asked for an asset whose file could not be written is not waited on forever:
/// it is said not to reach that asset, and the tags asked after it go on.
#[cfg(unix)]
#[test]
fn a_tag_on_an_asset_with_no_file_is_refused_and_the_next_goes_on() {
    use std::os::unix::fs::PermissionsExt;

    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    let mode = |mode| fs::set_permissions(&root.0, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o555);
    let homeless = session.create();
    session.sync();
    mode(0o755);
    session.tag(&[homeless], "Sunday");
    let grand = session.named("Grand.ne5p");
    session.tag(&[grand], "Ballad");

    assert!(!session.store.deciding(), "nothing waits");
    assert_eq!(
        session.said("“untitled.ne5p” has no file in the library, so “Sunday” was not put on it."),
        1
    );
    assert_eq!(tagged(&session), [wears("Grand.ne5p", &["Ballad"])]);
}

/// Assets deleted together in one gesture are one change: one undo brings every file
/// back. A deletion asked for later is a change of its own.
#[test]
fn a_selection_deleted_together_is_one_undo_step() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let ids = [session.create(), session.create(), session.create()];
    session.sync();
    let files = root.names("");
    let acts = ids[..2].iter().map(|id| crate::browser::Act::Remove(*id));
    session.bench.act(acts.collect());
    session.sync();
    assert_eq!(session.undo_label().as_deref(), Some("Undo Delete 2 files"));
    session.bench.act(vec![crate::browser::Act::Remove(ids[2])]);
    session.sync();
    assert_eq!(root.names(""), [".drawbar"]);
    session.undo();
    session.undo();
    assert_eq!(root.names(""), files, "two undos bring all three back");
}

/// The segments of drawbar's history in the library folder, each with what it holds.
fn segments(root: &Temp) -> Vec<(std::path::PathBuf, Vec<u8>)> {
    let writers = root.at(".drawbar/library/writers.2");
    let dirs = fs::read_dir(writers)
        .unwrap()
        .map(|dir| dir.unwrap().path());
    let files = dirs.flat_map(|dir| fs::read_dir(dir).unwrap().map(|file| file.unwrap().path()));
    let segments = files.filter(|path| path.extension().is_some_and(|ext| ext == "txt"));
    segments
        .map(|path| (path.clone(), fs::read(path).unwrap()))
        .collect()
}

#[test]
fn an_older_copy_of_drawbars_history_restored_from_a_backup_keeps_nothing_apart() {
    let root = Temp::new();
    mixed(&root);
    let mut session = Session::listed(&root);
    let grand = session.named("Grand.ne5p");
    let tag = session.tag(&[grand], "Gig");
    let older = segments(&root);
    session.bench.act(vec![crate::browser::Act::Untag {
        ids: vec![grand],
        tag,
    }]);
    session.decided();
    session.close();
    for (path, bytes) in older {
        fs::write(path, bytes).unwrap();
    }
    let session = Session::listed(&root);
    assert!(session.bench.browser.folders.kept().is_empty());
    assert!(tagged(&session).is_empty());
}

#[test]
fn a_library_this_computer_never_opened_opens_without_trouble() {
    let root = Temp::new();
    mixed(&root);
    let session = Session::listed(&root);
    let log = session.bench.log.iter();
    let trouble: Vec<&str> = log
        .filter(|entry| entry.level == crate::log::Level::Error)
        .map(|entry| entry.text.as_str())
        .collect();
    assert!(trouble.is_empty(), "{trouble:?}");
}

#[test]
fn an_undo_another_drawbar_refuses_is_let_go_of_for_the_change_before_it() {
    let root = Temp::new();
    mixed(&root);
    let mut first = Session::listed(&root);
    let grand = first.named("Grand.ne5p");
    let organ = first.named("Organ.ne5p");
    first.tag(&[grand], "Gig");
    first.tag(&[organ], "Gig");
    let elsewhere = Temp::new();
    let mut second = Session::open_at(&root, &elsewhere.0);
    let organ = second.named("Organ.ne5p");
    let tags = second.bench.browser.tags.all();
    let tag = tags
        .iter()
        .find(|tag| tag.name == "Gig")
        .expect("the tag")
        .id;
    second.bench.act(vec![crate::browser::Act::Untag {
        ids: vec![organ],
        tag,
    }]);
    second.decided();
    first.refresh();
    let refused = first.undo_label().expect("a change to undo");
    first.undo();
    let change = refused.trim_start_matches("Undo ");
    let told = format!("{change} cannot be undone: another drawbar has changed it since.");
    assert_eq!(first.said(&told), 1);
    assert_ne!(first.undo_label(), Some(refused));
    first.undo();
    assert!(tagged(&first).is_empty());
}

#[test]
fn an_undo_refused_over_this_drawbars_own_delete_names_no_other_drawbar() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session.bench.act(vec![crate::browser::Act::Remove(id)]);
    session.sync();
    let writers = root.at(".drawbar/library/writers.2");
    let writer = fs::read_dir(&writers).unwrap().next().unwrap().unwrap();
    for trashed in fs::read_dir(writer.path().join("trash")).unwrap() {
        fs::remove_file(trashed.unwrap().path()).unwrap();
    }
    session.undo();
    session.undo();
    let told = "New “untitled.ne5p” cannot be undone: it has changed since.";
    assert_eq!(session.said(told), 1);
}

#[test]
fn a_selection_moved_together_is_one_undo_step() {
    let root = Temp::new();
    fs::create_dir(root.at("Gig")).unwrap();
    let mut session = Session::open(&root);
    let ids = [session.create(), session.create()];
    session.sync();
    let top = root.names("");
    let gig = LibPath::parse("Gig").unwrap();
    let folder = session.bench.browser.folders.id_of(&gig).expect("listed");
    let acts = ids.iter().map(|id| crate::browser::Act::File {
        id: *id,
        folder: Some(folder),
    });
    session.bench.act(acts.collect());
    session.sync();
    assert_eq!(root.names("Gig").len(), 2, "both moved");
    assert_eq!(session.undo_label().as_deref(), Some("Undo Move 2 files"));
    session.undo();
    session.settle();
    assert_eq!(root.names("Gig"), Vec::<String>::new(), "both moved back");
    assert_eq!(root.names(""), top, "beside the folder");
}

#[test]
fn files_dropped_together_are_one_undo_step() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let program = Fresh::Program.bytes().unwrap();
    let dropped = ["a.ne5p", "b.ne5p"].map(|name| crate::browser::Act::Import {
        name: name.into(),
        bytes: program.clone(),
    });
    session.bench.act(dropped.into());
    session.sync();
    assert_eq!(root.names(""), [".drawbar", "a.ne5p", "b.ne5p"]);
    assert_eq!(session.undo_label().as_deref(), Some("Undo New 2 files"));
    session.undo();
    assert_eq!(root.names(""), [".drawbar"], "both taken back");
}

/// A file renamed onto another's name and written over it is one change with the
/// deletion of the file it came from: one undo puts both back.
#[test]
fn an_overwrite_and_the_file_it_came_from_are_one_undo_step() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    let (ours, theirs) = (with_gain(&program, "96"), with_gain(&program, "12"));
    fs::write(root.at("Kept.ne5p"), &theirs).unwrap();
    fs::write(root.at("Moved.ne5p"), &ours).unwrap();
    let mut session = Session::open(&root);
    let moved = session.named("Moved.ne5p");
    session.bench.act(vec![crate::browser::Act::RenameLocal {
        id: moved,
        name: "Kept.ne5p".into(),
    }]);
    let acts = session.bench.browser.answer("Overwrite");
    session.bench.act(acts);
    session.sync();
    session.let_go();
    session.sync();
    assert_eq!(root.names(""), [".drawbar", "Kept.ne5p"]);
    assert!(root.read("Kept.ne5p") == ours);

    session.undo();
    session.settle();
    assert!(root.read("Kept.ne5p") == theirs, "what was there");
    assert!(root.read("Moved.ne5p") == ours, "and the file it came from");
}

/// A tag put on a view of a slot keeps the view on this computer and tags its new file
/// in one change: one undo takes back both.
#[test]
fn a_tag_on_a_slot_view_is_one_undo_step() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let at = Location::from_user(1, 1);
    let id = session.view_slot("N1", at, Fresh::Program.bytes().unwrap());
    let tag = session.bench.browser.tags.make("Sunday").unwrap();
    session
        .bench
        .act(vec![crate::browser::Act::Tag { ids: vec![id], tag }]);
    session.sync();
    session.decided();
    assert_eq!(session.worn(id), ["Sunday"]);
    assert_eq!(
        session.undo_label().as_deref(),
        Some("Undo New “Grand.ne5p”")
    );
    session.undo();
    assert_eq!(
        root.names(""),
        [".drawbar"],
        "the file and its tag are taken back"
    );
}

#[test]
fn a_bundle_unpacked_is_one_undo_step() {
    let (root, outside) = (Temp::new(), Temp::new());
    let program = Fresh::Program.bytes().unwrap();
    let bundle = bundle_of(&[
        ("Program/Bank 1/Grand.ne5p", &program),
        ("Program/Bank 1/Upright.ne5p", &with_gain(&program, "12")),
    ]);
    fs::write(outside.at("Gig.ne5pbundle"), &bundle).unwrap();
    let mut session = Session::open(&root);
    session.bench.act(vec![crate::browser::Act::Take {
        from: outside.at("Gig.ne5pbundle"),
        dir: LibPath::root(),
        name: "Gig.ne5pbundle".into(),
    }]);
    let unbundled = loop {
        session.bench.workspace.poll(&mut session.bench.log);
        let unbundled = session.bench.workspace.take_unbundled();
        if !unbundled.is_empty() {
            break unbundled;
        }
        std::thread::yield_now();
    };
    let unpack = unbundled.into_iter().map(crate::browser::Act::Unpack);
    session.bench.act(unpack.collect());
    session.sync();
    assert_eq!(root.names("Gig"), ["Grand.ne5p", "Upright.ne5p"]);
    session.undo();
    session.settle();
    assert_eq!(
        root.names(""),
        [".drawbar"],
        "the folder and its files are taken back"
    );
}

#[test]
fn a_new_folder_is_undone() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    session.bench.act(vec![crate::browser::Act::NewFolder]);
    session.sync();
    let made = root.names("");
    assert_eq!(made.len(), 2, "{made:?}");
    session.undo();
    session.settle();
    assert_eq!(root.names(""), [".drawbar"], "the folder is gone");
}

#[test]
fn a_new_folder_named_before_it_is_sent_is_made_under_its_name() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    session.bench.act(vec![crate::browser::Act::NewFolder]);
    let made = LibPath::parse("New folder").unwrap();
    let id = session.bench.browser.folders.id_of(&made).expect("shown");
    session.bench.act(vec![crate::browser::Act::RenameFolder {
        id,
        name: "Gig".into(),
    }]);
    session.sync();
    session.settle();
    assert_eq!(root.names(""), [".drawbar", "Gig"]);
    assert_eq!(
        session.bench.log.problems(),
        0,
        "{}",
        session.bench.log.transcript()
    );
    session.undo();
    session.settle();
    assert_eq!(root.names(""), [".drawbar"], "one undo takes it back");
}

#[test]
fn a_folder_named_removed_and_made_again_under_that_name_stays() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let gig = |session: &mut Session| {
        session.bench.act(vec![crate::browser::Act::NewFolder]);
        let made = LibPath::parse("New folder").unwrap();
        let id = session.bench.browser.folders.id_of(&made).expect("shown");
        session.bench.act(vec![crate::browser::Act::RenameFolder {
            id,
            name: "Gig".into(),
        }]);
        let gig = LibPath::parse("Gig").unwrap();
        session.bench.browser.folders.id_of(&gig).expect("named")
    };
    let id = gig(&mut session);
    session
        .bench
        .act(vec![crate::browser::Act::RemoveFolder(id)]);
    gig(&mut session);
    session.sync();
    session.settle();
    assert_eq!(
        session.bench.log.problems(),
        0,
        "{}",
        session.bench.log.transcript()
    );
    assert_eq!(root.names(""), [".drawbar", "Gig"]);
}

/// Removing a folder that holds files and folders moves them up and removes it in one
/// change: one undo puts everything back where it was, and one redo removes it again.
#[test]
fn removing_a_folder_with_folders_in_it_is_one_undo_step() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::create_dir_all(root.at("Gig/Set")).unwrap();
    fs::write(root.at("Gig/a.ne5p"), &program).unwrap();
    fs::write(root.at("Gig/Set/b.ne5p"), with_gain(&program, "12")).unwrap();
    let mut session = Session::open(&root);
    let gig = LibPath::parse("Gig").unwrap();
    let folder = session.bench.browser.folders.id_of(&gig).expect("listed");
    session
        .bench
        .act(vec![crate::browser::Act::RemoveFolder(folder)]);
    session.sync();
    assert_eq!(root.names(""), [".drawbar", "Set", "a.ne5p"]);
    assert_eq!(
        session.undo_label().as_deref(),
        Some("Undo Remove folder “Gig”"),
        "named by the gesture"
    );
    session.undo();
    session.settle();
    assert_eq!(root.names(""), [".drawbar", "Gig"]);
    assert_eq!(root.names("Gig"), ["Set", "a.ne5p"]);
    assert_eq!(root.names("Gig/Set"), ["b.ne5p"]);
    session.redo();
    session.settle();
    assert_eq!(
        root.names(""),
        [".drawbar", "Set", "a.ne5p"],
        "removed again"
    );
    assert_eq!(root.names("Set"), ["b.ne5p"]);
}

#[test]
fn removing_a_folder_with_hidden_files_in_it_is_one_undo_step() {
    let root = Temp::new();
    fs::create_dir_all(root.at("Gig/Set")).unwrap();
    fs::write(root.at("Gig/a.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    fs::write(root.at("Gig/notes.pdf"), b"%PDF").unwrap();
    fs::write(root.at("Gig/Set/cover.jpg"), b"not a nord file").unwrap();
    let mut session = Session::open(&root);
    let gig = LibPath::parse("Gig").unwrap();
    let folder = session.bench.browser.folders.id_of(&gig).expect("listed");
    session
        .bench
        .act(vec![crate::browser::Act::RemoveFolder(folder)]);
    let acts = session.bench.browser.answer("Move them up too");
    session.bench.act(acts);
    session.sync();
    assert_eq!(root.names(""), [".drawbar", "Set", "a.ne5p", "notes.pdf"]);
    assert_eq!(root.names("Set"), ["cover.jpg"]);
    let others = |session: &Session| -> Vec<String> {
        let others = session.bench.browser.folders.others.iter();
        others.map(LibPath::to_string).collect()
    };
    assert_eq!(others(&session), ["Set/cover.jpg", "notes.pdf"]);
    assert_eq!(
        session.undo_label().as_deref(),
        Some("Undo Remove folder “Gig”")
    );
    session.undo();
    session.settle();
    assert_eq!(root.names(""), [".drawbar", "Gig"]);
    assert_eq!(root.names("Gig"), ["Set", "a.ne5p", "notes.pdf"]);
    assert_eq!(others(&session), ["Gig/Set/cover.jpg", "Gig/notes.pdf"]);
}

#[test]
fn a_wav_dropped_again_asks_about_its_asset_and_offers_keep_both() {
    let (root, outside) = (Temp::new(), Temp::new());
    fs::write(outside.at("cello.wav"), crate::testing::wav_bytes()).unwrap();
    let mut session = Session::open(&root);
    let take = || crate::browser::Act::Take {
        from: outside.at("cello.wav"),
        dir: LibPath::root(),
        name: "cello.wav".into(),
    };
    session.bench.act(vec![take()]);
    session.sync();
    session.bench.act(vec![take()]);
    let (title, answers) = session.bench.browser.asking().expect("a question");
    assert_eq!(
        title,
        "“cello.wav” is already in the top level of the library"
    );
    assert!(answers.contains(&"Keep both"), "{answers:?}");
}

#[test]
fn a_program_renamed_with_a_wav_name_is_still_a_program_after_a_reopen() {
    let root = Temp::new();
    fs::write(root.at("a.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    let id = session.only();
    session.bench.act(vec![crate::browser::Act::RenameLocal {
        id,
        name: "Choir.wav".into(),
    }]);
    session.sync();
    session.close();
    let again = Session::open(&root);
    assert_eq!(again.bench.workspace.listed().count(), 1, "still a row");
    assert!(
        again.bench.browser.folders.others.is_empty(),
        "no hidden file"
    );
}

#[test]
fn a_dropped_wav_renamed_with_a_dot_keeps_its_extension() {
    let (root, outside) = (Temp::new(), Temp::new());
    fs::write(outside.at("cello.wav"), crate::testing::wav_bytes()).unwrap();
    let mut session = Session::open(&root);
    session.bench.act(vec![crate::browser::Act::Take {
        from: outside.at("cello.wav"),
        dir: LibPath::root(),
        name: "cello.wav".into(),
    }]);
    session.sync();
    let id = session.named("cello.wav");
    session.bench.act(vec![crate::browser::Act::RenameLocal {
        id,
        name: "E.Piano".into(),
    }]);
    session.sync();
    assert_eq!(root.names(""), [".drawbar", "E.Piano.wav"]);
}

#[test]
fn removing_a_folder_moves_a_dropped_wav_up_once() {
    let (root, outside) = (Temp::new(), Temp::new());
    fs::create_dir(root.at("Gig")).unwrap();
    fs::write(root.at("Gig/a.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    fs::write(outside.at("cello.wav"), crate::testing::wav_bytes()).unwrap();
    let mut session = Session::open(&root);
    let gig = LibPath::parse("Gig").unwrap();
    session.bench.act(vec![crate::browser::Act::Take {
        from: outside.at("cello.wav"),
        dir: gig.clone(),
        name: "cello.wav".into(),
    }]);
    session.sync();
    let folder = session.bench.browser.folders.id_of(&gig).expect("listed");
    session
        .bench
        .act(vec![crate::browser::Act::RemoveFolder(folder)]);
    session.sync();
    assert_eq!(root.names(""), [".drawbar", "a.ne5p", "cello.wav"]);
    let mut warned = session.bench.log.iter().map(|entry| entry.level);
    assert!(warned.all(|level| level == crate::log::Level::Info));
}

#[test]
fn a_deleted_hidden_file_goes_to_the_trash_and_undo_brings_it_back() {
    let root = Temp::new();
    fs::create_dir(root.at("Gig")).unwrap();
    fs::write(root.at("Gig/notes.pdf"), b"%PDF").unwrap();
    let mut session = Session::open(&root);
    let notes = LibPath::parse("Gig/notes.pdf").unwrap();
    session
        .bench
        .act(vec![crate::browser::Act::DeleteHidden(notes.clone())]);
    session.sync();
    assert_eq!(root.names("Gig"), Vec::<String>::new());
    assert!(session.bench.browser.folders.others.is_empty());
    assert_eq!(
        session.undo_label().as_deref(),
        Some("Undo Delete “notes.pdf”")
    );
    session.undo();
    session.settle();
    assert_eq!(fs::read(root.at("Gig/notes.pdf")).unwrap(), b"%PDF");
    assert_eq!(
        session.bench.browser.folders.others,
        std::slice::from_ref(&notes)
    );
    session.redo();
    session.settle();
    assert_eq!(root.names("Gig"), Vec::<String>::new());
    assert!(session.bench.browser.folders.others.is_empty());
}

#[test]
fn a_new_tag_named_on_a_selection_is_one_undo_step() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let ids = [session.create(), session.create()];
    session.sync();
    let before = session.undo_label();
    session
        .bench
        .act(vec![crate::browser::Act::NewTag(ids.to_vec())]);
    session.decided();
    let tag = session.bench.browser.tags.all()[0].id;
    session.bench.act(vec![crate::browser::Act::RenameTag {
        id: tag,
        name: "Sunday".into(),
    }]);
    session.decided();
    assert_eq!(session.worn(ids[0]), ["Sunday"]);
    assert_eq!(session.worn(ids[1]), ["Sunday"]);
    assert_eq!(
        session.undo_label().as_deref(),
        Some("Undo New tag “Sunday”")
    );
    session.undo();
    assert_eq!(session.worn(ids[0]), Vec::<String>::new());
    assert_eq!(session.worn(ids[1]), Vec::<String>::new());
    assert_eq!(session.tag_names(), Vec::<String>::new(), "out of the list");
    assert_eq!(session.undo_label(), before, "one step");
}

/// Quitting while a new tag's name is still being typed keeps the tag, on the assets
/// it was made on, under the name it had.
#[test]
fn a_new_tag_still_being_named_at_a_quit_is_kept() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session
        .bench
        .act(vec![crate::browser::Act::NewTag(vec![id])]);
    session.decided();
    session.close();

    let again = Session::open(&root);
    assert_eq!(again.worn(again.only()), ["New tag"]);
}

/// Every tag asked for before a quit is put on, one after another, a tag on a file
/// still to be written once it is.
#[test]
fn every_tag_asked_for_before_a_quit_is_put_on() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    for name in ["A.ne5p", "B.ne5p"] {
        fs::write(root.at(name), &program).unwrap();
    }
    let mut session = Session::open(&root);
    let (a, b, new) = (
        session.named("A.ne5p"),
        session.named("B.ne5p"),
        session.create(),
    );
    let tags = &mut session.bench.browser.tags;
    let made = ["Live", "Soft", "Late"].map(|name| tags.make(name).expect("a new tag"));
    let asked = [(a, made[0]), (new, made[1]), (b, made[2])];
    let acts = asked.map(|(id, tag)| crate::browser::Act::Tag { ids: vec![id], tag });
    session.bench.act(acts.into());
    session.close();

    let again = Session::open(&root);
    assert_eq!(again.worn(again.named("A.ne5p")), ["Live"]);
    assert_eq!(again.worn(again.named("untitled.ne5p")), ["Soft"]);
    assert_eq!(again.worn(again.named("B.ne5p")), ["Late"]);
}

/// A browser lets a library go once it is settled, without a last pass that waits. A tag
/// asked for while a new tag's name is still being chosen, and every tag asked after it,
/// is put on before then, and a tab closing first asks to stay.
#[test]
fn every_tag_asked_for_before_a_library_is_let_go_unwaited_is_put_on() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    for name in ["A.ne5p", "B.ne5p"] {
        fs::write(root.at(name), &program).unwrap();
    }
    let mut session = Session::open(&root);
    let (a, b) = (session.named("A.ne5p"), session.named("B.ne5p"));
    let tags = &mut session.bench.browser.tags;
    let live = tags.make("Live").expect("a new tag");
    let fresh = tags.make("Fresh").expect("a new tag");
    tags.name_new(fresh);
    let asked = [(b, fresh), (a, live)];
    let acts = asked.map(|(id, tag)| crate::browser::Act::Tag { ids: vec![id], tag });
    session.bench.act(acts.into());
    let losing = |session: &Session| {
        let Bench {
            workspace, browser, ..
        } = &session.bench;
        session.store.losing(workspace, browser)
    };
    assert!(losing(&session), "a tab closing now would lose the tags");
    while !session.settled() {
        assert!(session.next(), "the library answered");
    }
    drop(session);

    let again = Session::open(&root);
    assert_eq!(again.worn(again.named("A.ne5p")), ["Live"]);
    assert_eq!(again.worn(again.named("B.ne5p")), ["Fresh"]);
}

/// The Edit menu says what Undo takes back and Redo makes again: the change, and what it
/// names. A change that failed is no step of either.
#[test]
fn undo_and_redo_say_what_they_take_back() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    assert_eq!(session.undo_label(), None);
    let id = session.create();
    session.sync();
    session.tag(&[id], "Sunday");
    session.place_at(id, "Grand.ne5p");
    session.sync();
    assert_eq!(
        session.undo_label().as_deref(),
        Some("Undo Rename “untitled.ne5p”")
    );
    session.undo();
    assert_eq!(
        session.undo_label().as_deref(),
        Some("Undo New tag “Sunday”"),
        "a tag made and put on is one change"
    );
    assert_eq!(
        session.redo_label().as_deref(),
        Some("Redo Rename “untitled.ne5p”")
    );
    session.redo();
    assert_eq!(session.redo_label(), None);

    fs::write(root.at("Grand.ne5p"), b"changed outside").unwrap();
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.remove(id, log);
    session.sync();
    assert_eq!(
        session.undo_label().as_deref(),
        Some("Undo Rename “untitled.ne5p”"),
        "the refused delete is no step"
    );
}

#[test]
fn an_undo_of_a_save_whose_file_changed_outside_is_let_go() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session.make_tag("Sunday");
    let edited = session.edit(id, "96");
    session.bench.workspace.mark_saved(id);
    session.sync();
    let theirs = with_gain(&edited, "12");
    write_later(&root, "untitled.ne5p", &theirs);
    session.refocus();
    let save = "Undo Save “untitled.ne5p”";
    assert_eq!(session.undo_label().as_deref(), Some(save));

    session.undo();

    let told = "Save “untitled.ne5p” cannot be undone: “untitled.ne5p” is not as drawbar \
                last saw it.";
    assert_eq!(session.said(told), 1);
    assert_eq!(root.read("untitled.ne5p"), theirs, "their file stands");
    assert_eq!(session.tag_names(), ["Sunday"]);
    session.undo();
    assert_eq!(
        session.tag_names(),
        [""; 0],
        "Undo reaches the tag made before"
    );
}

#[test]
fn an_undo_of_a_new_file_deleted_outside_is_let_go() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    session.make_tag("Sunday");
    let id = session.create();
    session.sync();
    session.tag(&[id], "Gig");
    fs::remove_file(root.at("untitled.ne5p")).unwrap();
    session.refocus();
    session.undo();
    let new = "Undo New “untitled.ne5p”";
    assert_eq!(session.undo_label().as_deref(), Some(new));

    session.undo();

    assert_eq!(
        session.said("New “untitled.ne5p” cannot be undone: it has no file."),
        1
    );
    assert_eq!(session.tag_names(), ["Sunday"]);
    session.undo();
    assert_eq!(
        session.tag_names(),
        [""; 0],
        "Undo reaches the tag made before"
    );
}

#[test]
fn a_redo_of_a_save_whose_file_changed_outside_is_let_go() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session.make_tag("Sunday");
    let edited = session.edit(id, "96");
    session.bench.workspace.mark_saved(id);
    session.sync();
    session.undo();
    let theirs = with_gain(&edited, "12");
    write_later(&root, "untitled.ne5p", &theirs);
    session.refocus();
    let save = "Redo Save “untitled.ne5p”";
    assert_eq!(session.redo_label().as_deref(), Some(save));

    session.redo();

    let told = "Save “untitled.ne5p” cannot be made again: “untitled.ne5p” is not as \
                drawbar last saw it.";
    assert_eq!(session.said(told), 1);
    assert_eq!(session.redo_label(), None);
    assert_eq!(root.read("untitled.ne5p"), theirs, "their file stands");
    assert_eq!(
        session.bytes(id),
        edited,
        "the document keeps what it holds"
    );
}

#[test]
fn an_undo_the_folder_could_not_be_read_for_stays_to_be_taken() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let made = root.read("untitled.ne5p");
    let saved = session.edit(id, "96");
    session.bench.workspace.mark_saved(id);
    session.sync();
    let save = "Undo Save “untitled.ne5p”";
    session.store.fault(Fault::Refuse(
        |io| matches!(io, toshokan::Io::Stat { path, .. } if path.as_str() == "untitled.ne5p"),
    ));

    session.undo();

    assert_eq!(root.read("untitled.ne5p"), saved, "nothing was undone");
    assert_eq!(session.said("cannot be undone"), 0);
    assert_eq!(session.undo_label().as_deref(), Some(save));
    session.undo();
    assert_eq!(root.read("untitled.ne5p"), made, "the undo is taken");
}

/// Undoing a folder's rename puts its files back under the old name and leaves no
/// folder of the new one; a redo moves them back under it.
#[test]
fn a_folder_rename_undone_leaves_no_folder_behind() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::create_dir_all(root.at("Live/Deep")).unwrap();
    fs::write(root.at("Live/a.ne5p"), &program).unwrap();
    fs::write(root.at("Live/Deep/b.ne5p"), &program).unwrap();
    let mut session = Session::open(&root);
    let live = LibPath::root().join("Live");
    let folder = session.bench.browser.folders.id_of(&live).unwrap();
    session.rename_folder(folder, "Gig");
    session.sync();
    assert_eq!(root.names(""), [".drawbar", "Gig"]);

    session.undo();
    assert_eq!(root.names(""), [".drawbar", "Live"], "no Gig is left");
    assert_eq!(root.names("Live"), ["Deep", "a.ne5p"]);
    let dirs: Vec<&str> = session
        .bench
        .browser
        .folders
        .all()
        .iter()
        .map(|dir| dir.path.as_str())
        .collect();
    assert_eq!(dirs, ["Live", "Live/Deep"]);

    session.redo();
    session.refocus();
    assert_eq!(root.names(""), [".drawbar", "Gig"]);
    assert_eq!(root.names("Gig/Deep"), ["b.ne5p"]);
}

/// An undo of a save under an unsaved edit puts the file back as it was and keeps the
/// edit over it, asking nothing.
#[test]
fn an_undo_of_a_save_keeps_the_unsaved_edit_over_it_without_asking() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("Grand.ne5p"), &program).unwrap();
    let mut session = Session::open(&root);
    let grand = session.named("Grand.ne5p");
    session.edit(grand, "12");
    session.bench.act(vec![crate::browser::Act::SaveDoc(grand)]);
    session.sync();
    let edited = session.edit(grand, "34");
    session.undo();
    session.sync();
    assert_eq!(root.read("Grand.ne5p"), program, "the save is undone");
    assert!(session.bytes(grand) == edited, "the edit stays");
    assert!(session.bench.workspace.get(grand).unwrap().is_unsaved());
    assert_eq!(session.bench.browser.asking(), None, "nothing is asked");
    assert_eq!(session.said("has changed"), 0);
}

/// An unsaved edit of a file in a folder renamed, and the rename undone, follows the
/// file: the asset keeps its id, and the edit comes back at the file's name after a
/// quit.
#[test]
fn an_unsaved_edit_follows_its_file_through_a_folder_rename_and_its_undo() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::create_dir_all(root.at("Live")).unwrap();
    fs::write(root.at("Live/a.ne5p"), &program).unwrap();
    let mut session = Session::open(&root);
    let id = session.named("a.ne5p");
    let edited = session.edit(id, "96");
    let live = LibPath::root().join("Live");
    let folder = session.bench.browser.folders.id_of(&live).unwrap();
    session.rename_folder(folder, "Gig");
    session.sync();
    session.autosave();
    session.undo();
    session.autosave();
    assert_eq!(session.named("a.ne5p"), id, "the same asset");
    assert_eq!(session.path(id).as_deref(), Some("Live/a.ne5p"));
    session.close();

    let again = Session::open(&root);
    let id = again.named("a.ne5p");
    assert_eq!(again.path(id).as_deref(), Some("Live/a.ne5p"));
    assert!(again.bytes(id) == edited, "the edit came back");
}

/// Two windows that kept unsaved edits of one file: the newer comes back, and the
/// older is let go, with a word.
#[test]
fn of_two_windows_edits_of_one_file_the_newer_comes_back() {
    let root = Temp::new();
    fs::write(root.at("a.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut first = Session::open(&root);
    let mut second = Session::open(&root);
    let a = first.named("a.ne5p");
    first.edit(a, "12");
    first.close();
    std::thread::sleep(std::time::Duration::from_millis(20));
    let a = second.named("a.ne5p");
    let newer = second.edit(a, "24");
    second.close();

    let again = Session::open(&root);
    let a = again.named("a.ne5p");
    assert!(again.bytes(a) == newer, "the newer edit");
    assert_eq!(
        again.said("shows the newer of two unsaved edits. The older was discarded."),
        1
    );
    again.close();
    let last = Session::open(&root);
    assert_eq!(last.said("The older was discarded"), 0, "the older is gone");
    assert!(last.bytes(last.named("a.ne5p")) == newer);
}

/// Two windows' edits of one file, in a run that ends while the read of the file is out:
/// by a crash, by a quit, or by a quit after the read failed.
#[cfg(unix)]
#[test]
fn of_two_windows_edits_the_newer_outlives_a_run_ended_while_the_file_is_read() {
    use std::os::unix::fs::PermissionsExt;

    let mut lost = Vec::new();
    for windows in [1, 2] {
        for ends in ["crash", "quit", "failed read, then quit"] {
            let root = Temp::new();
            fs::write(root.at("a.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
            let mut first = Session::open(&root);
            let mut second = Session::open(&root);
            if windows == 2 {
                let a = first.named("a.ne5p");
                first.edit(a, "12");
            }
            first.close();
            std::thread::sleep(std::time::Duration::from_millis(20));
            let a = second.named("a.ne5p");
            let newer = second.edit(a, "24");
            second.close();

            let mode = |mode| {
                fs::set_permissions(root.at("a.ne5p"), fs::Permissions::from_mode(mode)).unwrap()
            };
            let mut run = Session::listed(&root);
            if ends.starts_with("failed") {
                mode(0o000);
            }
            let Bench {
                workspace,
                browser,
                queue,
                log,
                ..
            } = &mut run.bench;
            run.store.ask(workspace, browser, queue, log);
            assert!(run.bench.workspace.asking(), "the read is asked");
            run.autosave_unanswered();
            // Time for whatever that pass sent to reach the disk.
            std::thread::sleep(std::time::Duration::from_millis(200));
            let after = Temp::new();
            if ends == "crash" {
                copy_tree(&root.0, &after.0);
                copy_tree(&root.local(), &after.local());
                run.close();
            } else {
                if ends.starts_with("failed") {
                    run.poll();
                }
                run.close();
                mode(0o644);
                copy_tree(&root.0, &after.0);
                copy_tree(&root.local(), &after.local());
            }
            let last = Session::open(&after);
            if last.bytes(last.named("a.ne5p")) != newer {
                lost.push(format!("{windows} window(s), {ends}"));
            }
        }
    }
    assert!(lost.is_empty(), "the newer edit was lost: {lost:#?}");
}

/// Two windows' edits of one file, opened again and closed before the file is read: the
/// newer edit is still kept, as one window's edit is.
#[test]
fn of_two_windows_edits_the_newer_outlives_a_run_that_never_read_the_file() {
    for windows in [1, 2] {
        let root = Temp::new();
        fs::write(root.at("a.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
        let mut first = Session::open(&root);
        let mut second = Session::open(&root);
        if windows == 2 {
            let a = first.named("a.ne5p");
            first.edit(a, "12");
        }
        first.close();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let a = second.named("a.ne5p");
        let newer = second.edit(a, "24");
        second.close();

        let mut unread = Session::listed(&root);
        unread.autosave();
        let a = unread.named("a.ne5p");
        assert!(unread.bench.workspace.get(a).unwrap().unread());
        assert_eq!(unread.said("shows the newer of two"), windows - 1);
        unread.close();

        let last = Session::open(&root);
        assert!(
            last.bytes(last.named("a.ne5p")) == newer,
            "{windows} window(s) kept an edit: the newer came back"
        );
    }
}

/// Two windows' edits of one file that goes missing before it is read: the newer edit is
/// still there once the file is back, as one window's is.
#[test]
fn of_two_windows_edits_the_newer_outlives_its_file_going_missing_unread() {
    for windows in [1, 2] {
        let root = Temp::new();
        let program = Fresh::Program.bytes().unwrap();
        fs::write(root.at("a.ne5p"), &program).unwrap();
        let mut first = Session::open(&root);
        let mut second = Session::open(&root);
        if windows == 2 {
            let a = first.named("a.ne5p");
            first.edit(a, "12");
        }
        first.close();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let a = second.named("a.ne5p");
        let newer = second.edit(a, "24");
        second.close();

        let mut unread = Session::listed(&root);
        fs::rename(root.at("a.ne5p"), root.0.with_extension("away")).unwrap();
        unread.refresh();
        unread.settle();
        assert_eq!(unread.said("is still kept, for when its file is back"), 1);
        unread.autosave();
        unread.close();

        fs::rename(root.0.with_extension("away"), root.at("a.ne5p")).unwrap();
        let last = Session::open(&root);
        assert!(
            last.bytes(last.named("a.ne5p")) == newer,
            "{windows} window(s) kept an edit: the newer came back"
        );
    }
}

/// Two windows of this install keep their unsaved edits of two files. Opened again with
/// one window, both edits come back.
#[test]
fn both_windows_unsaved_edits_come_back_in_one() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("a.ne5p"), &program).unwrap();
    fs::write(root.at("b.ne5p"), &program).unwrap();
    let mut first = Session::open(&root);
    let mut second = Session::open(&root);
    let a = first.named("a.ne5p");
    let edited_a = first.edit(a, "12");
    let b = second.named("b.ne5p");
    let edited_b = second.edit(b, "24");
    first.close();
    second.close();

    let mut again = Session::open(&root);
    let (a, b) = (again.named("a.ne5p"), again.named("b.ne5p"));
    assert!(again.bytes(a) == edited_a, "the first window's edit");
    assert!(again.bytes(b) == edited_b, "the second window's edit");
    assert_eq!(again.said("has the unsaved edit it had"), 2);
    again.autosave();
    again.close();

    let last = Session::open(&root);
    let (a, b) = (last.named("a.ne5p"), last.named("b.ne5p"));
    assert!(last.bytes(a) == edited_a && last.bytes(b) == edited_b);
    assert_eq!(
        last.said("has the unsaved edit it had"),
        2,
        "each edit is kept once, by the window that took it up"
    );
}

/// toshokan's file system for a library, stopped as a crash stops it right after a
/// rename `stops` names, and renaming folders whole only where `rename_dir` says.
struct Crashing {
    native: toshokan::blocking::Native,
    stops: fn(&toshokan::Io) -> bool,
    rename_dir: bool,
    stopped: bool,
}

impl toshokan::blocking::Backend for Crashing {
    fn capabilities(&self, root: toshokan::Root) -> toshokan::io::Capabilities {
        let native = self.native.capabilities(root);
        toshokan::io::Capabilities {
            rename_dir: native.rename_dir && self.rename_dir,
            ..native
        }
    }

    fn perform(&mut self, io: toshokan::Io) -> toshokan::IoResult {
        assert!(!self.stopped, "crashed");
        let stops = (self.stops)(&io);
        let done = self.native.perform(io);
        self.stopped = stops;
        done
    }
}

/// Leave in `root` a save another install's drawbar stopped partway, and return the bytes
/// it was saving.
fn leave_unfinished_save(root: &Temp) -> Vec<u8> {
    let elsewhere = Temp::new();
    leave_unfinished_save_in(root, &elsewhere.0).0
}

/// Leave in `root` a save a drawbar keeping its own state in `local` stopped partway,
/// and return the bytes it was saving, with that drawbar, which holds its writer until
/// it is dropped.
fn leave_unfinished_save_in(
    root: &Temp,
    local: &std::path::Path,
) -> (Vec<u8>, toshokan::blocking::Library<Crashing>) {
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("Grand.ne5p"), &program).unwrap();
    let saved = with_gain(&program, "77");
    let at = toshokan::RelPath::new("Grand.ne5p").unwrap();
    let expect =
        toshokan::Expect::Holds(keys::identity_of_bytes(&path("Grand.ne5p"), &program).unwrap());
    let bytes = saved.clone();
    fn into_trash(io: &toshokan::Io) -> bool {
        matches!(io, toshokan::Io::Rename { to, .. } if to.as_str().contains("/trash/"))
    }
    let other = interrupted(root, local, (into_trash, true), |other| {
        let _ = other.intent("Save").save_file(&at, bytes, expect).commit();
    });
    (saved, other)
}

/// Leave in `root` a rename of the folder “Bulk”, which holds `a.ne5p` and `b.ne5p`, to
/// “Bulk2” that another install's drawbar, moving one file at a time as a browser does,
/// stopped after the first.
fn leave_unfinished_folder_rename(root: &Temp) {
    let program = Fresh::Program.bytes().unwrap();
    fs::create_dir(root.at("Bulk")).unwrap();
    fs::write(root.at("Bulk/a.ne5p"), &program).unwrap();
    fs::write(root.at("Bulk/b.ne5p"), &program).unwrap();
    let elsewhere = Temp::new();
    fn into_bulk2(io: &toshokan::Io) -> bool {
        matches!(io, toshokan::Io::Rename { to, .. } if to.as_str().starts_with("Bulk2/"))
    }
    let (from, to) = (
        toshokan::RelPath::new("Bulk").unwrap(),
        toshokan::RelPath::new("Bulk2").unwrap(),
    );
    interrupted(root, &elsewhere.0, (into_bulk2, false), |other| {
        let _ = other.intent("Rename").move_tree(&from, &to).commit();
    });
}

/// Open the library in `root` as a drawbar keeping its own state in `local`, and make
/// `change` there, which a crash stops right after a rename `stops` names. The drawbar
/// renames folders whole where `rename_dir` says. Returns that drawbar, which holds its
/// writer until it is dropped.
fn interrupted(
    root: &Temp,
    local: &std::path::Path,
    (stops, rename_dir): (fn(&toshokan::Io) -> bool, bool),
    change: impl FnOnce(&mut toshokan::blocking::Library<Crashing>),
) -> toshokan::blocking::Library<Crashing> {
    use std::panic::AssertUnwindSafe;
    use toshokan::blocking::{Library, Native};

    let crashing = Crashing {
        native: Native::new(&root.0, local),
        stops,
        rename_dir,
        stopped: false,
    };
    let env = toshokan::Env {
        clock: Box::new(toshokan::env::SystemClock),
        random: Box::new(toshokan::env::OsRandom::new()),
        identify: std::rc::Rc::new(keys::Contents),
        names: Box::new(keys::Volume::probe(&root.0)),
        label: "drawbar".into(),
    };
    let (mut other, _) = Library::open(crashing, keys::layout(), &keys::schema(), env).unwrap();
    other.rescan().unwrap();
    let stopped = std::panic::catch_unwind(AssertUnwindSafe(|| change(&mut other)));
    assert!(stopped.is_err(), "the other drawbar stopped partway");
    other
}

/// A change another window of this install left, which stopped after this one opened,
/// is finished without asking at the next read, as one left before it opened is.
#[test]
fn a_change_a_window_left_after_this_one_opened_is_finished() {
    let root = Temp::new();
    let mut session = Session::listed(&root);
    let (saved, window) = leave_unfinished_save_in(&root, &root.local());
    drop(window);
    session.settle();
    session.poll();
    assert!(session.bench.browser.asking().is_none(), "nothing is asked");
    assert!(root.read("Grand.ne5p") == saved, "the save is finished");
}

/// A save a window left, over a file changed since it checked it, is not finished
/// over it, whether the window stopped before or after it moved the old bytes to the
/// trash: drawbar asks about it, and the file keeps its newer bytes.
#[test]
fn a_save_a_window_left_over_a_file_changed_since_is_asked_about() {
    fn into_pending(io: &toshokan::Io) -> bool {
        matches!(io, toshokan::Io::Rename { to, .. } if to.as_str().contains("/pending/"))
    }
    fn into_trash(io: &toshokan::Io) -> bool {
        matches!(io, toshokan::Io::Rename { to, .. } if to.as_str().contains("/trash/"))
    }
    for (stops, shown) in [
        (into_pending as fn(&_) -> _, "checked"),
        (into_trash, "trashed"),
    ] {
        let root = Temp::new();
        let mut session = Session::listed(&root);
        let program = Fresh::Program.bytes().unwrap();
        fs::write(root.at("Grand.ne5p"), &program).unwrap();
        let at = toshokan::RelPath::new("Grand.ne5p").unwrap();
        let expect = toshokan::Expect::Holds(
            keys::identity_of_bytes(&path("Grand.ne5p"), &program).unwrap(),
        );
        let saving = with_gain(&program, "77");
        let window = interrupted(&root, &root.local(), (stops, true), |other| {
            let _ = other.intent("Save").save_file(&at, saving, expect).commit();
        });
        drop(window);
        let newer = with_gain(&program, "12");
        fs::write(root.at("Grand.ne5p"), &newer).unwrap();
        session.settle();
        session.poll();
        session.a_minute_later();
        let (title, _) = session.bench.browser.asking().expect("a question is asked");
        assert_eq!(title, "drawbar could not finish “Save”", "{shown}");
        assert!(
            root.read("Grand.ne5p") == newer,
            "{shown}: the newer bytes stay"
        );
    }
}

/// A change a live window of this install is making is not asked about, and once that
/// window stops, the next read finishes it.
#[test]
fn a_change_a_live_window_left_is_finished_once_the_window_stops() {
    let root = Temp::new();
    let (saved, window) = leave_unfinished_save_in(&root, &root.local());
    let mut session = Session::listed(&root);
    session.poll();
    assert_eq!(session.said("is in progress in another drawbar window"), 1);
    drop(window);
    session.settle();
    session.poll();
    assert!(session.bench.browser.asking().is_none(), "nothing is asked");
    assert!(root.read("Grand.ne5p") == saved, "the save is finished");
}

impl Session {
    /// Let a minute pass, and read the library again where the store asks to.
    fn a_minute_later(&mut self) {
        self.at(60.0);
    }

    /// Let the clock reach `seconds`, and read the library again where the store asks
    /// to.
    fn at(&mut self, seconds: f64) {
        let later = eframe::egui::RawInput {
            time: Some(seconds),
            ..Default::default()
        };
        crate::testing::run(&self.bench.ctx, later, |_| {});
        self.poll();
        while self.store.scanning() {
            assert!(self.next(), "the library is read again");
        }
        self.poll();
    }
}

/// A save another install's drawbar left unfinished, as on a computer that syncs the
/// folder, is not settled behind the user's back: once it has stood a while, since that
/// drawbar may be making it still, drawbar asks, and Finish completes it.
#[test]
fn a_change_another_install_left_unfinished_is_asked_about() {
    let root = Temp::new();
    let saved = leave_unfinished_save(&root);
    let mut session = Session::listed(&root);
    session.poll();
    assert!(
        session.bench.browser.asking().is_none(),
        "nothing is asked while the change may be in progress"
    );
    session.a_minute_later();
    let (title, answers) = session.bench.browser.asking().expect("a question is asked");
    assert_eq!(title, "Another drawbar left “Save” unfinished");
    assert_eq!(answers, ["Later", "Roll back", "Leave as is", "Finish"]);
    for act in session.bench.browser.answer("Finish") {
        let crate::browser::Act::Settle(orphan, how) = act else {
            panic!("{act:?} settles nothing");
        };
        session.store.settle_unfinished(orphan, how);
    }
    session.decided();
    assert!(root.read("Grand.ne5p") == saved, "the save is finished");
}

/// A save of drawbar's own that can no longer be finished, since its new bytes are gone,
/// leaves the library writable: drawbar asks whether to roll it back or leave it, and
/// Roll back puts the old bytes back.
#[test]
fn a_save_that_can_no_longer_be_finished_is_asked_about_and_rolls_back() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let old = root.read("untitled.ne5p");
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "untitled.ne5p")));
    let log = &mut session.bench.log;
    session
        .bench
        .workspace
        .replace_bytes(id, with_gain(&old, "96"), Cause::User, log);
    session.bench.workspace.mark_saved(id);
    session.sync();
    let writers = root.at(".drawbar/library/writers.2");
    let writer = fs::read_dir(&writers).unwrap().next().unwrap().unwrap();
    for staged in fs::read_dir(writer.path().join("tmp")).unwrap() {
        fs::remove_file(staged.unwrap().path()).unwrap();
    }

    session.make_tag("Sunday");
    assert_eq!(
        session.store.read_only(),
        None,
        "the library stays writable"
    );
    assert_eq!(session.tag_names(), ["Sunday"], "the next change is made");
    assert_eq!(
        session.said("Undo and Redo no longer reach earlier library changes or edits beyond them."),
        1
    );
    session.settle();
    assert_eq!(
        session.said("Finished saving"),
        0,
        "the save was not finished"
    );
    assert!(
        session.bench.workspace.get(id).unwrap().is_unsaved(),
        "the edit is kept"
    );
    session.a_minute_later();
    let (title, answers) = session.bench.browser.asking().expect("a question is asked");
    assert_eq!(title, "drawbar could not finish “Save”");
    assert_eq!(answers, ["Later", "Leave as is", "Roll back"]);
    for act in session.bench.browser.answer("Roll back") {
        let crate::browser::Act::Settle(orphan, how) = act else {
            panic!("{act:?} settles nothing");
        };
        session.store.settle_unfinished(orphan, how);
    }
    session.decided();
    assert_eq!(root.read("untitled.ne5p"), old, "the old bytes are back");
}

/// The same, where that save was the session's first change: drawbar still says Undo
/// began again, and never that the save was finished.
#[test]
fn a_first_save_that_can_no_longer_be_finished_is_not_said_to_be_finished() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("Grand.ne5p"), &program).unwrap();
    let mut session = Session::listed(&root);
    let id = session.named("Grand.ne5p");
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "Grand.ne5p")));
    let log = &mut session.bench.log;
    session
        .bench
        .workspace
        .replace_bytes(id, with_gain(&program, "96"), Cause::User, log);
    session.bench.workspace.mark_saved(id);
    session.sync();
    let writers = root.at(".drawbar/library/writers.2");
    let writer = fs::read_dir(&writers).unwrap().next().unwrap().unwrap();
    for staged in fs::read_dir(writer.path().join("tmp")).unwrap() {
        fs::remove_file(staged.unwrap().path()).unwrap();
    }

    session.make_tag("Sunday");
    session.settle();
    assert_eq!(
        session.said("Undo and Redo no longer reach earlier library changes or edits beyond them."),
        1
    );
    assert_eq!(
        session.said("Finished saving"),
        0,
        "the save was not finished"
    );
    session.a_minute_later();
    let (title, _) = session.bench.browser.asking().expect("a question is asked");
    assert_eq!(title, "drawbar could not finish “Save”");
}

/// A folder's rename another drawbar left unfinished, finished or rolled back, moves its
/// files as drawbar's own change: the log says nothing of files changed outside drawbar.
#[test]
fn settling_a_rename_another_drawbar_left_is_no_change_outside() {
    for (how, at) in [("Finish", "Bulk2"), ("Roll back", "Bulk")] {
        let root = Temp::new();
        leave_unfinished_folder_rename(&root);
        let mut session = Session::listed(&root);
        session.a_minute_later();
        let (title, _) = session.bench.browser.asking().expect("a question is asked");
        assert_eq!(title, "Another drawbar left “Rename” unfinished");
        for act in session.bench.browser.answer(how) {
            let crate::browser::Act::Settle(orphan, how) = act else {
                panic!("{act:?} settles nothing");
            };
            session.store.settle_unfinished(orphan, how);
        }
        session.decided();
        session.settle();
        assert_eq!(root.names(at), ["a.ne5p", "b.ne5p"], "{how}");
        let said: Vec<&str> = session
            .bench
            .log
            .iter()
            .map(|entry| entry.text.as_str())
            .collect();
        assert_eq!(session.said("utside drawbar"), 0, "{how}: {said:?}");
    }
}

/// A change whose paths keep moving between reads is being carried out still, however
/// long it takes, and is asked about only once two reads a while apart find it still.
#[test]
fn a_change_whose_paths_move_is_asked_about_only_once_they_stand() {
    let root = Temp::new();
    leave_unfinished_save(&root);
    let mut session = Session::listed(&root);
    session.poll();
    fs::write(root.at("Grand.ne5p"), b"more of the copy").unwrap();
    session.a_minute_later();
    assert!(session.bench.browser.asking().is_none(), "it moved");
    session.at(120.0);
    let (title, _) = session.bench.browser.asking().expect("it stood");
    assert_eq!(title, "Another drawbar left “Save” unfinished");
}

/// A change another install's drawbar finishes before it has stood a while is never
/// asked about: it was in progress.
#[test]
fn a_change_another_install_finishes_soon_is_not_asked_about() {
    let root = Temp::new();
    leave_unfinished_save(&root);
    let mut session = Session::listed(&root);
    session.poll();
    let writers = root.at(".drawbar/library/writers.2");
    for writer in fs::read_dir(writers).unwrap() {
        let pending = writer.unwrap().path().join("pending");
        for record in fs::read_dir(pending).into_iter().flatten() {
            fs::remove_file(record.unwrap().path()).unwrap();
        }
    }
    session.a_minute_later();
    assert!(session.bench.browser.asking().is_none());
}

fn path(text: &str) -> LibPath {
    LibPath::parse(text).unwrap()
}

#[test]
fn a_record_that_does_not_read_is_left_alone_and_said_so() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    first.create();
    first.close();
    let writers = root.at(".drawbar/library/writers.2");
    let other = writers.join("0123456789abcdef0123456789abcdef");
    fs::create_dir_all(other.join("pending")).unwrap();
    fs::write(
        other.join("pending/fedcba9876543210fedcba9876543210.json"),
        b"{\"not\":\"a record\"}",
    )
    .unwrap();

    let second = Session::listed(&root);
    assert_eq!(
        second
            .bench
            .log
            .levels("1 unfinished change by another drawbar could not be read."),
        [Level::Warn],
        "{:?}",
        second
            .bench
            .log
            .iter()
            .map(|entry| entry.text.clone())
            .collect::<Vec<_>>()
    );
}

impl Session {
    /// Open the library as another install would, with its own state at `local`.
    fn elsewhere(root: &Temp, local: &Temp) -> Session {
        let bench = Bench::new();
        let backend = Backend::start(&bench.ctx, root.0.clone(), local.0.clone());
        let mut session = Session {
            store: Store::start(backend),
            timeline: Timeline::default(),
            bench,
        };
        session.opened();
        session
    }
}

/// Two drawbars on `root`, the second with its own state at `local`, that each tagged
/// Grand.ne5p before either saw the other's tag, as while a sync is paused.
fn tagged_unseen(root: &Temp, local: &Temp) -> (Session, Session) {
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut here = Session::listed(root);
    let mut there = Session::elsewhere(root, local);
    let grand = here.named("Grand.ne5p");
    here.tag(&[grand], "Live");
    let grand = there.named("Grand.ne5p");
    unseen(root, || {
        there.tag(&[grand], "Studio");
    });
    (here, there)
}

/// Run `write` while the log of the one drawbar that has written to the library in
/// `root` is out of the folder, as while a sync is paused.
pub(super) fn unseen(root: &Temp, write: impl FnOnce()) {
    let writers = root.at(".drawbar/library/writers.2");
    let wrote = fs::read_dir(&writers).unwrap().next().unwrap();
    let wrote = wrote.unwrap().path();
    let held = Temp::new();
    fs::rename(&wrote, held.at("writer")).unwrap();
    write();
    fs::rename(held.at("writer"), &wrote).unwrap();
}

/// Two drawbars that each tag a file nothing was said about, before either sees the
/// other's tag, show the file wearing both tags once each reads the other's, and show
/// no sound as missing or lost.
#[test]
fn a_file_two_drawbars_tag_unseen_wears_both_tags_once_each_reads_the_other() {
    let root = Temp::new();
    let other = Temp::new();
    let (mut here, mut there) = tagged_unseen(&root, &other);

    here.refresh();
    there.refresh();
    for session in [&here, &there] {
        assert_eq!(tagged(session), [wears("Grand.ne5p", &["Live", "Studio"])]);
        let folders = &session.bench.browser.folders;
        assert!(folders.missing.is_empty(), "{:?}", folders.missing);
        assert!(folders.lost().is_empty());
    }
}

/// The drawbar that joins the entities two drawbars made of one file says so in the
/// activity log, naming the file, and the other, which only reads the join, does not.
#[test]
fn the_drawbar_that_joins_the_tags_of_one_file_logs_it() {
    let root = Temp::new();
    let other = Temp::new();
    let (mut here, mut there) = tagged_unseen(&root, &other);

    here.refresh();
    there.refresh();
    let line = "Two sets of tags on “Grand.ne5p” were joined.";
    assert_eq!(
        here.bench.log.levels(line),
        [Level::Info],
        "the drawbar that joined them"
    );
    assert_eq!(there.said(line), 0, "the drawbar that read the join");
}

/// A file gone outside drawbar whose contents two files now hold is said once, however
/// often the library is looked at again.
#[test]
fn a_file_two_files_could_each_be_is_told_once() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    let grand = session.named("Grand.ne5p");
    session.tag(&[grand], "Gig");
    fs::copy(root.at("Grand.ne5p"), root.at("Left.ne5p")).unwrap();
    fs::rename(root.at("Grand.ne5p"), root.at("Right.ne5p")).unwrap();
    session.settle();
    session.settle();
    assert_eq!(
        session.said("“Left.ne5p” and “Right.ne5p” may have lost their tags."),
        1
    );
}

/// An unsaved edit kept of a file by its path comes back though another drawbar made
/// the file an entity since, and is kept by the entity from then on.
#[test]
fn an_edit_kept_by_path_comes_back_once_its_file_is_an_entity() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut first = Session::open(&root);
    let grand = first.named("Grand.ne5p");
    let edited = first.edit(grand, "12");
    first.close();
    let other = Temp::new();
    let mut theirs = Session::elsewhere(&root, &other);
    let grand = theirs.named("Grand.ne5p");
    theirs.tag(&[grand], "Sunday");
    theirs.close();

    let mut again = Session::open(&root);
    let grand = again.named("Grand.ne5p");
    assert!(again.bytes(grand) == edited, "the edit is back");
    assert_eq!(tagged(&again), [wears("Grand.ne5p", &["Sunday"])]);
    again.autosave();
    again.close();
    let last = Session::open(&root);
    let grand = last.named("Grand.ne5p");
    assert!(last.bytes(grand) == edited);
    assert_eq!(last.said("has the unsaved edit it had"), 1, "kept once");
}

/// A tagged file deleted outside drawbar and saved back from drawbar is its entity's
/// file again: its tags stay with it.
#[test]
fn a_tagged_file_saved_back_keeps_its_tags() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    let grand = session.named("Grand.ne5p");
    session.tag(&[grand], "Sunday");
    fs::remove_file(root.at("Grand.ne5p")).unwrap();
    session.refocus();
    assert!(session.bench.browser.folders.missing.contains(&grand));
    session.edit(grand, "12");
    session.bench.workspace.mark_saved(grand);
    session.sync();
    let listed: Vec<u64> = session
        .bench
        .workspace
        .listed()
        .map(|entity| entity.id)
        .collect();
    assert_eq!(listed, [grand], "one asset, and its file is back");
    assert_eq!(tagged(&session), [wears("Grand.ne5p", &["Sunday"])]);
    assert!(!session.bench.browser.folders.missing.contains(&grand));
    session.close();

    let again = Session::listed(&root);
    assert_eq!(tagged(&again), [wears("Grand.ne5p", &["Sunday"])]);
    assert!(
        again.bench.browser.folders.lost().is_empty(),
        "nothing is lost"
    );
}

/// A save asked for behind a rename waits for the rename's answer: where the rename is
/// refused, as onto a file holding the same bytes, the save writes the file where it
/// still is, and the other file is left as it was.
#[test]
fn a_save_behind_a_refused_rename_writes_the_file_where_it_is() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("a.ne5p"), &program).unwrap();
    fs::write(root.at("b.ne5p"), &program).unwrap();
    let mut session = Session::open(&root);
    let a = session.named("a.ne5p");
    session.place_at(a, "b.ne5p");
    let edited = session.edit(a, "12");
    session.bench.workspace.mark_saved(a);
    while !session.settled() {
        assert!(session.next(), "the library answered");
    }

    assert!(
        root.read("b.ne5p") == program,
        "the other file is left as it was"
    );
    assert!(
        root.read("a.ne5p") == edited,
        "the save landed where the file is"
    );
}

/// The library in `root` with an asset tagged “New”, open in two sessions that write as
/// one writer, as a copied install does: the first tags it “Here”, the second “There”,
/// and each has read what the other did. Each branch of the writer's history shows as
/// changes kept apart. Returns the sessions, the asset's id in each, and the copy.
fn forked(root: &Temp) -> (Session, Session, u64, u64, Temp) {
    let mut first = Session::open(root);
    let id = first.create();
    first.sync();
    first.tag(&[id], "New");
    first.close();
    let copy = Temp::new();
    copy_tree(&root.local(), &copy.0);
    let mut here = Session::open(root);
    let mut there = Session::open_at(root, &copy.0);
    let (at_here, at_there) = (here.only(), there.only());
    here.tag(&[at_here], "Here");
    there.tag(&[at_there], "There");
    here.settle();
    there.settle();
    (here, there, at_here, at_there, copy)
}

impl Session {
    /// The run kept apart that holds a change described as `said` says.
    fn kept(&self, said: &str) -> crate::folders::Kept {
        let kept = self.bench.browser.folders.kept().iter();
        let mut found = kept.filter(|kept| kept.rows.iter().any(|row| row.said.contains(said)));
        found
            .next()
            .cloned()
            .unwrap_or_else(|| panic!("{said:?} in {:?}", self.bench.browser.folders.kept()))
    }

    fn take_kept(&mut self, run: toshokan::log::Run, changes: Vec<KeptKey>) {
        self.store.take_kept(run, changes);
        self.decided();
    }

    /// Dismiss `run` as Kept apart does: asked first, then dismissed.
    fn dismiss_kept(&mut self, run: toshokan::log::Run) {
        self.bench.browser.ask_dismiss_kept(run);
        let acts = self.bench.browser.answer("Dismiss");
        assert!(
            matches!(&acts[..], [crate::browser::Act::DismissKept(asked)] if **asked == run),
            "{acts:?}"
        );
        self.store.dismiss_kept(run);
        self.decided();
    }
}

/// Two sessions writing as one writer fork its history: each branch shows as changes
/// kept apart, merged into neither, and the log says so once.
#[test]
fn a_forked_writers_branches_show_as_changes_kept_apart() {
    let root = Temp::new();
    let (here, there, at_here, at_there, _copy) = forked(&root);
    for (session, id) in [(&here, at_here), (&there, at_there)] {
        let kept = session.bench.browser.folders.kept();
        assert_eq!(kept.len(), 2, "one per branch: {kept:?}");
        assert!(kept.iter().all(|kept| kept.kind == KeptKind::Run));
        assert_eq!(session.worn(id), ["New"], "neither branch is merged");
        assert_eq!(session.said("kept apart from the library"), 1);
    }
    let kept = here.kept("gains the tag “Here”");
    let mut said: Vec<&str> = kept.rows.iter().map(|row| row.said.as_str()).collect();
    said.sort();
    assert_eq!(said, ["“untitled” gains the tag “Here”"]);
    let row = kept.rows.iter().find(|row| row.id.is_some()).unwrap();
    assert_eq!(row.id, Some(at_here));
    assert!(row.takes);
    assert!(kept.title.starts_with("Another drawbar"), "{}", kept.title);
}

#[test]
fn a_change_kept_apart_is_taken_and_undone() {
    let root = Temp::new();
    let (mut here, _there, at_here, _, _copy) = forked(&root);
    let kept = here.kept("gains the tag “Here”");
    let row = kept
        .rows
        .iter()
        .find(|row| row.id == Some(at_here))
        .unwrap();
    here.take_kept(kept.run, vec![row.key.clone()]);
    assert_eq!(here.worn(at_here), ["Here", "New"]);
    here.undo();
    assert_eq!(here.worn(at_here), ["New"], "undone");
}

#[test]
fn taking_one_tag_kept_apart_takes_no_other_tag_on_that_asset() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    first.create();
    first.sync();
    first.close();
    let copy = Temp::new();
    copy_tree(&root.local(), &copy.0);
    let mut here = Session::open(&root);
    let mut there = Session::open_at(&root, &copy.0);
    let (at_here, at_there) = (here.only(), there.only());
    here.tag(&[at_here], "Here");
    there.tag(&[at_there], "Live");
    there.tag(&[at_there], "Gig");
    here.settle();
    let kept = here.kept("gains the tag “Live”");
    let row = kept.rows.iter().find(|row| row.said.contains("“Live”"));
    here.take_kept(kept.run, vec![row.unwrap().key.clone()]);
    assert_eq!(here.worn(at_here), ["Live"], "neither branch is merged");
}

#[test]
fn a_change_to_an_asset_a_branch_made_is_taken_with_the_asset() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    first.create();
    first.sync();
    first.close();
    let copy = Temp::new();
    copy_tree(&root.local(), &copy.0);
    let mut here = Session::open(&root);
    let mut there = Session::open_at(&root, &copy.0);
    here.tag(&[here.only()], "Here");
    there.create();
    there.sync();
    here.settle();
    let kept = here.kept("where it came from changes");
    let row = kept
        .rows
        .iter()
        .find(|row| row.said.contains("where it came from changes"));
    here.take_kept(kept.run, vec![row.unwrap().key.clone()]);
    assert_eq!(here.said(" failed: "), 0);
    let left = here.bench.browser.folders.kept().iter();
    let left = left.filter(|left| left.run == kept.run);
    assert!(
        left.flat_map(|left| &left.rows).next().is_none(),
        "the asset is made at its file: {:?}",
        here.bench.browser.folders.kept()
    );
}

/// Two copies of one install's data, each tagging `Live/Grand.ne5p` before either
/// reads the other, then the one at `root` tagging it “Later”: each branch's change is
/// kept apart, and the library has since recorded the file as an asset of its own.
/// Returns that session, and the asset.
fn forked_over_one_file(root: &Temp) -> (Session, u64) {
    mixed(root);
    let mut first = Session::open(root);
    let organ = first.named("Organ.ne5p");
    first.tag(&[organ], "New");
    first.close();
    let copy = Temp::new();
    copy_tree(&root.local(), &copy.0);
    let mut here = Session::open(root);
    let mut there = Session::open_at(root, &copy.0);
    here.tag(&[here.named("Grand.ne5p")], "Here");
    there.tag(&[there.named("Grand.ne5p")], "There");
    here.settle();
    let grand = here.named("Grand.ne5p");
    here.tag(&[grand], "Later");
    (here, grand)
}

/// A branch's change to a file the library has since recorded as an asset of its own is
/// listed and taken as a change to that asset, and once taken nothing of it is left.
#[test]
fn a_branchs_change_to_a_file_the_library_recorded_since_is_taken_onto_its_asset() {
    let root = Temp::new();
    let (mut here, grand) = forked_over_one_file(&root);
    let theirs = here.kept("gains the tag “There”");
    assert_eq!(
        theirs
            .rows
            .iter()
            .map(|row| row.said.as_str())
            .collect::<Vec<_>>(),
        ["“Grand” gains the tag “There”"]
    );
    here.take_kept(theirs.run, Vec::new());
    assert_eq!(here.said(" failed: "), 0);
    assert_eq!(here.worn(grand), ["Later", "There"]);
    let mut left = here.bench.browser.folders.kept().iter();
    let left = left.find(|left| left.run == theirs.run);
    let left = left.expect("the run stays until it is dismissed");
    assert_eq!(left.rows, Vec::new(), "nothing left to review");
}

/// A change to an asset that only a dismissed branch made is not listed, since nothing
/// could take it; the tag it made still is.
#[test]
fn a_change_to_an_asset_only_a_dismissed_branch_made_is_not_listed() {
    let root = Temp::new();
    let (mut here, _) = forked_over_one_file(&root);
    let theirs = here.kept("gains the tag “There”").run;
    let ours = here.kept("gains the tag “Here”").run;
    here.dismiss_kept(ours);
    let mut left = here.bench.browser.folders.kept().iter();
    let left = left.find(|left| left.run == theirs);
    let left = left.expect("the run stays until it is dismissed");
    let said: Vec<&str> = left.rows.iter().map(|row| row.said.as_str()).collect();
    assert_eq!(said, ["Made the tag “There”"]);
}

/// Taking all of a run's changes makes each, and dismissing a run leaves it shown to no
/// reader again.
#[test]
fn changes_kept_apart_are_taken_whole_or_dismissed_for_every_reader() {
    let root = Temp::new();
    let (mut here, mut there, at_here, at_there, _copy) = forked(&root);
    let theirs = here.kept("gains the tag “There”");
    here.take_kept(theirs.run, Vec::new());
    assert_eq!(here.worn(at_here), ["New", "There"]);
    let ours = here.kept("gains the tag “Here”");
    here.dismiss_kept(ours.run);
    assert!(
        !here
            .bench
            .browser
            .folders
            .kept()
            .iter()
            .any(|kept| kept.run == ours.run),
        "dismissed"
    );
    there.settle();
    assert!(
        !there
            .bench
            .browser
            .folders
            .kept()
            .iter()
            .any(|kept| kept.run == ours.run),
        "dismissed for the other reader too"
    );
    assert_eq!(there.worn(at_there), ["New", "There"]);
}

/// Another drawbar's session that tagged Grand.ne5p “Sunday” and closed, then tagged it
/// “Monday”, with the snapshot the first session left moved away as a sync that has not
/// brought it yet would leave it. Returns where the snapshot is and where it was moved.
fn snapshot_not_brought(root: &Temp, held: &Temp) -> (std::path::PathBuf, std::path::PathBuf) {
    let other = Temp::new();
    let mut theirs = Session::elsewhere(root, &other);
    let grand = theirs.named("Grand.ne5p");
    theirs.tag(&[grand], "Sunday");
    theirs.close();
    let mut theirs = Session::elsewhere(root, &other);
    let grand = theirs.named("Grand.ne5p");
    theirs.tag(&[grand], "Monday");
    theirs.settle();
    snapshot_moved_away(root, held)
}

/// Move the snapshot a closed session left in `root` to `held`, as a sync that has not
/// brought it yet would leave it. Returns where it is and where it was moved.
fn snapshot_moved_away(root: &Temp, held: &Temp) -> (std::path::PathBuf, std::path::PathBuf) {
    let writers = fs::read_dir(root.at(".drawbar/library/writers.2")).unwrap();
    let files = writers.flat_map(|writer| fs::read_dir(writer.unwrap().path()).unwrap());
    let snapshot = files
        .map(|entry| entry.unwrap().path())
        .find(|file| file.extension().is_some_and(|ext| ext == "json"))
        .expect("the snapshot the first session left");
    let away = held.0.join("snapshot.json");
    fs::rename(&snapshot, &away).unwrap();
    (snapshot, away)
}

/// What another drawbar logged after a part of its history the folder does not hold yet
/// waits apart, to take or leave, and is merged once that part arrives.
#[test]
fn changes_after_history_a_sync_has_not_brought_wait_apart_until_it_does() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut ours = Session::listed(&root);
    let grand = ours.named("Grand.ne5p");
    ours.tag(&[grand], "Made");
    let held = Temp::new();
    let (snapshot, away) = snapshot_not_brought(&root, &held);

    ours.refresh();
    let kept = ours.kept("gains the tag “Monday”");
    assert_eq!(kept.kind, KeptKind::Gap);
    assert_eq!(crate::browser::kept::offers(&kept), (true, false));
    assert_eq!(tagged(&ours), [wears("Grand.ne5p", &["Made"])]);

    fs::rename(&away, &snapshot).unwrap();
    ours.settle();
    assert_eq!(ours.bench.browser.folders.kept(), Vec::new(), "merged");
    assert_eq!(
        tagged(&ours),
        [wears("Grand.ne5p", &["Made", "Monday", "Sunday"])]
    );
}

/// A change logged after the part of another drawbar's history that recorded its asset
/// is not kept apart while that part has not arrived, since nothing could take it, and
/// is merged once it does.
#[test]
fn changes_to_an_asset_whose_record_a_sync_has_not_brought_are_not_listed() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let held = Temp::new();
    let (snapshot, away) = snapshot_not_brought(&root, &held);

    let mut ours = Session::listed(&root);
    assert_eq!(ours.bench.browser.folders.kept(), Vec::new());
    assert_eq!(tagged(&ours), Vec::<(String, Vec<String>)>::new());

    fs::rename(&away, &snapshot).unwrap();
    ours.settle();
    assert_eq!(tagged(&ours), [wears("Grand.ne5p", &["Monday", "Sunday"])]);
}

/// A run kept apart says how many changes it holds, and once its every change is taken
/// it offers only to be dismissed.
#[test]
fn a_run_kept_apart_counts_its_changes_and_offers_dismissal_once_nothing_is_left() {
    let root = Temp::new();
    let (mut here, _there, _, _, _copy) = forked(&root);
    let theirs = here.kept("gains the tag “There”");
    assert!(
        theirs
            .title
            .starts_with("Another drawbar made 1 change on a branch of its own"),
        "{}",
        theirs.title
    );
    here.take_kept(theirs.run, Vec::new());
    let left = here
        .bench
        .browser
        .folders
        .kept()
        .iter()
        .find(|kept| kept.run == theirs.run)
        .cloned()
        .expect("the run stays until it is dismissed");
    assert_eq!(left.rows, Vec::new(), "nothing left to review");
    assert_eq!(crate::browser::kept::offers(&left), (true, true));
    here.dismiss_kept(left.run);
    assert!(!here
        .bench
        .browser
        .folders
        .kept()
        .iter()
        .any(|kept| kept.run == left.run));
}

impl Session {
    /// Take the tag `name` off the one asset the library lists, and wait until the
    /// library has committed it.
    fn untag_only(&mut self, name: &str) {
        let tags = self.bench.browser.tags.all();
        let tag = tags.iter().find(|tag| tag.name == name).expect(name).id;
        let ids = vec![self.only()];
        self.bench
            .act(vec![crate::browser::Act::Untag { ids, tag }]);
        self.decided();
    }
}

/// A copied install's branch that compacted past the tag it took off shows that change
/// whatever the library holds; once another drawbar deletes the asset, dismissing each
/// card leaves Kept apart empty.
#[test]
fn changes_kept_apart_to_an_asset_deleted_since_go_once_dismissed() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    let id = first.create();
    first.sync();
    first.tag(&[id], "Live");
    first.close();
    let copy = Temp::new();
    copy_tree(&root.local(), &copy.0);
    let mut here = Session::open(&root);
    let mut there = Session::open_at(&root, &copy.0);
    here.untag_only("Live");
    here.tag(&[here.only()], "Live");
    here.untag_only("Live");
    here.close();
    there.untag_only("Live");
    there.close();
    let mut other = Session::elsewhere(&root, &Temp::new());
    let kept = other.bench.browser.folders.kept();
    let mut rows = kept.iter().flat_map(|kept| &kept.rows);
    assert!(
        rows.any(|row| row.forgotten),
        "a change only taking settles: {kept:?}"
    );
    other
        .bench
        .act(vec![crate::browser::Act::Remove(other.only())]);
    other.decided();
    other.close();

    let mut reader = Session::elsewhere(&root, &Temp::new());
    let runs: Vec<toshokan::log::Run> = reader
        .bench
        .browser
        .folders
        .kept()
        .iter()
        .map(|kept| kept.run)
        .collect();
    assert!(!runs.is_empty(), "the branches are kept apart");
    for run in runs {
        reader.dismiss_kept(run);
    }
    assert_eq!(reader.bench.browser.folders.kept(), Vec::new());
}

/// A branch that deleted an asset and undid it, then compacted, can bring the asset back
/// only as a change kept apart. While the asset's file is gone that change is not listed,
/// since taking it would leave an asset with no file, listed nowhere, and each card goes
/// once dismissed.
#[test]
fn an_asset_a_branch_brought_back_is_not_offered_while_its_file_is_gone() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    let id = first.create();
    first.sync();
    first.tag(&[id], "Live");
    let file = root.at(&first.path(id).unwrap());
    first.close();
    let copy = Temp::new();
    copy_tree(&root.local(), &copy.0);
    let mut here = Session::open(&root);
    let mut there = Session::open_at(&root, &copy.0);
    let at_here = here.only();
    here.bench.act(vec![crate::browser::Act::Remove(at_here)]);
    here.decided();
    here.undo();
    here.untag_only("Live");
    here.close();
    there.untag_only("Live");
    there.close();
    let seen = Session::elsewhere(&root, &Temp::new());
    let rows = |session: &Session| -> Vec<String> {
        let kept = session.bench.browser.folders.kept().iter();
        kept.flat_map(|kept| &kept.rows)
            .map(|row| row.said.clone())
            .collect()
    };
    assert!(
        rows(&seen).iter().any(|said| said.ends_with("is made")),
        "{:?}",
        rows(&seen)
    );
    seen.close();
    fs::remove_file(&file).unwrap();

    let mut reader = Session::elsewhere(&root, &Temp::new());
    assert_eq!(rows(&reader), Vec::<String>::new());
    let runs: Vec<toshokan::log::Run> = reader
        .bench
        .browser
        .folders
        .kept()
        .iter()
        .map(|kept| kept.run)
        .collect();
    for run in runs {
        reader.dismiss_kept(run);
    }
    assert_eq!(reader.bench.browser.folders.kept(), Vec::new());
}

impl Session {
    /// Rename the one asset the library lists, and wait until the disk has it.
    fn rename_only(&mut self, name: &str) {
        let id = self.only();
        let name = name.to_string();
        self.bench
            .act(vec![crate::browser::Act::RenameLocal { id, name }]);
        self.sync();
    }
}

/// A forgotten file change that names where the asset already is stays listed, and
/// taking it leaves nothing kept apart.
#[test]
fn a_forgotten_file_change_naming_where_the_asset_is_is_listed_and_taken() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    let id = first.create();
    first.sync();
    let name = first.path(id).unwrap();
    let name = name.strip_suffix(".ne5p").unwrap().to_string();
    first.close();
    let copy = Temp::new();
    copy_tree(&root.local(), &copy.0);
    let mut other = Session::elsewhere(&root, &Temp::new());
    let mut here = Session::open(&root);
    let mut there = Session::open_at(&root, &copy.0);
    here.rename_only("Here");
    here.rename_only(&name);
    here.close();
    other.refresh();
    other.rename_only("Other");
    other.undo();
    other.sync();
    there.rename_only("There");
    there.rename_only(&name);
    there.close();

    let mut reader = Session::elsewhere(&root, &Temp::new());
    let runs: Vec<toshokan::log::Run> = reader
        .bench
        .browser
        .folders
        .kept()
        .iter()
        .map(|kept| kept.run)
        .collect();
    for run in runs {
        reader.dismiss_kept(run);
    }
    let kept = reader.bench.browser.folders.kept().to_vec();
    let offers: Vec<_> = kept.iter().map(crate::browser::kept::offers).collect();
    assert_eq!(offers, [(true, false)], "dismissed already: {kept:?}");
    let forgotten = kept
        .iter()
        .flat_map(|kept| kept.rows.iter().map(move |row| (kept.run, row)));
    let forgotten: Vec<_> = forgotten.filter(|(_, row)| row.forgotten).collect();
    let said: Vec<&str> = forgotten.iter().map(|(_, row)| row.said.as_str()).collect();
    assert_eq!(said, ["“untitled” is at “untitled”"], "{kept:?}");
    for (run, row) in forgotten {
        reader.take_kept(run, vec![row.key.clone()]);
    }
    assert_eq!(reader.bench.browser.folders.kept(), Vec::new());
}

/// A file a branch kept apart renamed is listed only while the asset's file is elsewhere,
/// is taken as one change, and a take of it while the file is gone is refused, saying so
/// in the user's words.
#[test]
fn a_file_a_branch_kept_apart_renamed_is_taken_where_the_folder_holds_it() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    let id = first.create();
    first.sync();
    first.close();
    let copy = Temp::new();
    copy_tree(&root.local(), &copy.0);
    let mut here = Session::open(&root);
    let mut there = Session::open_at(&root, &copy.0);
    let (at_here, at_there) = (here.only(), there.only());
    assert_eq!(at_here, id);
    here.tag(&[at_here], "Here");
    there.bench.act(vec![crate::browser::Act::RenameLocal {
        id: at_there,
        name: "Upright".to_string(),
    }]);
    there.sync();
    there.settle();
    here.settle();
    let moves = |s: &Session| {
        let kept = s.bench.browser.folders.kept().iter();
        let mut rows = kept.flat_map(|kept| kept.rows.iter().map(move |row| (kept.run, row)));
        rows.find(|(_, row)| row.said.contains(" is at ") || row.said.contains(" moves to "))
            .map(|(run, row)| (run, row.key.clone(), row.said.clone()))
    };
    assert_eq!(
        moves(&here),
        None,
        "the file is already where the branch put it"
    );

    let gone = Temp::new();
    fs::rename(root.at("Upright.ne5p"), gone.0.join("Upright.ne5p")).unwrap();
    here.settle();
    let (run, key, said) = moves(&here).expect("the file the branch names");
    assert_eq!(said, "“Upright” is at “Upright”");
    here.take_kept(run, vec![key.clone()]);
    assert_eq!(
        here.said("failed: the file at Upright.ne5p cannot be taken: no file is there"),
        1
    );

    fs::rename(gone.0.join("Upright.ne5p"), root.at("Upright.ne5p")).unwrap();
    here.settle();
    here.take_kept(run, vec![key]);
    assert_eq!(moves(&here), None, "taken");
    let ours = here.kept("gains the tag “Here”");
    here.take_kept(ours.run, Vec::new());
    assert_eq!(
        here.worn(here.named("Upright.ne5p")),
        ["Here"],
        "the file is the entity's again"
    );
}

/// Each session whose history another copy of the install's data also continued says,
/// once, that it goes on with a history of its own.
#[test]
fn a_session_whose_history_forked_says_it_goes_on_with_its_own() {
    let root = Temp::new();
    let (mut here, mut there, _, _, _copy) = forked(&root);
    for session in [&mut here, &mut there] {
        session.settle();
        assert_eq!(
            session.said(
                "This library was changed elsewhere, so Undo and Redo no longer reach earlier \
                 library changes or edits beyond them. See Kept apart."
            ),
            1
        );
    }
}

/// An unsaved edit an earlier session kept, of a file that goes before drawbar reads it,
/// stays kept for when the file is back.
#[test]
fn an_edit_waiting_for_its_file_to_be_read_is_kept_when_the_file_goes() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut first = Session::open(&root);
    let grand = first.named("Grand.ne5p");
    let edited = first.edit(grand, "12");
    first.autosave();
    first.close();

    let mut second = Session::listed(&root);
    let away = Temp::new();
    fs::rename(root.at("Grand.ne5p"), away.at("Grand.ne5p")).unwrap();
    second.settle();
    second.autosave();
    assert_eq!(
        second.said("The unsaved edit of “Grand.ne5p” is still kept"),
        1
    );
    second.close();

    fs::rename(away.at("Grand.ne5p"), root.at("Grand.ne5p")).unwrap();
    let third = Session::open(&root);
    let grand = third.named("Grand.ne5p");
    assert!(third.bytes(grand) == edited, "the edit is back");
}

/// An unsaved edit sent to be kept behind a command the library's thread faults on is
/// named as lost when the library is let go, since it was never kept.
#[test]
fn an_edit_sent_to_be_kept_behind_a_fault_is_named_as_lost() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session.edit(id, "96");
    session.store.fault(Fault::Trap);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Full);
    for _ in 0..1000 {
        if session.store.stopped().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(session.store.stopped().is_some(), "the thread stopped");
    let Bench {
        workspace,
        browser,
        queue,
        log,
        ..
    } = &mut session.bench;
    session
        .store
        .close(workspace, browser, queue, &mut session.timeline, log);
    let said = session.said("could not be written, since the library stopped answering");
    assert_eq!(said, 1, "the edit is named");
}

/// An unsaved edit's draft stays while a save of it is in flight, so a save that fails
/// leaves the edit kept for the next session whatever happens next.
#[cfg(unix)]
#[test]
fn a_draft_stays_while_its_save_is_in_flight() {
    use std::os::unix::fs::PermissionsExt;

    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let edited = session.edit(id, "96");
    session.autosave();
    let mode = |mode| fs::set_permissions(&root.0, fs::Permissions::from_mode(mode)).unwrap();
    mode(0o555);
    session.bench.workspace.mark_saved(id);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);
    session.store.sync(workspace, browser, Pass::Full);
    session.settle();
    mode(0o755);
    assert!(session.bench.workspace.get(id).unwrap().is_unsaved());
    let crashed = Temp::new();
    copy_tree(&root.0, &crashed.0);
    copy_tree(&root.local(), &crashed.local());

    let again = Session::open(&crashed);
    let id = again.only();
    assert!(again.bytes(id) == edited, "the edit is back");
}

/// eframe's store holding the texts drawbar 0.10 kept its list of This computer under:
/// its assets, its folders and its tags.
fn kept_before(assets: &str, folders: &str, tags: &str) -> crate::testing::Fake {
    let mut storage = crate::testing::Fake::default();
    for (key, text) in [
        ("drawbar.this_computer", assets),
        ("drawbar.folders", folders),
        ("drawbar.tags", tags),
    ] {
        eframe::Storage::set_string(&mut storage, key, text.to_string());
    }
    storage
}

/// The list `storage` holds.
fn older_list(storage: &dyn eframe::Storage) -> older::List {
    match older::found(storage) {
        older::Found::List(list) => list,
        other => panic!("{other:?}"),
    }
}

/// eframe's store holding a list as drawbar 0.10's `store::save`, `folders.rs` and
/// `tags.rs` wrote it: a program off slot 2:8 named Grand, two assets named Pad in the
/// folder Gig, one with an unsaved edit, an empty folder, and a tag nothing wears.
fn gig_kept() -> (crate::testing::Fake, Vec<u8>, Vec<u8>, Vec<u8>) {
    use base64::prelude::{Engine as _, BASE64_STANDARD};

    let program = Fresh::Program.bytes().unwrap();
    let (soft, edit) = (with_gain(&program, "12"), with_gain(&program, "40"));
    let b64 = |bytes: &[u8]| BASE64_STANDARD.encode(bytes);
    let assets = format!(
        "drawbar 2\n4\n\
         1\tdevice:4:1:7\tGrand\t{program}\n\
         2\tfresh\tPad\t{soft}\t{edit}\n\
         3\tfile:Pad.ne5p\tPad\t{program}\n",
        program = b64(&program),
        soft = b64(&soft),
        edit = b64(&edit),
    );
    let storage = kept_before(
        &assets,
        "drawbar folders 1\nf\t1\tGig\nf\t2\tEmpty\nm\t2\t1\nm\t3\t1\n",
        "drawbar tags 1\nt\t1\tLive\nt\t2\tSoft\nt\t3\tUnworn\nm\t1\t1\nm\t2\t1\nm\t2\t2\n",
    );
    (storage, program, soft, edit)
}

impl Session {
    /// Take in the list `kept` holds, as a frame does, and wait until the library has
    /// answered.
    fn take_in(&mut self, kept: &mut (dyn eframe::Storage + 'static)) {
        let list = older_list(kept);
        let Bench {
            workspace,
            browser,
            log,
            ..
        } = &mut self.bench;
        self.store
            .take_in(&list, Some(kept), workspace, browser, log);
        self.decided();
    }

    /// Whether `list` is the library's to keep now, so its keys may go.
    fn handed_over(&self, list: &older::List) -> bool {
        self.store.handed_over(&list.hash, &self.bench.workspace)
    }
}

/// A session that ends after the take-in lands and before it keeps its unsaved edit
/// leaves the list; the next puts the edit back over the file the take-in made, and
/// lets the list go once it keeps the edit.
#[test]
fn an_unsaved_edit_a_crash_left_unkept_is_put_back_over_its_file() {
    let root = Temp::new();
    let (mut kept, _, soft, edit) = gig_kept();
    let list = older_list(&kept);
    let mut first = Session::open(&root);
    first.take_in(&mut kept);
    let pad = LibPath::parse("Gig/Pad.ne5p").unwrap();
    let placed = older::Record::Placed([(1, pad)].into());
    assert_eq!(older::record(&kept, &list.hash), placed);
    assert!(first.store.has_taken_in(&list.hash));
    assert!(!first.handed_over(&list), "its edit is not kept yet");
    drop(first);

    let mut again = Session::open(&root);
    again.take_in(&mut kept);
    assert_eq!(
        root.names("Gig"),
        ["Pad 2.ne5p", "Pad.ne5p"],
        "nothing made again"
    );
    assert_eq!(root.read("Gig/Pad.ne5p"), soft);
    let pad = again.named("Pad.ne5p");
    assert!(again.bench.workspace.get(pad).unwrap().is_unsaved());
    assert!(again.bytes(pad) == edit, "the edit is back over its file");
    assert!(!again.handed_over(&list), "not until the edit is kept");
    again.sync();
    assert!(again.handed_over(&list));
    drop(again);

    let last = Session::open(&root);
    let pad = last.named("Pad.ne5p");
    assert!(last.bytes(pad) == edit, "kept as any unsaved edit is");
}

/// A file the take-in made that something outside drawbar changed before its unsaved
/// edit was kept asks, as for any edit whose file changed since, rather than putting the
/// edit back as though nothing had.
#[test]
fn an_unsaved_edit_a_crash_left_unkept_over_a_file_changed_since_asks() {
    let root = Temp::new();
    let (mut kept, program, ..) = gig_kept();
    let mut first = Session::open(&root);
    first.take_in(&mut kept);
    drop(first);
    fs::write(root.at("Gig/Pad.ne5p"), with_gain(&program, "99")).unwrap();

    let mut again = Session::open(&root);
    again.take_in(&mut kept);
    let (title, _) = again.bench.browser.asking().expect("a question");
    assert_eq!(title, "“Pad.ne5p” has changed");
}

#[test]
fn a_draft_that_fails_keeps_the_list_until_one_lands() {
    let root = Temp::new();
    let (mut kept, ..) = gig_kept();
    let list = older_list(&kept);
    let mut session = Session::open(&root);
    session.take_in(&mut kept);
    session.store.fault(Fault::Refuse(
        |io| matches!(io, toshokan::Io::Create { path, .. } if path.as_str().starts_with("unsaved/")),
    ));
    session.sync();
    assert!(
        session.said("could not be kept for later") > 0,
        "the draft failed"
    );
    assert!(!session.handed_over(&list));
    session.sync();
    assert!(session.handed_over(&list));
}

#[test]
fn an_unsaved_edit_whose_file_is_gone_comes_in_as_a_file_of_its_own() {
    let root = Temp::new();
    let (mut kept, _, _, edit) = gig_kept();
    let list = older_list(&kept);
    let mut first = Session::open(&root);
    first.take_in(&mut kept);
    drop(first);
    fs::remove_file(root.at("Gig/Pad.ne5p")).unwrap();

    let mut again = Session::open(&root);
    again.take_in(&mut kept);
    again.sync();
    assert_eq!(root.names("Gig"), ["Pad 2.ne5p", "Pad 3.ne5p"]);
    assert_eq!(root.read("Gig/Pad 3.ne5p"), edit);
    assert_eq!(
        again.said("its unsaved edit is a file of its own, “Pad 3.ne5p”"),
        1
    );
    assert!(again.handed_over(&list));
}

/// A list a session handed over, whose marker did not stick so that the next launch reads
/// it again, has no edit put back: nothing is brought in again.
#[test]
fn a_list_handed_over_has_no_edit_put_back() {
    let root = Temp::new();
    let (mut kept, _, soft, edit) = gig_kept();
    let list = older_list(&kept);
    let mut first = Session::open(&root);
    first.take_in(&mut kept);
    first.sync();
    assert!(first.handed_over(&list));
    first.close();
    older::let_go(&mut kept, &list.hash);
    eframe::Storage::set_string(&mut kept, "drawbar.taken_in", String::new());

    let mut again = Session::open(&root);
    again.take_in(&mut kept);
    again.sync();
    assert_eq!(
        root.names("Gig"),
        ["Pad 2.ne5p", "Pad.ne5p"],
        "nothing brought in"
    );
    assert_eq!(root.read("Gig/Pad.ne5p"), soft);
    let pad = again.named("Pad.ne5p");
    assert!(
        again.bytes(pad) == edit,
        "the edit kept as any unsaved edit is"
    );
    assert!(again.handed_over(&list));
}

/// The library already holds a file named Grand and a folder named Gig, so what comes in
/// is numbered past them, and the two assets named Pad past each other.
#[test]
fn the_list_an_older_drawbar_kept_comes_in_as_files_with_their_folders_tags_and_origins() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("Grand.ne5p"), &program).unwrap();
    fs::create_dir(root.at("Gig")).unwrap();
    let (mut kept, program, soft, edit) = gig_kept();
    let list = older_list(&kept);
    let mut session = Session::open(&root);
    session.take_in(&mut kept);

    assert_eq!(
        root.names(""),
        [
            ".drawbar",
            "Empty",
            "Gig",
            "Gig 2",
            "Grand 2.ne5p",
            "Grand.ne5p"
        ]
    );
    assert_eq!(root.names("Gig 2"), ["Pad 2.ne5p", "Pad.ne5p"]);
    assert_eq!(root.read("Grand 2.ne5p"), program);
    assert_eq!(root.read("Gig 2/Pad.ne5p"), soft, "the saved bytes");
    assert_eq!(root.read("Gig 2/Pad 2.ne5p"), program);
    let (grand, pad) = (session.named("Grand 2.ne5p"), session.named("Pad.ne5p"));
    assert_eq!(session.worn(grand), ["Live"]);
    assert_eq!(session.worn(pad), ["Live", "Soft"]);
    assert_eq!(session.tag_names(), ["Live", "Soft", "Unworn"]);
    let at = Location { bank: 1, slot: 7 };
    let origin = &session.bench.workspace.get(grand).unwrap().origin;
    assert!(
        matches!(origin, Origin::Device { class: ObjectClass::Program, at: held } if *held == at),
        "the slot it came off"
    );
    assert!(session.bench.workspace.get(pad).unwrap().is_unsaved());
    assert!(session.bytes(pad) == edit, "the edit is held over the file");
    assert_eq!(
        session.said(
            "drawbar brought 3 sounds an earlier version kept into the library, with their \
             tags and folders."
        ),
        1
    );
    assert!(session.store.has_taken_in(&list.hash));
    session.close();

    let again = Session::open(&root);
    let pad = again.named("Pad.ne5p");
    assert!(again.bench.workspace.get(pad).unwrap().is_unsaved());
    assert!(
        again.bytes(pad) == edit,
        "the edit is kept as any unsaved edit is"
    );
    assert_eq!(again.worn(pad), ["Live", "Soft"]);
}

/// Bytes that do not decode come in as they are, as drawbar keeps any file it does not
/// read: `AAEC` is the base64 of 00 01 02.
#[test]
fn bytes_that_do_not_decode_come_in_byte_for_byte() {
    let root = Temp::new();
    let mut kept = kept_before(
        "drawbar 2\n3\n1\tfresh\tBroken.ne5p\tAAEC\n2\tfresh\tJunk\tAAEC\n",
        "",
        "",
    );
    let mut session = Session::open(&root);
    session.take_in(&mut kept);
    assert_eq!(root.read("Broken.ne5p"), [0, 1, 2]);
    assert_eq!(root.read("Junk.bin"), [0, 1, 2]);
}

/// drawbar 0.10 kept any text as a note under the name it was dropped with, and drawbar
/// opens a note only by `.txt`.
#[test]
fn a_note_named_for_a_file_drawbar_does_not_open_comes_in_hidden_under_that_name() {
    let root = Temp::new();
    let mut kept = kept_before(
        "drawbar 2\n2\n1\tfresh\tSet.ne5p.oracle.json\tU2V0IDEK\n",
        "",
        "",
    );
    let list = older_list(&kept);
    let mut session = Session::open(&root);
    session.take_in(&mut kept);
    assert_eq!(root.read("Set.ne5p.oracle.json"), b"Set 1\n");
    let hidden = [LibPath::root().join("Set.ne5p.oracle.json")];
    assert_eq!(session.bench.workspace.listed().count(), 0, "never a row");
    assert_eq!(session.bench.browser.folders.others, hidden);
    assert_eq!(session.said("It came in hidden"), 1);
    assert!(session.handed_over(&list));
    session.close();

    let again = Session::open(&root);
    assert_eq!(again.bench.workspace.listed().count(), 0);
    assert_eq!(again.bench.browser.folders.others, hidden);
}

#[test]
fn a_list_with_some_hidden_notes_says_how_many_came_in_hidden() {
    let root = Temp::new();
    let mut kept = kept_before(
        "drawbar 2\n3\n1\tfresh\tSet.json\tU2V0IDEK\n2\tfresh\tBroken.ne5p\tAAEC\n",
        "",
        "",
    );
    let mut session = Session::open(&root);
    session.take_in(&mut kept);
    assert_eq!(session.said("2 sounds"), 1);
    assert_eq!(session.said("1 of them came in hidden"), 1);
}

/// `U2V0IDIK` is the base64 of `Set 2\n`.
#[test]
fn the_unsaved_edit_of_a_hidden_note_is_a_hidden_file_beside_it() {
    let root = Temp::new();
    let mut kept = kept_before(
        "drawbar 2\n2\n1\tfresh\tSet.json\tU2V0IDEK\tU2V0IDIK\n",
        "",
        "",
    );
    let mut session = Session::open(&root);
    session.take_in(&mut kept);
    assert_eq!(root.read("Set.json"), b"Set 1\n");
    assert_eq!(root.read("Set 2.json"), b"Set 2\n");
    assert_eq!(session.bench.workspace.listed().count(), 0);
    let said = format!(
        "drawbar brought 1 sound an earlier version kept into the library, with its tags \
         and folders. It came in hidden, since drawbar does not open it; View ▸ {} \
         lists it. The unsaved edit of “Set.json” is a hidden file of its own, “Set 2.json”.",
        crate::folders::SHOW_HIDDEN_FILES
    );
    assert_eq!(session.said(&said), 1);
}

#[test]
fn a_hidden_notes_edit_is_not_brought_in_again_after_a_crash() {
    use base64::prelude::{Engine as _, BASE64_STANDARD};
    let program = Fresh::Program.bytes().unwrap();
    let (soft, edit) = (with_gain(&program, "12"), with_gain(&program, "40"));
    let assets = format!(
        "drawbar 2\n3\n1\tfresh\tSet.json\tU2V0IDEK\tU2V0IDIK\n2\tfresh\tPad\t{}\t{}\n",
        BASE64_STANDARD.encode(&soft),
        BASE64_STANDARD.encode(&edit),
    );
    let root = Temp::new();
    let mut kept = kept_before(&assets, "", "");
    let mut first = Session::open(&root);
    first.take_in(&mut kept);
    drop(first);

    let mut again = Session::open(&root);
    again.take_in(&mut kept);
    again.sync();
    let names = [".drawbar", "Pad.ne5p", "Set 2.json", "Set.json"];
    assert_eq!(root.names(""), names);
    let rows: Vec<&str> = again.bench.workspace.listed().map(|e| &*e.name).collect();
    assert_eq!(rows, ["Pad.ne5p"], "a hidden file is never a row");
    let pad = again.named("Pad.ne5p");
    assert!(
        again.bytes(pad) == edit,
        "the sound's edit is back over its file"
    );
    assert_eq!(again.said("could not find the file"), 0);
}

#[test]
fn a_second_window_does_not_bring_a_hidden_notes_edit_in_again() {
    let list = "drawbar 2\n2\n1\tfresh\tSet.json\tU2V0IDEK\tU2V0IDIK\n";
    let root = Temp::new();
    let mut kept = kept_before(list, "", "");
    let mut first = Session::open(&root);
    let mut second = Session::open(&root);
    first.take_in(&mut kept);
    second.take_in(&mut kept);
    second.settle();
    second.take_in(&mut kept);
    second.sync();
    assert_eq!(root.names(""), [".drawbar", "Set 2.json", "Set.json"]);
    assert_eq!(second.bench.workspace.listed().count(), 0, "never a row");
    let hidden = ["Set 2.json", "Set.json"].map(|name| LibPath::root().join(name));
    assert_eq!(second.bench.browser.folders.others, hidden);
    assert_eq!(second.said("could not find the file"), 0);
}

#[test]
fn a_sound_named_with_a_dot_is_filed_under_its_format() {
    let mut bench = Bench::new();
    let program = Fresh::Program.bytes().unwrap();
    let id = bench
        .workspace
        .ingest("E.Grand".into(), Origin::Fresh, program, &mut bench.log);
    let entity = bench.workspace.get(id).unwrap();
    assert_eq!(crate::workspace::library_filename(entity), "E.Grand.ne5p");
}

/// A crash after the take-in landed and before the keys were emptied leaves the list:
/// the library remembers it, here and in another install, and takes it in once.
#[test]
fn a_list_the_library_took_in_is_not_taken_in_again() {
    let root = Temp::new();
    let (mut kept, ..) = gig_kept();
    let list = older_list(&kept);
    let mut first = Session::open(&root);
    first.take_in(&mut kept);
    first.close();
    let names = root.names("");

    let mut again = Session::open(&root);
    assert!(again.store.has_taken_in(&list.hash));
    again.take_in(&mut kept);
    assert_eq!(root.names(""), names);
    assert_eq!(again.said("drawbar brought"), 0);
    again.close();
    let elsewhere = Temp::new();
    let other = Session::elsewhere(&root, &elsewhere);
    assert!(other.store.has_taken_in(&list.hash), "by any install");
}

/// Two windows of one install that each listed the library before either took the list
/// in bring it in once: the second finds it taken in and puts the unsaved edit back over
/// the file the first made.
#[test]
fn two_windows_take_the_list_in_once() {
    let root = Temp::new();
    let (mut kept, _, soft, edit) = gig_kept();
    let list = older_list(&kept);
    let mut first = Session::open(&root);
    let mut second = Session::open(&root);
    first.take_in(&mut kept);
    second.take_in(&mut kept);
    second.settle();

    assert_eq!(root.names(""), [".drawbar", "Empty", "Gig", "Grand.ne5p"]);
    assert_eq!(second.said("drawbar brought"), 0);
    assert_eq!(
        second.said("Older sounds were not imported"),
        0,
        "no failure"
    );
    assert!(second.store.has_taken_in(&list.hash));
    second.take_in(&mut kept);
    second.read_all();
    assert_eq!(
        root.names("Gig"),
        ["Pad 2.ne5p", "Pad.ne5p"],
        "no file of its own"
    );
    assert_eq!(root.read("Gig/Pad.ne5p"), soft);
    let pad = second.named("Pad.ne5p");
    assert!(second.bytes(pad) == edit, "the edit is back over its file");
    second.sync();
    assert!(second.handed_over(&list));
}

/// A take-in one window left unfinished keeps another window of the install from taking
/// the list in again: the library holds one copy of each sound.
#[test]
fn a_take_in_left_unfinished_is_not_taken_in_again_by_another_window() {
    let root = Temp::new();
    let (mut kept, ..) = gig_kept();
    let list = older_list(&kept);
    let mut first = Session::open(&root);
    first
        .store
        .fault(Fault::Refuse(|io| puts(io, "Gig/Pad 2.ne5p")));
    first.take_in(&mut kept);
    assert!(!first.store.has_taken_in(&list.hash), "left unfinished");
    let mut second = Session::open(&root);
    second.take_in(&mut kept);
    second.settle();
    assert_eq!(second.said("drawbar brought"), 0);
    assert_eq!(root.names(""), [".drawbar", "Empty", "Gig", "Grand.ne5p"]);
    assert_eq!(root.names("Gig"), ["Pad.ne5p"]);
}

#[test]
fn a_take_in_that_writes_nothing_leaves_the_list_for_the_next_session() {
    let root = Temp::new();
    let (mut kept, ..) = gig_kept();
    let list = older_list(&kept);
    let mut session = Session::open(&root);
    session.store.fault(Fault::Refuse(
        |io| matches!(io, toshokan::Io::Write { path, .. } if path.as_str().contains("/tmp/")),
    ));
    session.take_in(&mut kept);
    session.settle();

    assert_eq!(root.names(""), [".drawbar"], "nothing was written");
    assert!(!session.store.has_taken_in(&list.hash));
    assert_eq!(session.bench.workspace.listed().count(), 0);
    assert!(session.bench.browser.folders.all().is_empty());
    assert_eq!(session.said("Older sounds were not imported: "), 1);
    assert_eq!(session.said(" failed: "), 1, "said once, for the whole");
    assert_eq!(session.said("was not saved"), 0, "said once, for the whole");
    session.take_in(&mut kept);
    assert_eq!(root.names(""), [".drawbar"], "tried once a session");
    session.close();

    let mut next = Session::open(&root);
    next.take_in(&mut kept);
    assert!(next.store.has_taken_in(&list.hash));
    assert_eq!(root.names(""), [".drawbar", "Empty", "Gig", "Grand.ne5p"]);
}

#[test]
fn a_take_in_that_writes_nothing_lists_no_hidden_file() {
    let root = Temp::new();
    let list = "drawbar 2\n2\n1\tfresh\tSet.json\tU2V0IDEK\tU2V0IDIK\n";
    let mut kept = kept_before(list, "", "");
    let mut session = Session::open(&root);
    session.store.fault(Fault::Refuse(
        |io| matches!(io, toshokan::Io::Write { path, .. } if path.as_str().contains("/tmp/")),
    ));
    session.take_in(&mut kept);
    session.settle();
    assert_eq!(root.names(""), [".drawbar"], "nothing was written");
    let others = &session.bench.browser.folders.others;
    assert!(others.is_empty(), "{others:?} are listed");
    assert_eq!(session.said("hidden file of its own"), 0);
}

#[test]
fn a_read_only_library_takes_nothing_in() {
    let (mut kept, ..) = gig_kept();
    let list = older_list(&kept);
    let (root, _) = newer_drawbar_wrote();
    let mut session = Session::open(&root);
    assert!(session.store.read_only().is_some());
    let names = root.names("");
    session.take_in(&mut kept);
    assert_eq!(root.names(""), names);
    assert!(!session.store.has_taken_in(&list.hash));
}

/// A dismissal is final: undo after it takes back the change before it, and the run
/// stays dismissed.
#[test]
fn undo_after_a_dismissal_takes_back_the_change_before_it() {
    let root = Temp::new();
    let (mut here, _there, at_here, _, _copy) = forked(&root);
    let theirs = here.kept("gains the tag “There”");
    here.take_kept(theirs.run, Vec::new());
    assert_eq!(here.worn(at_here), ["New", "There"]);
    let ours = here.kept("gains the tag “Here”");
    let taken = here.undo_label();
    here.dismiss_kept(ours.run);
    assert_eq!(here.undo_label(), taken, "the Edit menu offers the take");
    here.undo();
    assert_eq!(here.worn(at_here), ["New"], "the take is undone");
    let kept = here.bench.browser.folders.kept();
    assert!(
        !kept.iter().any(|kept| kept.run == ours.run),
        "still dismissed"
    );
}

/// A change whose answers are lost leaves the Edit menu offering nothing it holds, so
/// it never names a step the library may not have taken; the next change is offered,
/// and undo takes it back.
#[test]
fn a_change_whose_answers_are_lost_leaves_undo_to_the_next_change() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session.tag(&[id], "A");
    assert!(session.undo_label().is_some());
    session.store.fault(Fault::Unread);
    session.tag(&[id], "B");
    session.settle();
    assert_eq!(session.undo_label(), None, "no step it may not have taken");
    let lost = session
        .bench
        .log
        .levels("Undo and Redo no longer reach earlier library changes or edits beyond them.");
    assert!(!lost.is_empty(), "the loss is said");
    assert!(lost.iter().all(|level| *level == Level::Warn), "{lost:?}");
    session.tag(&[id], "C");
    assert!(session
        .undo_label()
        .is_some_and(|label| label.contains("“C”")));
    session.undo();
    assert_eq!(session.worn(id), ["A", "B"], "the last change is undone");
}

/// A move whose answers are lost is not said to have failed: a look at the folder finds
/// the file where the move put it.
#[test]
fn a_move_whose_answers_are_lost_is_found_where_it_went() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    let grand = session.named("Grand.ne5p");
    session.store.fault(Fault::Unread);
    session.bench.act(vec![crate::browser::Act::RenameLocal {
        id: grand,
        name: "Upright".to_string(),
    }]);
    session.sync();
    session.settle();
    assert_eq!(session.said(" failed: "), 0);
    assert!(!root.at("Grand.ne5p").exists() && root.at("Upright.ne5p").exists());
    session.named("Upright.ne5p");
}

/// A save that landed and whose answers are lost ends saved once the look finds the
/// file holds it, with no question of which to keep.
#[test]
fn a_landed_save_whose_answers_are_lost_ends_saved_without_asking() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let edited = session.edit(id, "96");
    session.store.fault(Fault::Unread);
    session.bench.workspace.mark_saved(id);
    session.sync();
    session.settle();
    assert!(root.read("untitled.ne5p") == edited, "the save landed");
    assert!(!session.bench.workspace.get(id).unwrap().is_unsaved());
    assert_eq!(
        session.bench.browser.asking(),
        None,
        "nothing to choose between"
    );
    assert_eq!(session.said("was not saved"), 0);
}

/// An unsaved edit kept by its file's path, once the file becomes an entity, is kept
/// under the entity before the draft under the path goes: a library that stops right
/// after keeps it.
#[test]
fn an_edit_kept_under_a_new_key_is_kept_before_the_old_draft_goes() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    let grand = session.named("Grand.ne5p");
    let edited = session.edit(grand, "96");
    session.autosave();
    session.tag(&[grand], "Live");
    session.store.fault(Fault::Next(Box::new(Fault::Trap)));
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Full);
    for _ in 0..200 {
        if session.store.stopped().is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let crashed = Temp::new();
    copy_tree(&root.0, &crashed.0);
    copy_tree(&root.local(), &crashed.local());

    let again = Session::open(&crashed);
    let grand = again.named("Grand.ne5p");
    assert!(again.bytes(grand) == edited, "the edit is back");
}

/// A slot's former occupant taken into the library is no step Undo takes back: the copy
/// in the library is its only one, so an undo and a close leave it there.
#[test]
fn a_rescue_taken_in_survives_an_undo_and_a_close() {
    let root = Temp::new();
    with_rescue(&root);
    let mut session = Session::open(&root);
    session.sync();
    assert_eq!(root.read("drawbar-rescued-1-4.npno"), a_rescue());
    assert_eq!(session.undo_label(), None, "Undo offers no rescue");
    session.undo();
    session.close();
    assert_eq!(
        root.read("drawbar-rescued-1-4.npno"),
        a_rescue(),
        "the rescue stays in the library"
    );
}

/// A file tagged and then moved before the tag's answer arrives is still the same asset:
/// it keeps its id and its tag, and nothing is said to have changed outside drawbar.
#[test]
fn a_file_moved_while_its_first_tag_commits_stays_one_asset() {
    let root = Temp::new();
    fs::create_dir(root.at("Gig")).unwrap();
    fs::write(root.at("a.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    let id = session.named("a.ne5p");
    let tag = session
        .bench
        .browser
        .tags
        .make("Sunday")
        .expect("a new tag");
    session
        .bench
        .act(vec![crate::browser::Act::Tag { ids: vec![id], tag }]);
    session.poll();
    let gig = LibPath::parse("Gig").unwrap();
    let folder = session.bench.browser.folders.id_of(&gig).expect("listed");
    session.bench.act(vec![crate::browser::Act::File {
        id,
        folder: Some(folder),
    }]);
    session.decided();
    session.sync();

    assert_eq!(session.only(), id, "the asset keeps its id");
    assert_eq!(session.path(id).as_deref(), Some("Gig/a.ne5p"));
    assert_eq!(session.worn(id), ["Sunday"]);
    assert_eq!(session.said(" in the library folder."), 0);
}

#[test]
fn a_file_whose_folder_is_renamed_while_its_first_tag_commits_stays_one_asset() {
    let root = Temp::new();
    fs::create_dir(root.at("Gig")).unwrap();
    fs::write(root.at("Gig/a.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    let id = session.named("a.ne5p");
    let tag = session
        .bench
        .browser
        .tags
        .make("Sunday")
        .expect("a new tag");
    session
        .bench
        .act(vec![crate::browser::Act::Tag { ids: vec![id], tag }]);
    session.poll();
    let gig = LibPath::parse("Gig").unwrap();
    let folder = session.bench.browser.folders.id_of(&gig).expect("listed");
    session.rename_folder(folder, "Set");
    session.decided();
    session.sync();
    assert_eq!(session.only(), id, "the asset keeps its id");
    assert_eq!(session.path(id).as_deref(), Some("Set/a.ne5p"));
    assert_eq!(session.worn(id), ["Sunday"]);
    assert_eq!(session.said(" in the library folder."), 0);
}

/// How long the frame that sends a second tag over a large selection takes, and the one
/// that sends a move of that selection. Run in release, with `--ignored --nocapture`.
#[test]
#[ignore = "a timing, not a check"]
fn a_frame_tagging_or_moving_thousands_of_files_is_brief() {
    const FILES: usize = 3_000;
    let root = Temp::new();
    programs(&root, FILES);
    fs::create_dir(root.at("Gig")).unwrap();
    let mut session = Session::open(&root);
    let ids: Vec<u64> = session.bench.workspace.listed().map(|e| e.id).collect();
    assert_eq!(ids.len(), FILES);
    session.tag(&ids, "Sunday");
    let tag = session.bench.browser.tags.make("Live").expect("a new tag");
    session.bench.act(vec![crate::browser::Act::Tag {
        ids: ids.clone(),
        tag,
    }]);
    let started = std::time::Instant::now();
    session.poll();
    println!("tag: {:?}", started.elapsed());
    session.decided();

    let gig = LibPath::parse("Gig").unwrap();
    let folder = session.bench.browser.folders.id_of(&gig).expect("listed");
    let acts = ids.iter().map(|id| crate::browser::Act::File {
        id: *id,
        folder: Some(folder),
    });
    session.bench.act(acts.collect());
    let started = std::time::Instant::now();
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);
    println!("move: {:?}", started.elapsed());
}

/// A folder made while a rescan is in flight is sent only after it answers, so until
/// then a browser tab must not close without a last pass.
#[test]
fn a_folder_made_during_a_rescan_keeps_the_library_losing_until_it_is_sent() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    session.store.rescan();
    session.bench.act(vec![crate::browser::Act::NewFolder]);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);
    assert!(session.store.scanning(), "the rescan has not answered");
    assert!(session.store.losing(workspace, browser));
    session.sync();
    session.settle();
    assert_eq!(root.names("").len(), 2, "the folder was made");
}

/// A file tagged and then deleted before the tag's answer arrives stays deleted: the
/// tag's answer, which still lists the file, brings back no asset for it.
#[test]
fn a_file_deleted_while_its_first_tag_commits_stays_deleted() {
    let root = Temp::new();
    fs::write(root.at("a.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    let id = session.named("a.ne5p");
    let tag = session
        .bench
        .browser
        .tags
        .make("Sunday")
        .expect("a new tag");
    session
        .bench
        .act(vec![crate::browser::Act::Tag { ids: vec![id], tag }]);
    session.poll();
    session.bench.act(vec![crate::browser::Act::Remove(id)]);
    session.decided();
    session.sync();

    assert_eq!(
        session.bench.workspace.listed().count(),
        0,
        "no asset is listed"
    );
    assert!(
        session.bench.browser.folders.missing.is_empty(),
        "none is missing"
    );
    assert_eq!(session.said("appeared"), 0);
    assert_eq!(session.said("is missing"), 0);
    assert!(!root.at("a.ne5p").exists(), "the file is in the trash");
}

/// A delete that fails leaves the file listed: the asset comes back once the library
/// answers.
#[test]
fn a_file_whose_delete_fails_while_its_first_tag_commits_comes_back() {
    let root = Temp::new();
    fs::write(root.at("a.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    let id = session.named("a.ne5p");
    let tag = session
        .bench
        .browser
        .tags
        .make("Sunday")
        .expect("a new tag");
    session
        .bench
        .act(vec![crate::browser::Act::Tag { ids: vec![id], tag }]);
    session.poll();
    let mut changed = root.read("a.ne5p");
    changed.push(0);
    fs::write(root.at("a.ne5p"), changed).unwrap();
    session.bench.act(vec![crate::browser::Act::Remove(id)]);
    session.decided();
    session.sync();

    assert_eq!(session.said("Deleting “a.ne5p” failed: "), 1);
    let back = session.named("a.ne5p");
    assert_eq!(session.path(back).as_deref(), Some("a.ne5p"));
    assert_eq!(session.said("is missing"), 0);
    assert!(root.at("a.ne5p").exists(), "the file stays");
}

/// An asset a change kept apart changes is one the inspector notes, until the changes are
/// dismissed; an asset no such change touches never is.
#[test]
fn only_an_asset_a_change_kept_apart_changes_is_kept_apart() {
    let root = Temp::new();
    let (mut here, _there, at_here, _, _copy) = forked(&root);
    let other = here.create();
    here.sync();
    assert!(here.bench.browser.folders.keeps_apart(at_here));
    assert!(!here.bench.browser.folders.keeps_apart(other));

    let runs: Vec<toshokan::log::Run> = here
        .bench
        .browser
        .folders
        .kept()
        .iter()
        .map(|kept| kept.run)
        .collect();
    for run in runs {
        here.dismiss_kept(run);
    }
    assert!(here.bench.browser.folders.kept().is_empty());
    assert!(!here.bench.browser.folders.keeps_apart(at_here));
}

/// A window that finds another's take-in unfinished waits for it rather than sending its
/// own again each frame, and puts the unsaved edit back once the library holds the list.
#[test]
fn a_window_waits_for_an_unfinished_take_in_without_sending_its_own_again() {
    let root = Temp::new();
    let (mut kept, _, _, edit) = gig_kept();
    let list = older_list(&kept);
    let mut first = Session::open(&root);
    let mut second = Session::open(&root);
    first
        .store
        .fault(Fault::Refuse(|io| puts(io, "Gig/Pad 2.ne5p")));
    first.take_in(&mut kept);
    second.take_in(&mut kept);
    second.settle();
    let next = second.bench.workspace.next_id();
    for _ in 0..3 {
        second.take_in(&mut kept);
        second.settle();
    }
    assert_eq!(
        second.bench.workspace.next_id(),
        next,
        "nothing brought again"
    );
    assert!(!second.handed_over(&list));
    first.close();

    Session::open(&root).close();
    second.settle();
    assert!(
        second.store.has_taken_in(&list.hash),
        "finished by its install"
    );
    assert!(!second.handed_over(&list), "its edit is not put back yet");
    second.take_in(&mut kept);
    second.take_in(&mut kept);
    second.read_all();
    second.sync();
    assert_eq!(root.names("Gig"), ["Pad 2.ne5p", "Pad.ne5p"]);
    let pad = second.named("Pad.ne5p");
    assert!(second.bytes(pad) == edit, "the edit is back over its file");
    assert!(second.handed_over(&list));
}

/// eframe's web store once local storage is full: a write needing more room is dropped.
struct Full(crate::testing::Fake);

impl eframe::Storage for Full {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get_string(key)
    }

    fn set_string(&mut self, key: &str, value: String) {
        if self
            .get_string(key)
            .is_some_and(|held| held.len() >= value.len())
        {
            self.0.set_string(key, value);
        }
    }

    fn flush(&mut self) {}
}

/// Where the record of a take-in does not fit, its unsaved edit comes in as a file of its
/// own, and later launches, which find the list but no record, bring nothing in again.
#[test]
fn a_take_in_whose_record_does_not_fit_brings_each_edit_in_once() {
    let root = Temp::new();
    let (storage, _, soft, edit) = gig_kept();
    let mut storage = Full(storage);
    let list = older_list(&storage);
    let mut first = Session::open(&root);
    first.take_in(&mut storage);
    assert_eq!(root.names("Gig"), ["Pad 2.ne5p", "Pad 3.ne5p", "Pad.ne5p"]);
    assert_eq!(root.read("Gig/Pad.ne5p"), soft);
    assert_eq!(root.read("Gig/Pad 3.ne5p"), edit);
    let pad = first.named("Pad.ne5p");
    assert!(!first.bench.workspace.get(pad).unwrap().is_unsaved());
    assert_eq!(first.said("is now “Pad 3.ne5p”."), 1);
    first.sync();
    assert!(first.handed_over(&list));
    older::let_go(&mut storage, &list.hash);
    first.close();

    for _ in 0..2 {
        let mut again = Session::open(&root);
        again.take_in(&mut storage);
        again.sync();
        assert_eq!(root.names("Gig"), ["Pad 2.ne5p", "Pad 3.ne5p", "Pad.ne5p"]);
        assert!(again.handed_over(&list));
        again.close();
    }
}

/// A library that stops answering only after the quit began is abandoned once it has
/// shown no life for a while, and the edits queued behind it are named.
#[test]
fn a_library_that_stalls_during_a_quit_names_the_edits_it_did_not_keep() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session.edit(id, "96");
    session
        .store
        .patience(std::time::Duration::from_millis(300));
    session.store.fault(Fault::Stall);
    session.store.rescan();
    session.close_now();
    let said = session.said("could not be written, since the library stopped answering");
    assert_eq!(said, 1, "the edit is named");
}

impl Session {
    /// Quit, and keep the session to look at what it said.
    fn close_now(&mut self) {
        let Bench {
            workspace,
            browser,
            queue,
            log,
            ..
        } = &mut self.bench;
        self.store
            .close(workspace, browser, queue, &mut self.timeline, log);
    }
}

/// The list is not offered again once taken in, so Undo offers no take-in: an undo and
/// a close leave every sound in the library.
#[test]
fn a_take_in_survives_an_undo_and_a_close() {
    let root = Temp::new();
    let (mut kept, ..) = gig_kept();
    let list = older_list(&kept);
    let mut session = Session::open(&root);
    session.take_in(&mut kept);
    assert_eq!(session.undo_label(), None, "Undo offers no take-in");
    session.undo();
    session.close();

    let again = Session::open(&root);
    assert!(again.store.has_taken_in(&list.hash));
    assert_eq!(root.names(""), [".drawbar", "Empty", "Gig", "Grand.ne5p"]);
    assert_eq!(root.names("Gig"), ["Pad 2.ne5p", "Pad.ne5p"]);
}

/// A change the library has not answered says what it is doing until it stalls, and Undo
/// and Redo wait for it.
#[test]
fn a_change_in_flight_says_what_it_is_doing_and_undo_waits_for_it() {
    let root = Temp::new();
    fs::create_dir(root.at("Gig")).unwrap();
    let mut session = Session::open(&root);
    let ids = [session.create(), session.create()];
    session.sync();
    assert!(
        session.undo_label().is_some(),
        "the new files can be undone"
    );
    assert_eq!(session.store.doing(), None);

    let gig = LibPath::parse("Gig").unwrap();
    let folder = session.bench.browser.folders.id_of(&gig).expect("listed");
    session.store.patience(std::time::Duration::from_secs(10));
    session.store.fault(Fault::Stall);
    let acts = ids.iter().map(|id| crate::browser::Act::File {
        id: *id,
        folder: Some(folder),
    });
    session.bench.act(acts.collect());
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);
    assert_eq!(session.store.doing(), Some("Moving 2 files…"));
    assert_eq!(session.undo_label(), None);
    assert_eq!(session.redo_label(), None);

    // A change counts as stalled only once the library's thread has taken it.
    session.store.patience(std::time::Duration::ZERO);
    let stalled = (0..1000).any(|_| {
        std::thread::sleep(std::time::Duration::from_millis(1));
        session.store.doing().is_none()
    });
    assert!(stalled, "a stall is asked about instead");
    assert_eq!(session.undo_label(), None);
    session.let_go_stalled();
}

/// Undo waits for the change in flight: pressed before a delete answers, it takes back
/// nothing, and pressed once it has, it brings the file back.
#[test]
fn an_undo_pressed_while_a_delete_is_in_flight_does_nothing() {
    let root = Temp::new();
    fs::write(root.at("a.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    let a = session.named("a.ne5p");
    session.create();
    session.sync();
    assert!(session.undo_label().is_some(), "the new file can be undone");
    session.bench.act(vec![crate::browser::Act::Remove(a)]);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);
    assert_eq!(session.undo_label(), None, "Undo waits for the delete");
    session.press(false);
    session.decided();
    assert!(!root.at("a.ne5p").exists(), "the delete stands");

    let label = session.undo_label();
    assert_eq!(label.as_deref(), Some("Undo Delete “a.ne5p”"));
    session.undo();
    assert!(root.at("a.ne5p").exists(), "the delete was undone");
}

/// A window that opens once another took the list in reads the record of that take-in as
/// it is then: it puts the unsaved edit back, and holds the list until it keeps the edit.
#[test]
fn a_window_that_finds_the_list_taken_in_holds_it_until_it_keeps_the_edit() {
    let root = Temp::new();
    let (mut kept, _, _, edit) = gig_kept();
    let list = older_list(&kept);
    let mut first = Session::open(&root);
    first.take_in(&mut kept);
    let mut second = Session::open(&root);
    second.take_in(&mut kept);
    assert!(!second.handed_over(&list), "not before it keeps the edit");
    second.read_all();
    let pad = second.named("Pad.ne5p");
    assert!(second.bytes(pad) == edit, "the edit is back over its file");
    second.sync();
    assert!(second.handed_over(&list));
}

/// A record of the take-in that never reached the disk, as where the browser stopped
/// before writing it, leaves the next launch the list alone: the unsaved edit that
/// session did not keep comes in as a file of its own.
#[test]
fn an_unsaved_edit_whose_record_was_lost_comes_in_as_a_file_of_its_own() {
    let root = Temp::new();
    let (mut kept, _, soft, edit) = gig_kept();
    let list = older_list(&kept);
    let mut first = Session::open(&root);
    first.take_in(&mut kept);
    drop(first);

    let (mut lost, ..) = gig_kept();
    let mut again = Session::open(&root);
    again.take_in(&mut lost);
    again.sync();
    assert_eq!(root.names("Gig"), ["Pad 2.ne5p", "Pad 3.ne5p", "Pad.ne5p"]);
    assert_eq!(root.read("Gig/Pad.ne5p"), soft);
    assert_eq!(root.read("Gig/Pad 3.ne5p"), edit);
    assert!(again.handed_over(&list));
}

/// A take-in the next change finishes is no step Undo takes back: Undo offers the change
/// alone, and an undo of each and a close leave every sound in the library.
#[test]
fn a_take_in_the_next_change_finishes_survives_an_undo_and_a_close() {
    let root = Temp::new();
    let (mut kept, ..) = gig_kept();
    let list = older_list(&kept);
    let mut session = Session::open(&root);
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "Gig/Pad 2.ne5p")));
    session.take_in(&mut kept);
    session.make_tag("Sunday");
    assert_eq!(
        session.undo_label().as_deref(),
        Some("Undo New tag “Sunday”")
    );
    session.undo();
    assert_eq!(session.undo_label(), None, "Undo offers no take-in");
    session.undo();
    session.close();

    let again = Session::open(&root);
    assert!(again.store.has_taken_in(&list.hash));
    assert_eq!(root.names(""), [".drawbar", "Empty", "Gig", "Grand.ne5p"]);
    assert_eq!(root.names("Gig"), ["Pad 2.ne5p", "Pad.ne5p"]);
}

#[test]
fn a_rescue_the_next_change_finishes_survives_an_undo_and_a_close() {
    let root = Temp::new();
    with_rescue(&root);
    let mut session = Session::open(&root);
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "drawbar-rescued-1-4.npno")));
    session.sync();
    session.make_tag("Sunday");
    assert_eq!(root.read("drawbar-rescued-1-4.npno"), a_rescue());
    session.undo();
    assert_eq!(session.undo_label(), None, "Undo offers no rescue");
    session.undo();
    session.close();
    assert_eq!(
        root.read("drawbar-rescued-1-4.npno"),
        a_rescue(),
        "the rescue stays in the library"
    );
}

/// A delete whose move to the trash fails after the library logged it is not listed
/// again, and the next change finishes it.
#[test]
fn a_file_whose_delete_waits_to_be_finished_stays_gone() {
    let root = Temp::new();
    fs::write(root.at("a.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::open(&root);
    let id = session.named("a.ne5p");
    session.store.fault(Fault::Refuse(
        |io| matches!(io, toshokan::Io::Rename { from, .. } if from.as_str() == "a.ne5p"),
    ));
    session.bench.act(vec![crate::browser::Act::Remove(id)]);
    session.decided();
    let listed = |session: &Session| session.bench.workspace.listed().count();
    assert_eq!(listed(&session), 0, "the file is not listed again");
    session.make_tag("Sunday");
    assert!(!root.at("a.ne5p").exists(), "the delete is finished");
    assert_eq!(listed(&session), 0);
}

/// A delete refused before the library logged anything, as of a file that changed on
/// disk, leaves the file listed once the library answers.
#[test]
fn a_file_whose_delete_is_refused_comes_back_once_the_library_answers() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let mut changed = root.read("untitled.ne5p");
    changed.push(0);
    fs::write(root.at("untitled.ne5p"), changed).unwrap();
    session.bench.act(vec![crate::browser::Act::Remove(id)]);
    session.decided();

    assert_eq!(session.said(" failed: "), 1);
    let back = session.named("untitled.ne5p");
    assert_eq!(session.path(back).as_deref(), Some("untitled.ne5p"));
    assert!(root.at("untitled.ne5p").exists(), "the file stays");
    let entity = session.bench.workspace.get(back).unwrap();
    assert!(entity.modified().is_some(), "and shows its time again");
}

/// A take-in after an Undo ends Redo, as the library's own redo ends with it.
#[test]
fn a_take_in_after_an_undo_leaves_nothing_to_redo() {
    let root = Temp::new();
    let (mut kept, ..) = gig_kept();
    let mut session = Session::open(&root);
    session.make_tag("Sunday");
    session.undo();
    assert!(session.redo_label().is_some(), "the tag can be made again");
    session.take_in(&mut kept);
    assert_eq!(session.redo_label(), None);
}

/// A `.wav` is an asset like any file drawbar opens: listed unread, of its kind by its
/// name, and read once its document needs it.
#[test]
fn a_listed_wav_is_a_wav_asset_read_when_its_document_opens() {
    let root = Temp::new();
    fs::create_dir_all(root.at("Kit")).unwrap();
    let wav = crate::testing::wav_bytes();
    fs::write(root.at("Kit/C3.WAV"), &wav).unwrap();
    let mut session = Session::listed(&root);
    assert!(session.bench.browser.folders.others.is_empty());
    let id = session.named("C3.WAV");
    let entity = session.bench.workspace.get(id).unwrap();
    assert!(entity.unread(), "nothing needed it yet");
    assert_eq!(Kind::of(entity), Kind::Wav);

    assert!(session.document(id).contains(&"Reading…".to_string()));
    session.answer_reads();
    let said = session.document(id);
    let entity = session.bench.workspace.get(id).unwrap();
    assert!(entity.bytes == wav, "it holds the file");
    let problems: Vec<&str> = session
        .bench
        .log
        .iter()
        .filter(|entry| entry.level != crate::log::Level::Info)
        .map(|entry| entry.text.as_str())
        .collect();
    assert!(
        problems.is_empty(),
        "a WAV is not a failed decode: {problems:?}"
    );
    assert_eq!(Kind::of(entity), Kind::Wav);
    assert!(said.iter().any(|word| word == "Play"), "{said:?}");
}

/// A gain is an edit like any other: it leaves the WAV unsaved until it is reverted or
/// saved into its file.
#[test]
fn a_gain_edit_reverts_and_saves_like_any_edit() {
    let root = Temp::new();
    let wav = crate::testing::wav_bytes();
    fs::write(root.at("hit.wav"), &wav).unwrap();
    let mut session = Session::open(&root);
    let id = session.named("hit.wav");
    let gain = |session: &mut Session| {
        let sets = [(crate::document::wav::GAIN.to_string(), "6.0".to_string())];
        let (gained, _) = crate::document::wav::apply(&wav, &wav, &sets).unwrap();
        let Bench { workspace, log, .. } = &mut session.bench;
        workspace.replace_bytes(id, gained.clone(), Cause::User, log);
        assert!(workspace.get(id).unwrap().is_unsaved());
        gained
    };

    gain(&mut session);
    session.bench.act(vec![crate::browser::Act::Revert(id)]);
    let entity = session.bench.workspace.get(id).unwrap();
    assert!(!entity.is_unsaved());
    assert!(entity.bytes == wav, "reverted to the file");

    let gained = gain(&mut session);
    session.bench.act(vec![crate::browser::Act::SaveDoc(id)]);
    session.sync();
    assert!(!session.bench.workspace.get(id).unwrap().is_unsaved());
    assert!(root.read("hit.wav") == gained, "the file holds the gain");
}

/// No summary of a read is kept between sessions, so a WAV's row, a selection and the
/// background read of tagged files would each read the file whole for nothing it shows.
#[test]
fn a_listed_wav_is_read_only_once_something_opens_it() {
    let root = Temp::new();
    let local = Temp::new();
    let wav = crate::testing::wav_bytes();
    for n in 0..8 {
        fs::write(root.at(&format!("{n}.wav")), &wav).unwrap();
    }
    let mut first = Session::listed_at(&root, &local.0);
    let ids: Vec<u64> = first.bench.workspace.listed().map(|e| e.id).collect();
    first.tag(&ids[..3], "Drums");
    first.close();

    let mut session = Session::listed_at(&root, &local.0);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Full);
    assert_eq!(session.store.asked_files, 0, "tagged WAVs at reopen");
    let ids: Vec<u64> = session.bench.workspace.listed().map(|e| e.id).collect();
    assert_eq!(ids.len(), 8);
    session.bench.workspace.in_view(ids.iter().copied());
    session.bench.workspace.select(ids.iter().copied());
    session.answer_reads();
    assert_eq!(
        session.store.asked_files, 0,
        "WAV rows in view and selected"
    );
    assert_eq!(session.bench.workspace.held_whole(), 0);
    let entity = session.bench.workspace.get(ids[0]).unwrap();
    assert_eq!(
        entity.verify().note(),
        None,
        "a row shows it as nothing pending"
    );

    session.read(&ids[..1]);
    assert_eq!(session.store.asked_files, 1, "opening one reads it");
    assert!(session.bench.workspace.get(ids[0]).unwrap().bytes == wav);
}

/// Write `stored` WAVs, one second each, under `root`, and a project in `Marimba/`
/// whose zones play them in that order from C3 up.
fn project_with_wavs(
    root: &Temp,
    stored: &[(&str, &str)],
) -> drawbar_format::formats::nsmpproj::Project {
    use drawbar_format::formats::nsmp::codec::SOURCE_RATE;
    use drawbar_format::formats::nsmpproj::{NewZone, Project};

    let zones: Vec<NewZone> = stored
        .iter()
        .zip(48u8..)
        .map(|((named, on_disk), root_key)| {
            let pitch = f64::from(root_key);
            let samples: Vec<i16> = (0..SOURCE_RATE as usize)
                .map(|i| ((i as f64 / pitch).sin() * 12_000.0) as i16)
                .collect();
            let wav = drawbar_format::wav::mono_pcm16(&samples, SOURCE_RATE).unwrap();
            let at = root.at(on_disk);
            fs::create_dir_all(at.parent().unwrap()).unwrap();
            fs::write(at, wav).unwrap();
            NewZone {
                path: named.to_string(),
                sample_rate: SOURCE_RATE,
                frames: u64::from(SOURCE_RATE),
                root_key,
            }
        })
        .collect();
    let project = Project::new("Marimba", &zones, 0).unwrap();
    let entity = drawbar_format::Entity::SampleProject(project.clone());
    fs::create_dir_all(root.at("Marimba")).unwrap();
    fs::write(
        root.at("Marimba/Marimba.nsmpproj"),
        drawbar_format::to_bytes(&entity).unwrap(),
    )
    .unwrap();
    project
}

impl Session {
    /// Read the project `id`, and build it as the app does, running the store and the
    /// builds a frame at a time until the build is over.
    fn build(&mut self, id: u64) {
        self.read(&[id]);
        self.bench.act(vec![crate::browser::Act::Build(id)]);
        let began = std::time::Instant::now();
        loop {
            let Bench {
                workspace,
                browser,
                queue,
                tabs,
                builds,
                log,
                ..
            } = &mut self.bench;
            self.store
                .poll(workspace, browser, queue, &mut self.timeline, log);
            workspace.poll(log);
            builds.poll(workspace, &browser.folders, tabs, log);
            if !builds.running(id) {
                return;
            }
            assert!(began.elapsed().as_secs() < 120, "the build never ended");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

/// What drawbar-format's build makes of `project` with WAVs whose bytes `wav` gives by the
/// path the project stores.
fn built_from(
    project: &drawbar_format::formats::nsmpproj::Project,
    wav: impl Fn(&str) -> Vec<u8>,
) -> Vec<u8> {
    use drawbar_format::formats::nsmp::encode::Predictor;
    use drawbar_format::formats::nsmpproj::build::{self, Unavailable};
    use drawbar_format::formats::nsmpproj::AudioFile;
    use std::borrow::Cow;

    struct Given<F>(F);
    impl<F: Fn(&str) -> Vec<u8>> build::Source for Given<F> {
        fn wav(&self, file: &AudioFile) -> Result<Cow<'_, [u8]>, Unavailable> {
            Ok(Cow::Owned((self.0)(&file.path)))
        }
    }

    let plan = build::plan(project, crate::builds::LAYOUT, &Given(wav)).unwrap();
    plan.encode(&plan.name, Predictor::Minimizing, None)
        .unwrap()
        .to_bytes()
        .unwrap()
}

/// The instrument lands beside the project, and holds what drawbar-format's build makes of
/// the same project folder read from disk.
#[test]
fn a_project_builds_beside_itself_into_what_its_folder_on_disk_builds() {
    use drawbar_format::formats::nsmpproj::build::AudioPath;

    let root = Temp::new();
    let project = project_with_wavs(
        &root,
        &[
            ("audio/c3.wav", "Marimba/audio/c3.wav"),
            ("../Shared/c4.wav", "Shared/c4.wav"),
        ],
    );
    let folder = root.at("Marimba");
    let expected = built_from(&project, |stored| {
        fs::read(AudioPath::parse(stored).on_disk(&folder)).unwrap()
    });

    let mut session = Session::listed(&root);
    let id = session.named("Marimba.nsmpproj");
    session.build(id);
    let made = session.named("Marimba.nsmp");
    assert!(
        session.bench.tabs.holds(made),
        "the instrument opens in a tab"
    );
    assert_eq!(
        session.said("Built “Marimba.nsmp” from “Marimba.nsmpproj”: 2 zones."),
        1
    );
    session.sync();
    assert_eq!(
        root.names("Marimba"),
        ["Marimba.nsmp", "Marimba.nsmpproj", "audio"]
    );
    let built = root.read("Marimba/Marimba.nsmp");
    assert!(
        built == expected,
        "the app built {} bytes, and the command line {}, not the same",
        built.len(),
        expected.len()
    );
}

#[test]
fn a_build_encodes_a_wavs_unsaved_gain() {
    let root = Temp::new();
    let project = project_with_wavs(&root, &[("c3.wav", "Marimba/c3.wav")]);
    let saved = root.read("Marimba/c3.wav");
    let sets = [(crate::document::wav::GAIN.to_string(), "-6.0".to_string())];
    let (gained, _) = crate::document::wav::apply(&saved, &saved, &sets).unwrap();
    let expected = built_from(&project, |_| gained.clone());
    assert!(expected != built_from(&project, |_| saved.clone()));

    let mut session = Session::open(&root);
    let wav = session.named("c3.wav");
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.replace_bytes(wav, gained.clone(), Cause::User, log);
    let id = session.named("Marimba.nsmpproj");
    session.build(id);
    let made = session.named("Marimba.nsmp");
    assert!(session.bytes(made) == expected, "the gain was built in");
    assert!(
        root.read("Marimba/c3.wav") == saved,
        "the WAV is still unsaved"
    );
}

#[test]
fn a_build_takes_a_free_name_beside_a_file_of_the_same_name() {
    let root = Temp::new();
    project_with_wavs(&root, &[("c3.wav", "Marimba/c3.wav")]);
    fs::write(root.at("Marimba/marimba.nsmp"), b"someone else's").unwrap();
    let mut session = Session::open(&root);
    let id = session.named("Marimba.nsmpproj");
    session.build(id);
    session.sync();
    assert_eq!(root.read("Marimba/marimba.nsmp"), b"someone else's");
    assert!(
        root.at("Marimba/Marimba 2.nsmp").exists(),
        "{:?}",
        root.names("Marimba")
    );
}

#[test]
fn a_build_whose_wav_went_missing_is_refused_with_its_name() {
    let root = Temp::new();
    project_with_wavs(
        &root,
        &[("c3.wav", "Marimba/c3.wav"), ("c4.wav", "Marimba/c4.wav")],
    );
    let mut session = Session::open(&root);
    fs::remove_file(root.at("Marimba/c4.wav")).unwrap();
    session.settle();
    let id = session.named("Marimba.nsmpproj");
    session.build(id);
    assert_eq!(
        session.said("building Marimba.nsmpproj: c4.wav: missing"),
        1
    );
    assert_eq!(root.names("Marimba"), ["Marimba.nsmpproj", "c3.wav"]);
}

#[test]
fn a_build_whose_wav_is_gone_by_the_time_it_is_read_is_refused_with_its_path() {
    let root = Temp::new();
    project_with_wavs(
        &root,
        &[("c3.wav", "Marimba/c3.wav"), ("c4.wav", "Marimba/c4.wav")],
    );
    let mut session = Session::listed(&root);
    fs::remove_file(root.at("Marimba/c4.wav")).unwrap();
    let id = session.named("Marimba.nsmpproj");
    session.build(id);
    assert_eq!(
        session.said("building Marimba.nsmpproj: Marimba/c4.wav: it is gone"),
        1
    );
    assert!(session
        .bench
        .workspace
        .listed()
        .all(|entity| entity.name != "Marimba.nsmp"));
}

#[test]
fn a_build_naming_a_hidden_file_says_it_is_one_and_builds_only_from_wavs() {
    let root = Temp::new();
    project_with_wavs(&root, &[("c3.aiff", "Marimba/c3.aiff")]);
    let mut session = Session::open(&root);
    let id = session.named("Marimba.nsmpproj");
    session.build(id);
    assert_eq!(
        session.said(
            "building Marimba.nsmpproj: c3.aiff: Marimba/c3.aiff is a hidden file, and \
             drawbar builds only from WAVs"
        ),
        1
    );
    assert_eq!(session.said("missing"), 0);
}

const PAST_THE_BUDGET: [&str; 3] = ["c3.wav", "c4.wav", "c5.wav"];

/// A session over a project in `root` playing [`PAST_THE_BUDGET`], built where drawbar
/// holds two and a half of them, and the WAVs the refused build left unread.
fn built_past_the_budget(root: &Temp) -> (Session, Vec<&'static str>) {
    project_with_wavs(
        root,
        &[
            ("c3.wav", "Marimba/c3.wav"),
            ("c4.wav", "Marimba/c4.wav"),
            ("c5.wav", "Marimba/c5.wav"),
        ],
    );
    let wav = fs::metadata(root.at("Marimba/c3.wav")).unwrap().len();
    let project = fs::metadata(root.at("Marimba/Marimba.nsmpproj"))
        .unwrap()
        .len();
    let mut session = Session::within(root, project + wav * 5 / 2);
    let id = session.named("Marimba.nsmpproj");
    session.build(id);
    let refused = unread_of(&session, &PAST_THE_BUDGET);
    assert!(!refused.is_empty(), "a WAV was left unread");
    (session, refused)
}

/// Those of `names` not read.
fn unread_of(session: &Session, names: &[&'static str]) -> Vec<&'static str> {
    let workspace = &session.bench.workspace;
    let unread = names.iter().copied().filter(|name| {
        let entity = workspace.get(session.named(name)).unwrap();
        entity.unread()
    });
    unread.collect()
}

/// A build whose WAVs do not fit in what drawbar holds is refused for that, and none of
/// its WAVs is read once it is: a WAV is read only when something asks for it.
#[test]
fn a_build_past_the_budget_says_so_and_reads_no_wav_after_it_is_refused() {
    let root = Temp::new();
    let (mut session, refused) = built_past_the_budget(&root);
    let why = |entry: &&crate::log::Entry| {
        entry
            .text
            .starts_with("building Marimba.nsmpproj: Marimba/c")
            && entry.text.contains("drawbar holds at most 1 GiB at once")
    };
    assert_eq!(session.bench.log.iter().filter(why).count(), 1);

    for _ in 0..4 {
        session.later();
        session.answer_reads();
    }
    assert_eq!(
        unread_of(&session, &PAST_THE_BUDGET),
        refused,
        "a WAV was read in the background"
    );
}

/// A refused build lets go of the WAVs it had not had read yet: nothing asks for them.
#[test]
fn a_refused_build_asks_for_none_of_its_other_wavs() {
    let root = Temp::new();
    project_with_wavs(
        &root,
        &[("c3.wav", "Marimba/c3.wav"), ("c4.wav", "Marimba/c4.wav")],
    );
    let mut session = Session::listed(&root);
    let id = session.named("Marimba.nsmpproj");
    let gone = session.named("c3.wav");
    session.read(&[id]);
    session.bench.act(vec![crate::browser::Act::Build(id)]);
    let Bench {
        workspace,
        browser,
        tabs,
        builds,
        log,
        ..
    } = &mut session.bench;
    builds.poll(workspace, &browser.folders, tabs, log);
    assert!(workspace.wants(), "the build asks for its WAVs");
    workspace.remove(gone, log);
    builds.poll(workspace, &browser.folders, tabs, log);
    assert!(!builds.running(id), "refused");
    assert!(!workspace.wants(), "nothing asks for the other WAV");
}

#[test]
fn opening_exporting_or_duplicating_a_wav_refused_for_room_asks_for_it_again() {
    use crate::browser::{Act, Item};
    let acts: [fn(u64) -> Act; 3] = [
        |id| Act::Open(Item::Local(id)),
        Act::Export,
        Act::DuplicateLocal,
    ];
    for act in acts {
        let root = Temp::new();
        let (mut session, refused) = built_past_the_budget(&root);
        let id = session.named(refused[0]);
        session.store.budget(crate::store::MOST_BYTES);
        let asking = format!("{:?}", act(id));
        session.bench.act(vec![act(id)]);
        for _ in 0..4 {
            session.answer_reads();
            session.bench.act(Vec::new());
        }
        let entity = session.bench.workspace.get(id).unwrap();
        assert!(!entity.unread(), "{asking} {} left it unread", refused[0]);
        assert_eq!(session.said("could not be read"), 0, "{asking}");
    }
}

#[test]
fn a_build_asks_again_for_a_wav_an_earlier_read_could_not_read() {
    let root = Temp::new();
    project_with_wavs(
        &root,
        &[("c3.wav", "Marimba/c3.wav"), ("c4.wav", "Marimba/c4.wav")],
    );
    let wav = fs::metadata(root.at("Marimba/c3.wav")).unwrap().len();
    let project = fs::metadata(root.at("Marimba/Marimba.nsmpproj"))
        .unwrap()
        .len();
    let mut session = Session::within(&root, project + wav * 3 / 2);
    let id = session.named("Marimba.nsmpproj");
    session.build(id);
    assert_eq!(session.said("“Marimba.nsmpproj” was not built."), 1);

    session.store.budget(project + wav * 3);
    session.build(id);
    assert_eq!(session.said("Built “Marimba.nsmp”"), 1);
}

#[test]
fn a_build_logs_each_setting_the_instrument_cannot_hold() {
    let root = Temp::new();
    project_with_wavs(&root, &[("c3.wav", "Marimba/c3.wav")]);
    let text = String::from_utf8(root.read("Marimba/Marimba.nsmpproj")).unwrap();
    let looped = text
        .replace("m_loopEnabled = 0", "m_loopEnabled = 1")
        .replace("m_loopDetune = 0", "m_loopDetune = -50");
    fs::write(root.at("Marimba/Marimba.nsmpproj"), looped).unwrap();
    let mut session = Session::open(&root);
    let id = session.named("Marimba.nsmpproj");
    session.build(id);
    assert_eq!(
        session.said(
            "Marimba.nsmp: zone 129 sets m_loopDetune = -50, which the instrument has nowhere \
             to hold"
        ),
        1
    );
    assert_eq!(session.said("Built “Marimba.nsmp”"), 1);
}

#[test]
fn a_build_whose_project_is_removed_while_it_runs_is_dropped() {
    let root = Temp::new();
    project_with_wavs(&root, &[("c3.wav", "Marimba/c3.wav")]);
    let mut session = Session::listed(&root);
    let id = session.named("Marimba.nsmpproj");
    session.read(&[id]);
    session.bench.act(vec![crate::browser::Act::Build(id)]);
    let Bench {
        workspace,
        browser,
        tabs,
        builds,
        log,
        ..
    } = &mut session.bench;
    builds.poll(workspace, &browser.folders, tabs, log);
    assert!(builds.running(id));
    assert!(workspace.wants(), "the build asks for its WAV");
    workspace.remove(id, log);
    builds.poll(workspace, &browser.folders, tabs, log);
    assert!(!builds.running(id));
    assert!(
        !workspace.wants(),
        "nothing asks for the WAV once the build is dropped"
    );
    session.answer_reads();
    assert_eq!(session.said("Built"), 0);
    assert_eq!(session.said("was not built"), 0);
}

#[test]
fn a_save_of_a_file_drawbar_did_not_make_undone_at_its_length_and_time_moves_the_baseline() {
    let root = Temp::new();
    fs::write(root.at("found.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    touch(&root, "found.ne5p");
    let mut session = Session::open(&root);
    let id = session.named("found.ne5p");
    assert!(matches!(session.store.key(id), Some(Key::File(_))));
    let made = root.read("found.ne5p");
    let held = session.edit(id, "96");
    session.bench.workspace.mark_saved(id);
    session.sync();
    touch(&root, "found.ne5p");
    session.refocus();

    session.undo();
    session.settle();

    assert_eq!(root.read("found.ne5p"), made);
    let entity = session.bench.workspace.get(id).expect("held");
    assert_eq!(*entity.saved.bytes(), made);
    assert_eq!(session.bytes(id), held);
}

impl Session {
    /// Answer everything sent so far without sending what waits, as frames do between
    /// passes.
    fn answered(&mut self) {
        while self.store.changing() || self.store.scanning() {
            assert!(self.next(), "the library answered");
        }
    }
}

#[test]
fn a_save_refused_while_a_newer_one_waits_keeps_the_newer_and_asks_about_the_file() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let theirs = with_gain(&root.read("untitled.ne5p"), "40");
    session.edit(id, "96");
    session.bench.workspace.mark_saved(id);
    write_later(&root, "untitled.ne5p", &theirs);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);
    let newer = session.edit(id, "12");
    session.bench.workspace.mark_saved(id);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);

    session.answered();

    assert_eq!(session.bytes(id), newer);
    assert!(session.unsaved(id));
    assert!(
        session.bench.browser.asking().is_some(),
        "the user is asked"
    );
}

#[test]
fn a_save_asked_while_a_rescan_finds_the_file_changed_keeps_the_save_and_asks() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let theirs = with_gain(&root.read("untitled.ne5p"), "40");
    write_later(&root, "untitled.ne5p", &theirs);
    session.store.rescan();
    let mine = session.edit(id, "96");
    session.bench.workspace.mark_saved(id);

    session.answered();

    assert_eq!(session.bytes(id), mine);
    assert!(session.unsaved(id));
    assert!(
        session.bench.browser.asking().is_some(),
        "the user is asked"
    );
}

#[test]
fn a_file_deleted_outside_while_its_save_waits_keeps_its_document() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let mine = session.edit(id, "96");
    session.bench.workspace.mark_saved(id);
    fs::remove_file(root.at("untitled.ne5p")).unwrap();
    session.store.rescan();

    session.answered();

    assert_eq!(session.bytes(id), mine);
    assert_eq!(session.said("” was deleted."), 0);
}

#[test]
fn a_sound_written_over_anothers_file_is_no_save_undo_passes_over() {
    let root = Temp::new();
    let program = Fresh::Program.bytes().unwrap();
    fs::write(root.at("Kept.ne5p"), with_gain(&program, "12")).unwrap();
    let mut session = Session::open(&root);
    let kept = session.named("Kept.ne5p");
    let Bench { workspace, log, .. } = &mut session.bench;
    assert_eq!(
        workspace.save_over(kept, with_gain(&program, "96"), None, log),
        None
    );
    session.sync();

    assert_eq!(session.saved_by_next_undo(), []);
}

#[test]
fn a_sample_instrument_held_whole_is_no_save_undo_passes_over() {
    use drawbar_format::formats::nsmp::codec::Layout;
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session.save(id, &crate::testing::zoned_sample(Layout::V2, 92));
    session.sync();
    session.save(id, &crate::testing::zoned_sample(Layout::V2, 184));
    session.sync();

    assert_eq!(session.saved_by_next_undo(), []);
}

#[test]
fn an_undo_of_a_save_the_next_change_finishes_moves_only_the_baseline() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, _) = session.saved_once("96");
    let held = session.bench.workspace.working(id);
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "untitled.ne5p")));
    session.undo();
    assert!(session.unsaved(id), "its file is not known to hold it");
    session.make_tag("Sunday");
    session.settle();

    assert_eq!(root.read("untitled.ne5p"), made, "the undo is finished");
    let entity = session.bench.workspace.get(id).expect("held");
    assert_eq!(*entity.saved.bytes(), made);
    assert_eq!(session.bench.workspace.working(id), held);
    assert_eq!(session.bench.browser.asking(), None);
    assert_eq!(session.said("has changed"), 0);
}

#[test]
fn a_save_asked_while_an_undo_of_a_save_waits_to_finish_writes_what_the_document_holds() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, _, edited) = session.saved_once("96");
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "untitled.ne5p")));
    session.undo();
    session.bench.workspace.mark_saved(id);
    session.sync();

    assert_eq!(root.read("untitled.ne5p"), edited);
    assert!(!session.unsaved(id));
}

#[test]
fn an_edit_made_back_while_an_undo_of_a_save_waits_to_finish_stays_unsaved() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, _, edited) = session.saved_once("96");
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "untitled.ne5p")));
    session.undo();
    session.edit(id, "40");
    assert_eq!(session.edit(id, "96"), edited);

    assert!(session.unsaved(id), "its file is not known to hold it");
    session.close();
    let again = Session::open(&root);
    assert_eq!(again.bytes(again.only()), edited);
}

#[test]
fn an_undo_of_a_save_whose_record_is_refused_leaves_the_document_saved_in_its_file() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, _, edited) = session.saved_once("96");
    session.store.fault(Fault::Refuse(|io| match io {
        toshokan::Io::Create { path, .. } => path.as_str().contains("pending/"),
        toshokan::Io::Rename { to, .. } => to.as_str().contains("pending/"),
        _ => false,
    }));
    session.undo();
    session.make_tag("Sunday");
    session.settle();

    assert_eq!(session.said("Undo failed: "), 1);
    assert_eq!(root.read("untitled.ne5p"), edited, "nothing was undone");
    assert_eq!(session.bytes(id), edited);
    assert!(!session.unsaved(id));
}

#[test]
fn a_quit_while_an_undo_of_a_save_waits_to_finish_keeps_the_edit_and_asks_nothing() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (_, made, edited) = session.saved_once("96");
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "untitled.ne5p")));
    session.undo();
    session.refocus();
    assert_eq!(session.bench.browser.asking(), None);
    session.close();

    let again = Session::open(&root);
    assert_eq!(root.read("untitled.ne5p"), made, "the undo is finished");
    let id = again.only();
    assert_eq!(again.bytes(id), edited, "the document holds its edit");
    assert!(again.unsaved(id));
    assert_eq!(again.bench.browser.asking(), None);
}

impl Session {
    /// A program saved once, its save undone, and its redo stopped partway where `stop`
    /// refuses a request: its id, and the file's bytes before and after the save.
    fn redo_stopped(
        &mut self,
        root: &Temp,
        stop: fn(&toshokan::Io) -> bool,
    ) -> (u64, Vec<u8>, Vec<u8>) {
        let (id, made, edited) = self.saved_once("96");
        self.undo();
        assert_eq!(root.read("untitled.ne5p"), made, "the save is undone");
        self.store.fault(Fault::Refuse(stop));
        self.redo();
        (id, made, edited)
    }
}

/// Whether `io` is the first move of a change over `untitled.ne5p`: the file, out to the
/// trash.
fn moves_out(io: &toshokan::Io) -> bool {
    match io {
        toshokan::Io::Rename { from, .. } => from.as_str() == "untitled.ne5p",
        toshokan::Io::Create { path, .. } => path.as_str().contains("/trash/"),
        _ => false,
    }
}

/// Remove the records of the changes each writer of the library at `root` left
/// waiting, which leaves what a record that never landed leaves.
fn drop_pending(root: &Temp) {
    let writers = fs::read_dir(root.at(".drawbar/library/writers.2")).unwrap();
    for writer in writers {
        let pending = writer.unwrap().path().join("pending");
        if pending.exists() {
            fs::remove_dir_all(pending).unwrap();
        }
    }
}

/// Empty the trash of each writer of the library at `root`, so that the next write gives
/// up a change that waits to put back what it holds.
fn drop_trash(root: &Temp) {
    let writers = fs::read_dir(root.at(".drawbar/library/writers.2")).unwrap();
    for writer in writers {
        fs::remove_dir_all(writer.unwrap().path().join("trash")).unwrap();
    }
}

#[test]
fn an_undo_of_a_save_that_stopped_partway_and_never_landed_leaves_the_document_saved() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, _, edited) = session.saved_once("96");
    session.store.fault(Fault::Refuse(moves_out));
    session.undo();
    assert!(session.unsaved(id), "the undo stopped partway");
    drop_pending(&root);
    session.make_tag("Sunday");
    session.settle();

    assert_eq!(root.read("untitled.ne5p"), edited, "nothing was undone");
    assert!(!session.unsaved(id));
    session.bench.workspace.mark_saved(id);
    session.sync();
    assert_eq!(session.said("was not saved"), 0);
}

#[test]
fn a_quit_while_a_redo_of_a_save_waits_to_finish_finishes_it_at_the_next_open() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (_, _, edited) = session.redo_stopped(&root, |io| puts(io, "untitled.ne5p"));
    session.close();

    let again = Session::open(&root);
    assert_eq!(root.read("untitled.ne5p"), edited, "the redo is finished");
    assert_eq!(again.bytes(again.only()), edited);
    assert_eq!(again.bench.browser.asking(), None);
}

#[test]
fn a_quit_while_a_redo_of_a_save_that_never_lands_waits_keeps_the_edit() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (_, made, edited) = session.redo_stopped(&root, moves_out);
    session.close();
    drop_pending(&root);

    let again = Session::open(&root);
    assert_eq!(root.read("untitled.ne5p"), made, "the redo never landed");
    let id = again.only();
    assert_eq!(again.bytes(id), edited, "the edit is kept");
    assert!(again.unsaved(id));
    assert!(again.bench.browser.asking().is_some(), "the user is asked");
}

#[test]
fn a_document_whose_redo_of_a_save_waits_to_finish_makes_no_room_and_keeps_the_edit() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, edited) = session.saved_once("96");
    fs::write(root.at("Other.ne5p"), with_gain(&made, "12")).unwrap();
    session.settle();
    let other = session.named("Other.ne5p");
    session.undo();
    session.store.fault(Fault::Refuse(moves_out));
    session.redo();
    session.later();
    session.store.budget(made.len() as u64 + 1);
    session.read(&[other]);
    let entity = session.bench.workspace.get(id).expect("listed");
    assert!(entity.holds_body(), "only it holds what the redo leaves");
    session.close();
    drop_pending(&root);

    let again = Session::open(&root);
    assert_eq!(root.read("untitled.ne5p"), made, "the redo never landed");
    let id = again.named("untitled.ne5p");
    assert_eq!(again.bytes(id), edited, "the edit is kept");
    assert!(again.unsaved(id));
}

#[test]
fn an_undo_of_a_save_given_up_partway_leaves_the_document_its_edit_unsaved() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, _, edited) = session.saved_once("96");
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "untitled.ne5p")));
    session.undo();
    drop_trash(&root);
    session.make_tag("Sunday");

    assert_eq!(
        session.said("Undo and Redo no longer reach earlier library changes or edits beyond them."),
        1,
        "the undo is given up"
    );
    assert_eq!(session.bytes(id), edited);
    assert!(session.unsaved(id));
}

#[test]
fn a_redo_of_a_save_given_up_partway_keeps_the_edit_through_a_quit() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, _, edited) = session.redo_stopped(&root, |io| puts(io, "untitled.ne5p"));
    drop_trash(&root);
    session.make_tag("Sunday");
    assert_eq!(
        session.said("Undo and Redo no longer reach earlier library changes or edits beyond them."),
        1,
        "the redo is given up"
    );
    assert_eq!(session.bytes(id), edited);
    assert!(session.unsaved(id));
    session.close();

    let again = Session::open(&root);
    assert_eq!(
        again.said("An unsaved edit is waiting for its missing file."),
        1
    );
}

/// Another program puts a file where the undo of a save was putting one back. The library
/// turns read-only until it is opened again, and the document keeps what it held.
#[test]
fn a_file_put_in_the_way_of_the_undo_of_a_save_leaves_the_document_what_it_held() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (_, made, edited) = session.saved_once("96");
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "untitled.ne5p")));
    session.undo();
    fs::write(root.at("untitled.ne5p"), b"theirs").unwrap();
    session.make_tag("Sunday");
    assert!(
        session.store.read_only().is_some(),
        "the undo cannot finish"
    );
    session.close();

    fs::rename(root.at("untitled.ne5p"), root.local().join("theirs")).unwrap();
    let again = Session::open(&root);
    assert_eq!(root.read("untitled.ne5p"), made, "the undo is finished");
    let id = again.only();
    assert_eq!(again.bytes(id), edited, "the document holds its edit");
    assert!(again.unsaved(id));
}

#[test]
fn a_rename_sent_behind_the_undo_of_a_save_leaves_the_file_as_the_undo_did() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, _) = session.saved_once("96");
    let held = session.bench.workspace.working(id);

    session.press(false);
    session
        .bench
        .workspace
        .place(id, LibPath::root().join("Renamed.ne5p"));
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);
    session.decided();
    session.settle();

    let at = session.path(id).expect("placed");
    assert_eq!(root.read(&at), made);
    let entity = session.bench.workspace.get(id).expect("held");
    assert_eq!(*entity.saved.bytes(), made);
    assert_eq!(session.bench.workspace.working(id), held);
    assert_eq!(session.bench.browser.asking(), None);
}

#[test]
fn a_file_deleted_outside_after_the_undo_of_a_save_keeps_the_document() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, edited) = session.saved_once("96");

    let delete = || fs::remove_file(root.at("untitled.ne5p")).unwrap();
    session.undo_then(&root, "untitled.ne5p", &made, delete);

    assert!(session.bench.workspace.get(id).is_some());
    assert_eq!(session.bytes(id), edited);
}

#[test]
fn a_touch_read_while_a_save_is_asked_asks_nothing_and_leaves_it_saved() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    touch(&root, "untitled.ne5p");
    session.store.rescan();
    assert!(session.next(), "the rescan answered, and its read is sent");
    let mine = session.edit(id, "96");
    session.bench.workspace.mark_saved(id);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);
    session.written();
    session.settle();

    assert_eq!(session.said("has changed"), 0);
    assert_eq!(session.bench.browser.asking(), None);
    assert_eq!(root.read("untitled.ne5p"), mine, "the save landed");
    assert!(!session.unsaved(id));
}

#[test]
fn another_writers_change_read_with_the_undo_of_a_save_asks_with_nothing_else_unsaved() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, edited) = session.saved_once("96");
    let theirs = with_gain(&edited, "40");

    let write = || write_later(&root, "untitled.ne5p", &theirs);
    session.undo_then(&root, "untitled.ne5p", &made, write);

    assert_eq!(session.bytes(id), edited);
    assert!(
        session.bench.browser.asking().is_some(),
        "the user is asked"
    );
}

#[test]
fn a_document_reads_unsaved_to_the_quit_and_the_memory_limit_once_its_save_is_undone() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, _, _) = session.saved_once("96");
    assert!(session.bench.workspace.evictable(id).is_some());
    let Bench {
        workspace, browser, ..
    } = &session.bench;
    assert!(!session.store.losing(workspace, browser));

    session.press(false);
    while session.store.changing() {
        assert!(session.next(), "the undo answered");
    }

    assert!(session.unsaved(id));
    assert_eq!(session.bench.workspace.evictable(id), None);
    let Bench {
        workspace, browser, ..
    } = &session.bench;
    assert!(session.store.losing(workspace, browser));
}

#[test]
fn two_saves_undone_in_quick_succession_leave_the_first_file_and_the_last_edit() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, _) = session.saved_once("96");
    let last = session.edit(id, "12");
    session.bench.workspace.mark_saved(id);
    session.sync();

    session.press(false);
    while session.store.changing() {
        assert!(session.next(), "the first undo answered");
    }
    session.press(false);
    session.decided();
    session.settle();

    assert_eq!(root.read("untitled.ne5p"), made);
    let entity = session.bench.workspace.get(id).expect("held");
    assert_eq!(*entity.saved.bytes(), made);
    assert_eq!(session.bytes(id), last);
    assert_eq!(session.bench.browser.asking(), None);
}

#[test]
fn an_undo_of_a_save_finished_by_a_change_that_fails_moves_only_the_baseline() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, other) = (session.create(), session.create());
    session.sync();
    assert_eq!(session.path(id).as_deref(), Some("untitled.ne5p"));
    let made = session.bytes(id);
    session.edit(id, "96");
    session.bench.workspace.mark_saved(id);
    session.sync();
    let held = session.bench.workspace.working(id);
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "untitled.ne5p")));
    session.undo();
    let path = session.path(other).expect("placed");
    fs::write(root.at(&path), b"theirs").unwrap();
    session.edit(other, "40");
    session.bench.workspace.mark_saved(other);
    session.decided();
    session.settle();

    assert_eq!(root.read("untitled.ne5p"), made, "the undo is finished");
    assert_eq!(
        session.said("was not saved"),
        1,
        "the change that finished it failed"
    );
    let entity = session.bench.workspace.get(id).expect("held");
    assert_eq!(*entity.saved.bytes(), made);
    assert_eq!(session.bench.workspace.working(id), held);
}

#[test]
fn a_resting_instrument_read_again_unchanged_keeps_what_it_holds() {
    let root = Temp::new();
    let (mut session, id, _) = resting_sample(&root);
    let sets = vec![("name".to_string(), "Vibes".to_string())];
    let edit = Some(crate::rewrite::Edit::Sample(sets));
    session.bench.workspace.hold_edit(id, edit, Cause::User);
    let held = session.bench.workspace.working(id);

    touch(&root, "Zoned.nsmp");
    session.refocus();

    assert_eq!(session.bench.workspace.working(id), held);
}

#[test]
fn an_undo_of_a_save_whose_answer_is_lost_keeps_what_the_document_holds() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, edited) = session.saved_once("96");
    session.store.fault(Fault::Unread);
    session.press(false);
    session.decided();
    assert!(session.unsaved(id), "what its file holds is not known");
    session.settle();

    assert_eq!(root.read("untitled.ne5p"), made, "the undo landed");
    assert_eq!(session.bytes(id), edited);
    assert!(session.unsaved(id), "it holds what its file does not");
    assert_eq!(session.bench.browser.asking(), None);
    session.refocus();
    session.read_all();
    assert_eq!(session.bytes(id), edited);
    assert!(session.unsaved(id));
}

#[test]
fn a_redo_of_a_save_whose_answer_is_lost_reads_saved_once_its_file_holds_what_it_does() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, _, edited) = session.saved_once("96");
    session.undo();
    session.settle();
    session.store.fault(Fault::Unread);
    session.press(true);
    session.decided();
    session.settle();

    assert_eq!(root.read("untitled.ne5p"), edited, "the redo landed");
    assert_eq!(session.bytes(id), edited);
    assert!(!session.unsaved(id));
    assert_eq!(session.bench.browser.asking(), None);
}

#[test]
fn a_save_whose_answer_is_lost_reads_saved_once_its_file_holds_what_it_does() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    session.store.fault(Fault::Unread);
    let edited = session.edit(id, "96");
    session.bench.workspace.mark_saved(id);
    session.sync();
    session.settle();

    assert_eq!(root.read("untitled.ne5p"), edited, "the save landed");
    assert_eq!(session.bytes(id), edited);
    assert!(!session.unsaved(id));
    assert_eq!(session.bench.browser.asking(), None);
}

#[test]
fn an_edit_made_back_while_a_save_whose_answer_is_lost_was_written_is_kept_unsaved() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, _, first) = session.saved_once("96");
    session.settle();
    session.store.fault(Fault::Unread);
    let second = session.edit(id, "40");
    session.bench.workspace.mark_saved(id);
    let Bench {
        workspace,
        browser,
        log,
        ..
    } = &mut session.bench;
    assert!(session.store.sync(workspace, browser, Pass::Last));
    workspace.replace_bytes(id, first.clone(), Cause::User, log);
    session.settle();
    assert_eq!(root.read("untitled.ne5p"), second, "the save landed");
    assert_eq!(session.bytes(id), first, "the edit made since is kept");
    assert!(session.unsaved(id), "it holds what its file does not");
}

#[test]
fn an_undo_of_a_save_finished_by_a_change_whose_answer_is_lost_keeps_what_the_document_holds() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, edited) = session.saved_once("96");
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "untitled.ne5p")));
    session.undo();
    session.store.fault(Fault::Unread);
    session.make_tag("Sunday");
    session.settle();

    assert_eq!(root.read("untitled.ne5p"), made, "the undo is finished");
    assert_eq!(session.bytes(id), edited);
    assert!(session.unsaved(id));
}

#[test]
fn the_undo_of_a_save_leaves_a_document_let_go_of_since_to_read_the_file_again() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (a, b) = (session.create(), session.create());
    session.sync();
    let made = session.bytes(b);
    for id in [a, b] {
        session.edit(id, "96");
        session.bench.workspace.mark_saved(id);
    }
    session.sync();
    session.later();
    fs::write(root.at("Other.ne5p"), with_gain(&made, "12")).unwrap();
    session.settle();
    let other = session.named("Other.ne5p");
    let unread = |session: &Session| {
        let entity = session.bench.workspace.get(b).expect("listed");
        entity.unread()
    };
    session.store.budget(made.len() as u64 + 1);
    session.read(&[other]);
    assert!(unread(&session), "b is let go of");

    session.undo();
    assert!(unread(&session), "the undo puts no baseline on it");
    session.settle();
    session.later();
    session.read(&[b]);
    assert_eq!(session.bytes(b), made);
    assert!(!session.unsaved(b));
    let renamed = LibPath::root().join("Renamed.ne5p");
    session.bench.workspace.place(b, renamed);
    session.sync();
    assert_eq!(root.read("Renamed.ne5p"), made, "the rename is not refused");
}

#[test]
fn a_document_read_again_after_the_undo_of_its_save_makes_room_as_any_clean_one_does() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (a, b) = (session.create(), session.create());
    session.sync();
    let made = session.bytes(b);
    session.edit(b, "96");
    session.bench.workspace.mark_saved(b);
    session.sync();
    session.later();
    fs::write(root.at("Other.ne5p"), with_gain(&made, "12")).unwrap();
    session.settle();
    let other = session.named("Other.ne5p");
    let unread = |session: &Session, id: u64| {
        let entity = session.bench.workspace.get(id).expect("listed");
        entity.unread()
    };
    session.store.budget(made.len() as u64 + 1);
    session.read(&[other]);
    assert!(unread(&session, a) && unread(&session, b), "both made room");

    session.undo();
    session.settle();
    session.later();
    session.read(&[b]);
    assert_eq!(session.bytes(b), made);
    session.later();
    session.read(&[a]);

    assert!(unread(&session, b), "b is let go of for a");
    assert!(!unread(&session, a));
}

#[test]
fn a_document_counted_unsaved_until_its_file_is_read_makes_room_once_it_reads_saved() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (a, b) = (session.create(), session.create());
    session.sync();
    let made = session.bytes(b);
    let name = session.path(b).expect("b has a file");
    fs::write(root.at("Other.ne5p"), with_gain(&made, "12")).unwrap();
    session.settle();
    let other = session.named("Other.ne5p");
    session.later();
    session.store.budget(made.len() as u64 + 1);
    session.read(&[other]);
    session.later();
    session.read(&[b]);

    session.bench.workspace.unfile(b);
    assert!(session.unsaved(b));
    touch(&root, &name);
    session.settle();
    assert!(!session.unsaved(b), "its file holds what it does");
    session.later();
    session.read(&[a]);

    let unread = |id: u64| session.bench.workspace.get(id).expect("listed").unread();
    assert!(unread(b), "b is let go of for a");
    assert!(!unread(a));
}

#[test]
fn a_document_let_go_of_before_a_lost_undo_of_its_save_still_follows_an_outside_change() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, _) = session.saved_once("96");
    session.later();
    fs::write(root.at("Other.ne5p"), with_gain(&made, "12")).unwrap();
    session.settle();
    let other = session.named("Other.ne5p");
    session.store.budget(made.len() as u64 + 1);
    session.read(&[other]);
    assert!(session.bench.workspace.get(id).unwrap().unread());
    session.store.fault(Fault::Unread);
    session.press(false);
    session.decided();
    session.settle();
    assert_eq!(root.read("untitled.ne5p"), made, "the undo landed");
    session.later();
    session.read(&[id]);
    assert_eq!(session.bytes(id), made);
    assert!(!session.unsaved(id));

    let theirs = with_gain(&made, "30");
    write_later(&root, "untitled.ne5p", &theirs);
    session.refocus();

    assert_eq!(session.bytes(id), theirs, "it holds no edit, so it follows");
    assert!(!session.unsaved(id));
}

/// The save is sent against the file as it was before the lost save, so it is refused.
/// Nothing is asked about drawbar's own save, and saving again writes the edit.
#[test]
fn a_save_sent_while_the_file_of_a_lost_save_is_read_again_asks_nothing() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, _, _) = session.saved_once("96");
    session.settle();
    session.store.fault(Fault::Unread);
    let lost = session.edit(id, "40");
    session.bench.workspace.mark_saved(id);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    assert!(session.store.sync(workspace, browser, Pass::Last));
    while session.bench.workspace.saves_asked(id) {
        assert!(session.next(), "the lost save answered");
    }
    let third = session.edit(id, "70");
    session.bench.workspace.mark_saved(id);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    assert!(session.store.sync(workspace, browser, Pass::Last));
    session.settle();

    assert_eq!(session.bench.browser.asking(), None);
    assert_eq!(root.read("untitled.ne5p"), lost, "the lost save had landed");
    assert_eq!(session.bytes(id), third, "the edit is kept");
    assert!(session.unsaved(id));
    session.bench.workspace.mark_saved(id);
    session.sync();
    assert_eq!(root.read("untitled.ne5p"), third, "saving again writes it");
    assert!(!session.unsaved(id));
}

#[test]
fn a_document_let_go_of_while_its_file_is_read_again_takes_what_the_file_holds() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, _, first) = session.saved_once("96");
    session.settle();
    session.store.fault(Fault::Unread);
    let second = session.edit(id, "40");
    session.bench.workspace.mark_saved(id);
    let Bench {
        workspace,
        browser,
        log,
        ..
    } = &mut session.bench;
    assert!(session.store.sync(workspace, browser, Pass::Last));
    workspace.replace_bytes(id, first, Cause::User, log);
    while session.bench.workspace.saves_asked(id) {
        assert!(session.next(), "the lost save answered");
    }
    session.later();
    assert!(
        session.bench.workspace.evict(id).is_some(),
        "it is let go of"
    );

    session.settle();
    session.read(&[id]);

    assert_eq!(session.bytes(id), second, "it holds what its file does");
    assert!(!session.unsaved(id));
}

#[test]
fn with_two_changes_in_flight_a_save_is_named_by_the_one_that_made_it() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (a, b) = (session.create(), session.create());
    session.sync();
    session.edit(a, "96");
    session.bench.workspace.mark_saved(a);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);
    let renamed = LibPath::root().join("Renamed.ne5p");
    session.bench.workspace.place(b, renamed);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);
    session.decided();
    session.undo();

    let saved = session.saved_by_next_undo();
    let ids: Vec<u64> = saved.iter().map(|saved| saved.id).collect();
    assert_eq!(ids, [a]);
}

#[test]
fn an_undo_of_a_save_that_stops_partway_keeps_no_draft_of_a_document_let_go_of() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, made, _) = session.saved_once("96");
    session.settle();
    session.later();
    assert!(
        session.bench.workspace.evict(id).is_some(),
        "it is let go of"
    );
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "untitled.ne5p")));
    session.undo();
    session.close();

    let mut again = Session::open(&root);
    assert_eq!(root.read("untitled.ne5p"), made, "the undo is finished");
    let id = again.only();
    again.read(&[id]);
    assert_eq!(again.said("has the unsaved edit it had"), 0);
    assert_eq!(
        again.bytes(id),
        made,
        "the document holds what its file does"
    );
    assert!(!again.unsaved(id));
}

#[test]
fn a_rescan_while_an_undo_of_a_save_waits_to_finish_leaves_the_edit_unsaved_and_kept() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let made = session.bytes(id);
    let mut longer = with_gain(&made, "96");
    longer.push(0);
    session.save(id, &longer);
    session.sync();
    assert_eq!(session.saved_by_next_undo().len(), 1, "a save undo takes");
    session
        .store
        .fault(Fault::Refuse(|io| puts(io, "untitled.ne5p")));
    session.undo();
    assert!(session.unsaved(id), "the undo stopped partway");
    session.refocus();
    session.make_tag("Sunday");
    session.settle();

    assert_eq!(root.read("untitled.ne5p"), made, "the undo is finished");
    assert_eq!(session.said("Finished saving"), 0, "nothing was saved");
    assert_eq!(session.bytes(id), longer);
    assert!(session.unsaved(id));
    session.close();
    let again = Session::open(&root);
    assert_eq!(again.bytes(again.only()), longer, "the edit is kept");
}

/// Let the trash of each writer of the library at `root` take a file, or refuse each one.
#[cfg(unix)]
fn trash_takes(root: &Temp, takes: bool) {
    use std::os::unix::fs::PermissionsExt;
    let mode = if takes { 0o755 } else { 0o555 };
    let writers = fs::read_dir(root.at(".drawbar/library/writers.2")).unwrap();
    for writer in writers {
        let trash = writer.unwrap().path().join("trash");
        fs::set_permissions(trash, fs::Permissions::from_mode(mode)).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn an_answer_lost_while_an_undo_of_a_save_still_waits_keeps_the_edit_through_a_quit() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (_, made, edited) = session.saved_once("96");
    session.store.fault(Fault::Refuse(moves_out));
    session.undo();
    trash_takes(&root, false);
    session.store.fault(Fault::Unread);
    session.make_tag("Sunday");
    session.settle();
    assert_eq!(root.read("untitled.ne5p"), edited, "the undo still waits");
    session.close();
    trash_takes(&root, true);

    let again = Session::open(&root);
    assert_eq!(root.read("untitled.ne5p"), made, "the undo is finished");
    let id = again.only();
    assert_eq!(again.bytes(id), edited, "the document holds its edit");
    assert!(again.unsaved(id));
}

#[cfg(unix)]
#[test]
fn an_open_that_cannot_finish_an_undo_of_a_save_keeps_the_edit_for_the_open_that_does() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let (_, made, edited) = session.saved_once("96");
    session.store.fault(Fault::Refuse(moves_out));
    session.undo();
    trash_takes(&root, false);
    session.close();

    let blocked = Session::open(&root);
    assert_eq!(root.read("untitled.ne5p"), edited, "the undo still waits");
    let id = blocked.only();
    assert_eq!(blocked.bytes(id), edited);
    assert!(!blocked.unsaved(id), "its file holds it");
    assert_eq!(blocked.said("has the unsaved edit it had"), 0);
    blocked.close();
    trash_takes(&root, true);

    let again = Session::open(&root);
    assert_eq!(root.read("untitled.ne5p"), made, "the undo is finished");
    let id = again.only();
    assert_eq!(again.bytes(id), edited, "the document holds its edit");
    assert!(again.unsaved(id));
}

#[cfg(unix)]
#[test]
fn a_file_that_does_not_read_once_its_undo_never_landed_is_read_again_with_the_folder() {
    use std::os::unix::fs::PermissionsExt;

    let root = Temp::new();
    let mut session = Session::open(&root);
    let (id, _, edited) = session.saved_once("96");
    session.store.fault(Fault::Refuse(moves_out));
    session.undo();
    drop_pending(&root);
    let mode = |mode| {
        let file = root.at("untitled.ne5p");
        fs::set_permissions(file, fs::Permissions::from_mode(mode)).unwrap();
    };
    mode(0o000);
    session.make_tag("Sunday");
    session.settle();
    assert!(session.unsaved(id), "what its file holds is not known");
    mode(0o644);
    session.refocus();
    session.settle();

    assert_eq!(root.read("untitled.ne5p"), edited, "nothing was undone");
    assert!(!session.unsaved(id));
    session.bench.workspace.mark_saved(id);
    session.sync();
    assert_eq!(session.said("was not saved"), 0);
}

fn electro(serial: &str) -> Keyboard {
    Keyboard {
        model: "Nord Electro 5".into(),
        serial: Some(serial.into()),
        kind: None,
    }
}

fn program_at(slot: u32) -> link::Held {
    let base = Print { crc: 7, len: 121 };
    link::Held::new(ObjectClass::Program, Location { bank: 0, slot }, "", base).unwrap()
}

impl Session {
    fn links(&self, id: u64) -> Vec<Link> {
        self.bench.workspace.get(id).expect("held").links.clone()
    }

    fn link(&mut self, id: u64, keyboard: &Keyboard, held: link::Held) {
        self.bench.workspace.link(id, keyboard, held);
        self.decided();
    }

    fn unlink(&mut self, id: u64, keyboard: &Keyboard, apart: bool) {
        match apart {
            true => self.bench.workspace.keep_off(id, keyboard),
            false => self.bench.workspace.unlink(id, keyboard),
        }
        self.decided();
    }
}

#[test]
fn a_link_follows_its_file_through_a_rename_and_a_reopen() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.link(id, &electro("A1"), program_at(6));
    let linked = session.links(id);
    assert_eq!(linked.len(), 1);

    let to = LibPath::root().join("Tine.ne5p");
    session.bench.workspace.place(id, to);
    session.sync();
    assert_eq!(session.path(id).as_deref(), Some("Tine.ne5p"));
    assert_eq!(session.links(id), linked);
    session.close();

    let again = Session::open(&root);
    assert_eq!(again.links(again.named("Tine.ne5p")), linked);
}

#[test]
fn linking_a_file_the_library_knows_nothing_of_adopts_it() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::listed(&root);
    let id = session.only();
    assert!(matches!(session.store.key(id), Some(Key::File(_))));
    session.link(id, &electro("A1"), program_at(6));
    assert!(matches!(session.store.key(id), Some(Key::Entity(_))));
    let linked = session.links(id);
    session.close();

    let again = Session::listed(&root);
    assert_eq!(again.links(again.only()), linked);
}

#[test]
fn unlinking_removes_the_link_and_unlinking_apart_keeps_the_file_off_its_keyboard() {
    let root = Temp::new();
    let (here, there) = (electro("A1"), electro("B2"));
    let mut session = Session::open(&root);
    let id = session.create();
    session.link(id, &here, program_at(6));
    session.link(id, &there, program_at(6));
    session.unlink(id, &here, false);
    session.unlink(id, &there, true);
    session.close();

    let again = Session::open(&root);
    let entity = again.bench.workspace.get(again.only()).unwrap();
    assert_eq!(
        (entity.held_on(&here), entity.kept_off(&here)),
        (None, false)
    );
    assert_eq!(
        (entity.held_on(&there), entity.kept_off(&there)),
        (None, true)
    );
}

#[test]
fn a_slot_a_second_file_is_linked_to_is_no_longer_the_first_files_after_a_reopen() {
    let root = Temp::new();
    let (here, there) = (electro("A1"), electro("B2"));
    let mut session = Session::open(&root);
    let first = session.create();
    let second = session.create();
    session.link(first, &here, program_at(6));
    session.link(first, &there, program_at(6));
    session.link(second, &here, program_at(6));
    let names = [first, second].map(|id| session.bench.workspace.get(id).unwrap().name.clone());
    session.close();

    let again = Session::open(&root);
    let [first, second] = names.map(|name| again.named(&name));
    let first = again.bench.workspace.get(first).unwrap();
    let second = again.bench.workspace.get(second).unwrap();
    assert_eq!(first.held_on(&here), None);
    assert_eq!(first.held_on(&there), Some(&program_at(6)));
    assert_eq!(second.held_on(&here), Some(&program_at(6)));
}

#[test]
fn another_drawbars_link_shows_once_its_change_is_read() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut first = Session::listed(&root);
    let mut second = Session::listed(&root);
    let theirs = second.only();
    second.link(theirs, &electro("A1"), program_at(6));

    let ours = first.only();
    assert_eq!(first.links(ours), [], "not read yet");
    first.refresh();
    assert_eq!(first.links(ours), second.links(theirs));
}

#[test]
fn a_link_made_here_outlasts_the_answers_that_come_before_it_is_kept() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session
        .bench
        .workspace
        .link(id, &electro("A1"), program_at(6));
    let linked = session.links(id);
    let Bench {
        workspace, browser, ..
    } = &mut session.bench;
    session.store.sync(workspace, browser, Pass::Files);
    while session.store.deciding() {
        assert!(session.next(), "the library answered");
        assert_eq!(session.links(id), linked, "while its file is written");
    }
    session.close();

    let again = Session::open(&root);
    assert_eq!(again.links(again.only()), linked);
}

#[test]
fn a_file_sent_to_a_slot_is_linked_there_after_a_reopen() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    let class = ObjectClass::Program;
    let at = Location::from_user(8, 1);
    session.bench.device.pretend_attached();
    let keyboard = session.bench.device.state.keyboard().cloned().unwrap();
    let sent = session.bench.workspace.get(id).unwrap().bytes.to_vec();
    session
        .bench
        .device
        .pretend(crate::device::DeviceEvent::Sent {
            id,
            class,
            at,
            name: "Sent.ne5p".into(),
            sent: crate::device::Payload::Bytes(sent),
        });
    let Bench {
        log,
        workspace,
        tabs,
        queue,
        device,
        ..
    } = &mut session.bench;
    device.poll(log, workspace, tabs, queue);
    session.decided();
    let name = session.bench.workspace.get(id).unwrap().name.clone();
    session.close();

    let again = Session::open(&root);
    let entity = again.bench.workspace.get(again.named(&name)).unwrap();
    let held = entity.held_on(&keyboard).expect("still linked");
    assert_eq!(held.spot, Spot::at(at));
}

#[test]
fn links_stored_without_a_kind_are_kept_for_the_keyboard_whose_slots_they_know() {
    let root = Temp::new();
    for name in ["Grand.ne5p", "Tine.ne5p"] {
        fs::write(root.at(name), Fresh::Program.bytes().unwrap()).unwrap();
    }
    let of = |kind| Keyboard {
        model: "Nord Electro 5".into(),
        serial: None,
        kind,
    };
    let agreed = program_at(6).agreed(Print { crc: 8, len: 121 }, "");
    let mut older = Session::listed(&root);
    let (grand, tine) = (older.named("Grand.ne5p"), older.named("Tine.ne5p"));
    older.link(grand, &of(None), program_at(6));
    older.link(grand, &of(None), agreed.clone());
    older.unlink(tine, &of(None), true);
    older.close();

    let mut session = Session::listed(&root);
    let class = ObjectClass::Program;
    session.bench.device.pretend_geometry(class, &[("A", 7)]);
    let mut slots = [None; 7];
    slots[6] = Some(("", 7));
    session.bench.device.pretend_bodies(class, 1, &slots);
    session.bench.device.pretend_kind(Some(0));
    session.heard();
    session.decided();
    session.close();

    let again = Session::listed(&root);
    let entity = |name| again.bench.workspace.get(again.named(name)).unwrap();
    let (grand, tine) = (entity("Grand.ne5p"), entity("Tine.ne5p"));
    assert_eq!((grand.links.len(), tine.links.len()), (1, 1));
    assert_eq!(grand.held_on(&of(Some(0))), Some(&agreed));
    assert!(tine.kept_off(&of(Some(0))));
    assert_eq!(grand.link_on(&of(Some(2))), None);
    assert!(tine.kept_off(&of(Some(2))), "a keep-off stays any kind's");
}

#[test]
fn a_link_kept_on_one_keyboard_leaves_the_link_another_drawbar_kept_on_another() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let (here, there) = (electro("A1"), electro("B2"));
    let mut first = Session::listed(&root);
    let mut second = Session::listed(&root);
    first.link(first.only(), &here, program_at(6));
    second.link(second.only(), &there, program_at(7));
    first.refresh();
    let grand = first.bench.workspace.get(first.only()).unwrap();
    assert_eq!(grand.held_on(&here), Some(&program_at(6)));
    assert_eq!(grand.held_on(&there), Some(&program_at(7)));
}

/// How many entries this library's writers logged under `label`.
fn logged(root: &Temp, label: &str) -> usize {
    let entry = format!(r#""label":"{label}""#);
    let writers = fs::read_dir(root.at(".drawbar/library/writers.2")).unwrap();
    let segments = writers.flat_map(|writer| fs::read_dir(writer.unwrap().path()).unwrap());
    let segments = segments.map(|segment| segment.unwrap().path());
    let text = segments.filter_map(|segment| fs::read_to_string(segment).ok());
    text.map(|text| text.lines().filter(|line| line.contains(&entry)).count())
        .sum()
}

#[test]
fn links_changed_in_one_pass_are_kept_as_one_change() {
    let root = Temp::new();
    for name in ["Grand.ne5p", "Tine.ne5p"] {
        fs::write(root.at(name), Fresh::Program.bytes().unwrap()).unwrap();
    }
    let here = electro("A1");
    let mut session = Session::listed(&root);
    let (grand, tine) = (session.named("Grand.ne5p"), session.named("Tine.ne5p"));
    session.bench.workspace.link(grand, &here, program_at(6));
    session.link(tine, &here, program_at(7));
    assert_eq!(logged(&root, "Link"), 1);
    session.close();

    let again = Session::listed(&root);
    let held = |name| {
        again
            .bench
            .workspace
            .get(again.named(name))
            .unwrap()
            .held_on(&here)
    };
    assert_eq!(held("Grand.ne5p"), Some(&program_at(6)));
    assert_eq!(held("Tine.ne5p"), Some(&program_at(7)));
}

#[test]
fn undoing_the_tag_that_made_an_entity_of_a_linked_file_keeps_its_links() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let (here, there) = (electro("A1"), electro("B2"));
    let mut session = Session::listed(&root);
    let id = session.only();
    session.tag(&[id], "Live");
    session.link(id, &here, program_at(6));
    session.unlink(id, &there, true);
    let linked = session.links(id);
    session.undo();
    assert_eq!(session.worn(id), Vec::<String>::new());
    assert_eq!(session.links(id), linked, "undone");
    session.redo();
    assert_eq!(session.worn(id), ["Live"]);
    assert_eq!(session.links(id), linked, "redone");
    session.close();

    let again = Session::listed(&root);
    assert_eq!(again.links(again.only()), linked);
}

#[test]
fn a_link_made_where_the_library_cannot_keep_it_stays_for_the_session_and_is_said_once() {
    let (root, _) = newer_drawbar_wrote();
    for name in ["Grand.ne5p", "Tine.ne5p"] {
        fs::write(root.at(name), Fresh::Program.bytes().unwrap()).unwrap();
    }
    let here = electro("A1");
    let mut session = Session::listed(&root);
    assert!(session.store.read_only().is_some());
    let (grand, tine) = (session.named("Grand.ne5p"), session.named("Tine.ne5p"));
    session.link(grand, &here, program_at(6));
    session.link(tine, &here, program_at(7));
    session.refresh();
    let held = |id| {
        session
            .bench
            .workspace
            .get(id)
            .unwrap()
            .held_on(&here)
            .cloned()
    };
    assert_eq!(held(grand), Some(program_at(6)));
    assert_eq!(held(tine), Some(program_at(7)));
    assert_eq!(
        session.said("The links are kept only until drawbar closes"),
        1
    );
}

impl Session {
    /// Drain what the instrument reported, as a frame does.
    fn heard(&mut self) {
        let Bench {
            log,
            workspace,
            tabs,
            queue,
            device,
            ..
        } = &mut self.bench;
        device.poll(log, workspace, tabs, queue);
    }
}

#[test]
fn bringing_in_a_slot_is_one_undo_and_once_undone_the_file_is_newer_and_stays_here() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let old = root.read("untitled.ne5p");
    let new = with_gain(&old, "96");
    let class = ObjectClass::Program;
    let at = Location::from_user(1, 1);
    let print = |bytes: &[u8]| crate::workspace::print_of(bytes).unwrap();
    let device = &mut session.bench.device;
    device.pretend_partitions(&crate::device::ELECTRO5);
    device.pretend_geometry(class, &[("A", 1)]);
    device.pretend_bodies(class, 1, &[Some(("untitled", print(&new).crc))]);
    let keyboard = device.state.keyboard().cloned().unwrap();
    let held = link::Held::new(class, at, "", print(&old)).unwrap();
    session.link(id, &keyboard, held);
    session.heard();
    session.bench.sync();
    session
        .bench
        .device
        .pretend(crate::device::DeviceEvent::Got {
            info: crate::device::reported(at, "untitled"),
            origin: Origin::Device { class, at },
            bytes: new.clone(),
            why: crate::device::Purpose::Pull,
        });
    session.heard();
    session.decided();
    assert_eq!(root.read("untitled.ne5p"), new, "brought in");
    let standing = |session: &Session| {
        let entity = session.bench.workspace.get(id).unwrap();
        crate::device::standing_of(&session.bench.device.state, entity).map(|it| it.standing)
    };
    assert_eq!(standing(&session), Some(crate::link::Standing::Same));

    session.undo();
    session.refocus();
    session.read_all();
    assert_eq!(root.read("untitled.ne5p"), old, "one step takes it back");
    assert_eq!(session.only(), id);
    assert_eq!(session.bytes(id), old);
    let unsaved = session.bench.workspace.get(id).unwrap().is_unsaved();
    assert!(!unsaved, "the document took its file back");
    assert_eq!(standing(&session), Some(crate::link::Standing::Ahead));
    session.heard();
    let pulls = session.bench.device.queued().into_iter().filter(|cmd| {
        matches!(
            cmd,
            crate::device::DeviceCmd::Get {
                why: crate::device::Purpose::Pull,
                ..
            }
        )
    });
    assert_eq!(pulls.count(), 1, "not brought in again");
}

/// Another program's write, made once the library has put a saved file in place and
/// before the save is answered: the file, and the bytes written to it.
static WRITTEN_AFTER_THE_PUT: std::sync::Mutex<Option<(std::path::PathBuf, Vec<u8>)>> =
    std::sync::Mutex::new(None);

fn writes_after_the_put(io: &toshokan::Io) -> bool {
    let logs = matches!(io, toshokan::Io::Append { .. });
    let mut written = WRITTEN_AFTER_THE_PUT.lock().unwrap();
    if let Some((path, bytes)) = written.take_if(|_| logs) {
        fs::write(&path, bytes).unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(2);
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(later).unwrap();
    }
    false
}

#[test]
fn a_file_another_program_writes_as_its_save_is_answered_is_seen_to_have_changed() {
    let root = Temp::new();
    let mut session = Session::open(&root);
    let id = session.create();
    session.sync();
    let made = root.read("untitled.ne5p");
    let (mine, theirs) = (with_gain(&made, "96"), with_gain(&made, "40"));
    *WRITTEN_AFTER_THE_PUT.lock().unwrap() = Some((root.at("untitled.ne5p"), theirs.clone()));
    session.store.fault(Fault::Refuse(writes_after_the_put));

    let log = &mut session.bench.log;
    session
        .bench
        .workspace
        .replace_bytes(id, mine, Cause::User, log);
    session.bench.workspace.mark_saved(id);
    session.sync();
    assert!(
        root.read("untitled.ne5p") == theirs,
        "their write is on disk"
    );

    session.refocus();

    assert!(
        session.bytes(id) == theirs,
        "the document shows what its file holds"
    );
}

const fn print(crc: u32) -> Print {
    Print { crc, len: 121 }
}

/// The link at `slot` once its file and slot agreed on each checksum of `crcs` in turn.
fn synced(slot: u32, crcs: std::ops::RangeInclusive<u32>) -> link::Held {
    crcs.fold(program_at(slot), |held, crc| {
        held.agreed(Print { crc, len: 121 }, "")
    })
}

/// Two drawbars on `root`, the second with its own state at `local`, that each linked
/// Grand.ne5p before either saw the other's link, as while a sync is paused: here on
/// `ours`, there on `theirs`.
fn linked_unseen(root: &Temp, local: &Temp, ours: &Keyboard, theirs: &Keyboard) -> [Session; 2] {
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut here = Session::listed(root);
    let mut there = Session::elsewhere(root, local);
    let grand = here.named("Grand.ne5p");
    here.link(grand, ours, program_at(6));
    let grand = there.named("Grand.ne5p");
    unseen(root, || there.link(grand, theirs, program_at(9)));
    [here, there]
}

/// Two drawbars on `root` that both read Grand.ne5p linked to slot 6 on A1 and slot 9 on
/// B2.
fn linked_on_two(root: &Temp, local: &Temp) -> [Session; 2] {
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut here = Session::listed(root);
    let grand = here.only();
    here.link(grand, &electro("A1"), program_at(6));
    here.link(grand, &electro("B2"), program_at(9));
    let there = Session::elsewhere(root, local);
    assert_eq!(there.links(there.only()), here.links(grand));
    [here, there]
}

/// How many of `sessions` logged that they joined the entities two drawbars made of
/// Grand.ne5p.
fn joins_said(sessions: &[&Session]) -> usize {
    let joined = "Two sets of tags on “Grand.ne5p” were joined.";
    sessions.iter().map(|session| session.said(joined)).sum()
}

fn held_on(session: &Session, keyboard: &str) -> Option<link::Held> {
    let entity = session.bench.workspace.get(session.only()).unwrap();
    entity.held_on(&electro(keyboard)).cloned()
}

#[test]
fn a_file_two_drawbars_each_linked_unseen_keeps_both_links_once_they_are_joined() {
    let (root, other) = (Temp::new(), Temp::new());
    let [mut here, mut there] = linked_unseen(&root, &other, &electro("A1"), &electro("B2"));
    here.refresh();
    there.refresh();
    assert_eq!(
        joins_said(&[&here, &there]),
        1,
        "one drawbar joined the two"
    );
    for session in [&here, &there] {
        assert_eq!(held_on(session, "A1"), Some(program_at(6)));
        assert_eq!(held_on(session, "B2"), Some(program_at(9)));
    }
    here.close();
    there.close();
    let again = Session::listed(&root);
    assert_eq!(held_on(&again, "A1"), Some(program_at(6)));
    assert_eq!(held_on(&again, "B2"), Some(program_at(9)));
}

#[test]
fn a_file_two_drawbars_each_linked_unseen_on_one_keyboard_shows_one_link_to_both() {
    let (root, other) = (Temp::new(), Temp::new());
    let [mut here, mut there] = linked_unseen(&root, &other, &electro("A1"), &electro("A1"));
    here.refresh();
    there.refresh();
    here.refresh();
    let shown = here.links(here.only());
    let either = [program_at(6), program_at(9)].map(Some);
    assert!(
        matches!(&shown[..], [link] if either.contains(&link.held)),
        "one of the two links: {shown:?}"
    );
    assert_eq!(there.links(there.only()), shown);
    here.close();
    there.close();
    let again = Session::listed(&root);
    assert_eq!(again.links(again.only()), shown);
}

#[test]
fn a_sync_here_and_a_link_to_another_keyboard_there_unseen_both_stay() {
    let (root, other) = (Temp::new(), Temp::new());
    let [mut here, mut there] = linked_on_two(&root, &other);
    let (ours, theirs) = (here.only(), there.only());
    here.link(ours, &electro("A1"), synced(6, 1..=1));
    there.link(theirs, &electro("C3"), program_at(3));
    here.refresh();
    there.refresh();
    for session in [&here, &there] {
        assert_eq!(held_on(session, "A1"), Some(synced(6, 1..=1)));
        assert_eq!(held_on(session, "B2"), Some(program_at(9)));
        assert_eq!(held_on(session, "C3"), Some(program_at(3)));
    }
    here.link(ours, &electro("A1"), synced(6, 1..=2));
    there.refresh();
    here.close();
    for session in [&there, &Session::listed(&root)] {
        assert_eq!(held_on(session, "A1"), Some(synced(6, 1..=2)));
        assert_eq!(held_on(session, "B2"), Some(program_at(9)));
        assert_eq!(held_on(session, "C3"), Some(program_at(3)));
    }
}

#[test]
fn two_drawbars_that_each_settle_links_left_apart_show_the_same_links() {
    let (root, other) = (Temp::new(), Temp::new());
    let [mut here, mut there] = linked_on_two(&root, &other);
    let (ours, theirs) = (here.only(), there.only());
    here.link(ours, &electro("A1"), synced(6, 1..=1));
    there.link(theirs, &electro("B2"), synced(9, 1..=1));
    here.refresh();
    there.refresh();
    here.link(ours, &electro("C3"), program_at(3));
    there.link(theirs, &electro("D4"), program_at(4));
    here.refresh();
    there.refresh();
    for session in [&here, &there] {
        assert_eq!(held_on(session, "A1"), Some(synced(6, 1..=1)));
        assert_eq!(held_on(session, "B2"), Some(synced(9, 1..=1)));
        assert_eq!(held_on(session, "C3"), Some(program_at(3)));
        assert_eq!(held_on(session, "D4"), Some(program_at(4)));
    }
}

#[test]
fn a_link_removed_here_stays_removed_when_another_drawbar_synced_another_keyboard_unseen() {
    let (root, other) = (Temp::new(), Temp::new());
    let [mut here, mut there] = linked_on_two(&root, &other);
    let (ours, theirs) = (here.only(), there.only());
    here.unlink(ours, &electro("A1"), false);
    there.link(theirs, &electro("B2"), synced(9, 1..=1));
    here.refresh();
    there.refresh();
    for session in [&here, &there] {
        assert_eq!(held_on(session, "A1"), None);
        assert_eq!(held_on(session, "B2"), Some(synced(9, 1..=1)));
    }
}

#[test]
fn a_file_kept_off_here_stays_off_when_another_drawbar_synced_another_keyboard_unseen() {
    let (root, other) = (Temp::new(), Temp::new());
    let [mut here, mut there] = linked_on_two(&root, &other);
    let (ours, theirs) = (here.only(), there.only());
    here.unlink(ours, &electro("A1"), true);
    there.link(theirs, &electro("B2"), synced(9, 1..=1));
    here.refresh();
    there.refresh();
    for session in [&here, &there] {
        let entity = session.bench.workspace.get(session.only()).unwrap();
        assert!(entity.kept_off(&electro("A1")), "{:?}", entity.links);
        assert_eq!(held_on(session, "B2"), Some(synced(9, 1..=1)));
    }
}

#[test]
fn undoing_a_tag_after_another_drawbar_linked_the_file_keeps_the_link() {
    let (root, other) = (Temp::new(), Temp::new());
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut here = Session::listed(&root);
    let grand = here.only();
    here.link(grand, &electro("A1"), program_at(6));
    let mut there = Session::elsewhere(&root, &other);
    here.tag(&[grand], "Live");
    there.link(there.only(), &electro("B2"), program_at(9));
    here.refresh();
    here.undo();
    assert_eq!(here.worn(grand), Vec::<String>::new());
    assert_eq!(held_on(&here, "A1"), Some(program_at(6)));
    assert_eq!(held_on(&here, "B2"), Some(program_at(9)));
}

/// How many writes the library's hidden folder holds under `links`, and under
/// `links agreed`, once every drawbar has closed.
fn stored_links(root: &Temp) -> (usize, usize) {
    let mut held = (0, 0);
    let mut dirs = vec![root.at(".drawbar")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
                continue;
            }
            let text = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
            held.0 += text.matches(r#""key":"links""#).count();
            held.1 += text.matches(r#""key":"links agreed""#).count();
        }
    }
    held
}

#[test]
fn a_file_synced_again_and_again_keeps_one_write_under_each_key_of_links() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::listed(&root);
    let grand = session.only();
    for crc in 1..=20 {
        session.link(grand, &electro("A1"), synced(6, 1..=crc));
    }
    session.close();
    let again = Session::listed(&root);
    let last = synced(6, 1..=20);
    assert_eq!(held_on(&again, "A1"), Some(last), "the last agreement");
    again.close();
    assert_eq!(stored_links(&root), (1, 1), "members, agreed");
}

#[test]
fn a_file_linked_to_another_slot_here_stays_there_when_another_drawbar_synced_another_keyboard_unseen(
) {
    let (root, other) = (Temp::new(), Temp::new());
    let [mut here, mut there] = linked_on_two(&root, &other);
    let (ours, theirs) = (here.only(), there.only());
    let base = Print { crc: 50, len: 121 };
    let moved = link::Held::new(
        ObjectClass::Program,
        Location { bank: 0, slot: 2 },
        "",
        base,
    )
    .unwrap();
    here.link(ours, &electro("A1"), moved.clone());
    there.link(theirs, &electro("B2"), synced(9, 1..=1));
    here.refresh();
    there.refresh();
    for session in [&here, &there] {
        assert_eq!(held_on(session, "A1"), Some(moved.clone()));
        assert_eq!(held_on(session, "B2"), Some(synced(9, 1..=1)));
    }
}

#[test]
fn what_two_drawbars_each_agreed_on_unseen_outlasts_the_join_of_their_links() {
    let (root, other) = (Temp::new(), Temp::new());
    let [mut here, mut there] = linked_unseen(&root, &other, &electro("A1"), &electro("B2"));
    let (ours, theirs) = (here.only(), there.only());
    here.link(ours, &electro("A1"), synced(6, 1..=2));
    let again = program_at(9).agreed(Print { crc: 3, len: 121 }, "");
    there.link(theirs, &electro("B2"), again.clone());
    here.refresh();
    there.refresh();
    assert_eq!(
        joins_said(&[&here, &there]),
        1,
        "one drawbar joined the two"
    );
    here.refresh();
    here.close();
    there.close();
    let after = Session::listed(&root);
    assert_eq!(held_on(&after, "A1"), Some(synced(6, 1..=2)));
    assert_eq!(held_on(&after, "B2"), Some(again));
}

#[test]
fn two_drawbars_that_each_synced_one_slot_unseen_show_one_of_the_two_to_both() {
    let (root, other) = (Temp::new(), Temp::new());
    let [mut here, mut there] = linked_on_two(&root, &other);
    let (ours, theirs) = (here.only(), there.only());
    here.link(ours, &electro("A1"), program_at(6).agreed(print(1), ""));
    there.link(theirs, &electro("A1"), program_at(6).agreed(print(2), ""));
    here.refresh();
    there.refresh();
    let shown = held_on(&here, "A1");
    let synced = [1, 2].map(|crc| Some(program_at(6).agreed(print(crc), "")));
    assert!(synced.contains(&shown), "{shown:?}");
    assert_eq!(held_on(&there, "A1"), shown);
    assert_eq!(held_on(&there, "B2"), Some(program_at(9)));
}

#[test]
fn undoing_the_tag_that_made_an_entity_of_a_synced_file_keeps_what_it_agreed_on() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut session = Session::listed(&root);
    let id = session.only();
    session.tag(&[id], "Live");
    session.link(id, &electro("A1"), program_at(6));
    session.link(id, &electro("A1"), synced(6, 1..=3));
    session.undo();
    assert_eq!(session.worn(id), Vec::<String>::new());
    assert_eq!(held_on(&session, "A1"), Some(synced(6, 1..=3)));
    session.close();
    assert_eq!(
        held_on(&Session::listed(&root), "A1"),
        Some(synced(6, 1..=3))
    );
}

/// A link that agreed again, then was unlinked or kept off, and made again at the same
/// slot with another base, while the other drawbar synced another keyboard unseen and
/// so stored the file's links again.
#[test]
fn a_file_linked_again_at_one_slot_is_not_read_by_what_it_agreed_on_before_it_was_unlinked() {
    for apart in [false, true] {
        let (root, other) = (Temp::new(), Temp::new());
        let [mut here, mut there] = linked_on_two(&root, &other);
        let (ours, theirs) = (here.only(), there.only());
        here.link(ours, &electro("A1"), synced(6, 1..=2));
        there.refresh();
        here.unlink(ours, &electro("A1"), apart);
        let again = Location { bank: 0, slot: 6 };
        let again = link::Held::new(ObjectClass::Program, again, "", print(50)).unwrap();
        here.link(ours, &electro("A1"), again.clone());
        there.link(theirs, &electro("B2"), synced(9, 1..=1));
        here.refresh();
        there.refresh();
        for session in [&here, &there] {
            assert_eq!(held_on(session, "A1"), Some(again.clone()), "{apart}");
            assert_eq!(held_on(session, "B2"), Some(synced(9, 1..=1)));
        }
        here.close();
        there.close();
        let after = Session::listed(&root);
        assert_eq!(held_on(&after, "A1"), Some(again), "{apart}");
        assert_eq!(held_on(&after, "B2"), Some(synced(9, 1..=1)));
    }
}

#[test]
fn a_file_moved_to_another_slot_here_is_not_read_by_what_its_old_slot_agreed_on_elsewhere() {
    let (root, other) = (Temp::new(), Temp::new());
    let [mut here, mut there] = linked_on_two(&root, &other);
    let (ours, theirs) = (here.only(), there.only());
    there.link(theirs, &electro("A1"), synced(6, 1..=2));
    here.link(ours, &electro("A1"), program_at(2));
    here.refresh();
    there.refresh();
    for session in [&here, &there] {
        assert_eq!(held_on(session, "A1"), Some(program_at(2)));
        assert_eq!(held_on(session, "B2"), Some(program_at(9)));
    }
}

/// Each step of a link's life, taken by a drawbar that then closes, and how many writes
/// the library holds after it under `links` and under `links agreed`.
#[test]
fn a_link_made_and_the_first_keep_off_each_add_a_member_and_a_sync_or_an_unlink_adds_none() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let a1 = electro("A1");
    let step = |change: &dyn Fn(&mut Session, u64)| {
        let mut session = Session::listed(&root);
        let grand = session.only();
        change(&mut session, grand);
        session.close();
        stored_links(&root)
    };
    let held = [
        step(&|session, id| session.link(id, &a1, program_at(6))),
        step(&|session, id| session.link(id, &a1, synced(6, 1..=1))),
        step(&|session, id| session.link(id, &a1, synced(6, 1..=9))),
        step(&|session, id| session.unlink(id, &a1, false)),
        step(&|session, id| session.link(id, &a1, program_at(6))),
        step(&|session, id| session.link(id, &a1, program_at(2))),
        step(&|session, id| session.link(id, &a1, program_at(6))),
        step(&|session, id| session.unlink(id, &a1, true)),
        step(&|session, id| session.link(id, &a1, program_at(6))),
        step(&|session, id| session.unlink(id, &a1, false)),
        step(&|session, id| session.link(id, &a1, synced(6, 1..=1))),
        step(&|session, id| session.unlink(id, &a1, true)),
        step(&|session, id| session.link(id, &a1, program_at(6))),
    ];
    let members = [1, 1, 1, 1, 2, 3, 4, 5, 6, 6, 7, 7, 8];
    let agreed = [0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1];
    assert_eq!(held.map(|(members, _)| members), members);
    assert_eq!(held.map(|(_, agreed)| agreed), agreed);
}

/// Two drawbars that take turns syncing one file, each reading the other's turn first,
/// hold as many writes after twenty turns as after ten.
#[test]
fn two_drawbars_syncing_one_file_in_turn_add_no_write_as_they_go_on() {
    let held_after = |turns: u32| {
        let (root, other) = (Temp::new(), Temp::new());
        let [mut here, mut there] = linked_on_two(&root, &other);
        for turn in 1..=turns {
            let session = match turn % 2 {
                0 => &mut here,
                _ => &mut there,
            };
            session.refresh();
            let id = session.only();
            session.link(id, &electro("A1"), synced(6, 1..=turn));
        }
        here.refresh();
        let last = held_on(&here, "A1").expect("linked");
        assert_eq!(last.base.crc, turns, "the last turn");
        here.close();
        there.close();
        stored_links(&root)
    };
    let ten = held_after(10);
    assert!(ten.0 > 0 && ten.1 > 0, "counted: {ten:?}");
    assert_eq!(ten, held_after(20));
}

/// A piano is linked by the name the keyboard keeps it under, here on a keyboard that
/// reports no serial. A Sync that sends it under that name adds no member; one that sends
/// it under another name is a link to another slot.
#[test]
fn a_piano_synced_under_its_name_keeps_its_member_and_under_another_name_gains_one() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let keyboard = Keyboard {
        model: "Nord Electro 5".into(),
        serial: None,
        kind: None,
    };
    let piano = |name: &str, crc| {
        let at = Location { bank: 0, slot: 0 };
        link::Held::new(ObjectClass::Piano, at, name, print(crc)).unwrap()
    };
    let mut session = Session::listed(&root);
    let id = session.only();
    session.link(id, &keyboard, piano("Grand", 1));
    session.link(id, &keyboard, piano("Grand", 1).agreed(print(2), "Grand"));
    session.close();
    assert_eq!(stored_links(&root), (1, 1), "members, agreed");

    let mut session = Session::listed(&root);
    let id = session.only();
    let linked = session.bench.workspace.get(id).unwrap().held_on(&keyboard);
    assert_eq!(linked, Some(&piano("Grand", 1).agreed(print(2), "Grand")));
    session.link(id, &keyboard, piano("Grand Lid", 2));
    session.close();
    assert_eq!(stored_links(&root).0, 2, "members");
}

/// A program slot renamed on the keyboard changes only the name its link records: the
/// member stays, and the name goes with what the two agreed on.
#[test]
fn a_slot_renamed_on_the_keyboard_keeps_its_member() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let at = Location { bank: 0, slot: 6 };
    let named = |name: &str| link::Held::new(ObjectClass::Program, at, name, print(7)).unwrap();
    let mut session = Session::listed(&root);
    let id = session.only();
    session.link(id, &electro("A1"), named("Lead"));
    session.link(id, &electro("A1"), named("Lead").agreed(print(7), "Solo"));
    session.close();
    let again = Session::listed(&root);
    assert_eq!(held_on(&again, "A1"), Some(named("Solo")));
    again.close();
    assert_eq!(stored_links(&root), (1, 1), "members, agreed");
}

/// The link `made` once its file and slot agreed on each checksum of `crcs` in turn.
fn agreed_on(made: link::Held, crcs: &[u32]) -> link::Held {
    let agreed = |held: link::Held, crc: &u32| held.agreed(print(*crc), "");
    crcs.iter().fold(made, agreed)
}

/// How many times a link is stored before another drawbar reads it, in the tests of a
/// later agreement meeting a copy of an earlier one. The later one is stored once more:
/// after 1 its entry's text sorts after the copy's, and after 9 before it.
const STORED: [u32; 2] = [1, 9];

/// Both drawbars read A1 as agreed on `seen`, which this one stored `stored` times, an
/// odd number, turning it back to the link as it was made between. This one then syncs
/// it on through `since` while the other, not having read that, syncs B2 and so stores
/// the file's links with its copy of the older agreement. The sessions, and A1 as synced
/// here.
fn synced_past_a_copy(
    [root, other]: [&Temp; 2],
    seen: &[u32],
    since: &[u32],
    stored: u32,
) -> ([Session; 2], link::Held) {
    let [mut here, mut there] = linked_on_two(root, other);
    let (ours, theirs) = (here.only(), there.only());
    let before = agreed_on(program_at(6), seen);
    for turn in 1..=stored {
        let held = match turn % 2 {
            1 => before.clone(),
            _ => program_at(6),
        };
        here.link(ours, &electro("A1"), held);
    }
    there.refresh();
    let after = agreed_on(before, since);
    here.link(ours, &electro("A1"), after.clone());
    there.link(theirs, &electro("B2"), synced(9, 1..=1));
    here.refresh();
    there.refresh();
    ([here, there], after)
}

/// A Sync of a link that another drawbar logged after a part of its history the folder
/// does not hold yet cannot be taken, so it is not kept apart, and is merged once that
/// part arrives.
#[test]
fn a_sync_of_a_link_after_history_a_sync_has_not_brought_is_not_listed() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut ours = Session::listed(&root);
    let grand = ours.only();
    ours.link(grand, &electro("A1"), program_at(6));
    let other = Temp::new();
    let mut theirs = Session::elsewhere(&root, &other);
    let id = theirs.only();
    theirs.tag(&[id], "Sunday");
    theirs.close();
    let mut theirs = Session::elsewhere(&root, &other);
    let id = theirs.only();
    theirs.link(id, &electro("A1"), synced(6, 1..=1));
    theirs.settle();
    let held = Temp::new();
    let (snapshot, away) = snapshot_moved_away(&root, &held);

    ours.refresh();
    assert_eq!(ours.bench.browser.folders.kept(), Vec::new());
    assert_eq!(held_on(&ours, "A1"), Some(program_at(6)));

    fs::rename(&away, &snapshot).unwrap();
    ours.settle();
    assert_eq!(held_on(&ours, "A1"), Some(synced(6, 1..=1)));
}

/// A forked writer's branch holds a tag and a Sync of a link, and the library has synced
/// that link on since. The branch lists the Sync as a change that cannot be taken, so it
/// stays to be dismissed. Taking the branch takes its tag and leaves the link as the
/// library has it.
#[test]
fn taking_changes_kept_apart_leaves_what_a_link_agreed_on_since() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut first = Session::open(&root);
    let grand = first.only();
    first.link(grand, &electro("A1"), program_at(6));
    first.close();
    let copy = Temp::new();
    copy_tree(&root.local(), &copy.0);
    let mut here = Session::open(&root);
    let mut there = Session::open_at(&root, &copy.0);
    let (ours, theirs) = (here.only(), there.only());
    here.link(ours, &electro("A1"), synced(6, 1..=1));
    here.tag(&[ours], "Here");
    there.tag(&[theirs], "There");
    here.settle();
    there.settle();
    assert_eq!(held_on(&here, "A1"), Some(program_at(6)), "kept apart");
    let later = synced(6, 1..=2);
    here.link(ours, &electro("A1"), later.clone());

    let kept = here.kept("gains the tag “Here”");
    let mut rows = kept.rows.iter();
    let agreed = rows.find(|row| row.said.contains("its last Sync changes"));
    assert!(!agreed.expect("listed").takes, "{:?}", kept.rows);
    here.take_kept(kept.run, Vec::new());
    assert_eq!(here.said(" failed: "), 0);
    assert_eq!(here.worn(ours), ["Here"]);
    assert_eq!(held_on(&here, "A1"), Some(later));
    here.dismiss_kept(kept.run);
    let left = here.bench.browser.folders.kept().iter();
    assert_eq!(left.filter(|left| left.run == kept.run).count(), 0);
}

/// A forked writer's branch made an entity of a file, tagged it, and synced a link of
/// it. A take that names only the Sync, which cannot be taken, takes nothing: the entity
/// is not made without its tag.
#[test]
fn a_take_that_names_only_what_a_link_agreed_on_takes_nothing() {
    let root = Temp::new();
    for name in ["Grand.ne5p", "Reed.ne5p"] {
        fs::write(root.at(name), Fresh::Program.bytes().unwrap()).unwrap();
    }
    let mut first = Session::open(&root);
    first.tag(&[first.named("Grand.ne5p")], "New");
    first.close();
    let copy = Temp::new();
    copy_tree(&root.local(), &copy.0);
    let mut here = Session::open(&root);
    let mut there = Session::open_at(&root, &copy.0);
    let reed = here.named("Reed.ne5p");
    here.tag(&[reed], "Here");
    here.link(reed, &electro("A1"), program_at(6));
    here.link(reed, &electro("A1"), synced(6, 1..=1));
    there.tag(&[there.named("Grand.ne5p")], "There");
    here.settle();
    there.settle();

    let kept = here.kept("its last Sync changes");
    let mut rows = kept.rows.iter();
    let agreed = rows.find(|row| row.said.contains("its last Sync changes"));
    here.take_kept(kept.run, vec![agreed.expect("listed").key.clone()]);
    assert_eq!(here.kept("its last Sync changes").rows, kept.rows);
}

/// A drawbar's own data is copied, and both copies sync a link the library held as
/// synced. The first closes before the second writes, so what it agreed on replaced an
/// agreement the library no longer holds: the library reads the link as made, and only
/// taking that change settles it. Taken after a Sync made since, it leaves that Sync, and
/// the cards can then be dismissed.
#[test]
fn a_link_agreement_only_a_take_settles_is_settled_as_the_library_holds_it() {
    let root = Temp::new();
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut first = Session::open(&root);
    let grand = first.only();
    first.link(grand, &electro("A1"), program_at(6));
    first.link(grand, &electro("A1"), synced(6, 1..=1));
    first.close();
    let copy = Temp::new();
    copy_tree(&root.local(), &copy.0);
    let mut here = Session::open(&root);
    let mut there = Session::open_at(&root, &copy.0);
    let (ours, theirs) = (here.only(), there.only());
    here.link(ours, &electro("A1"), synced(6, 1..=2));
    here.link(ours, &electro("A1"), synced(6, 1..=3));
    here.close();
    there.link(theirs, &electro("A1"), synced(6, 1..=4));
    there.close();

    let mut here = Session::open(&root);
    here.settle();
    assert_eq!(held_on(&here, "A1"), Some(program_at(6)), "as made");
    let since = program_at(6).agreed(print(9), "");
    here.link(here.only(), &electro("A1"), since.clone());
    let kept = here.bench.browser.folders.kept().to_vec();
    let forgotten = |kept: &crate::folders::Kept| kept.rows.iter().any(|row| row.forgotten);
    let card = kept.iter().find(|kept| forgotten(kept)).expect("one");
    assert!(card.rows[0].takes, "{:?}", card.rows);
    here.take_kept(card.run, vec![card.rows[0].key.clone()]);
    assert_eq!(here.said(" failed: "), 0);
    assert_eq!(held_on(&here, "A1"), Some(since));
    for kept in here.bench.browser.folders.kept().to_vec() {
        assert!(!forgotten(&kept), "{:?}", kept.rows);
        here.dismiss_kept(kept.run);
    }
    assert_eq!(here.bench.browser.folders.kept(), []);
}

/// A slot synced to another version, back, and to the other again: the last agreement
/// and the one before each know the other's base. The copy another drawbar's write
/// carries does not stand for the later one, so the slot going back waits for a pick.
#[test]
fn a_sync_outranks_the_copy_of_the_agreement_it_grew_from_though_each_knows_the_other() {
    for stored in STORED {
        let (root, other) = (Temp::new(), Temp::new());
        let ([here, there], after) = synced_past_a_copy([&root, &other], &[1, 7], &[1], stored);
        for session in [&here, &there] {
            let held = held_on(session, "A1").expect("linked");
            assert_eq!(held, after, "{stored}");
            let back = There::Holds {
                crc: Some(7),
                len: 121,
            };
            assert_eq!(standing(&held, Some(print(1)), back), Standing::Both);
        }
    }
}

/// Nine agreements on, the last no longer knows the base of the one another drawbar's
/// write carries a copy of, and that copy orders greater.
#[test]
fn a_sync_outranks_the_copy_of_an_agreement_its_history_has_forgotten() {
    for stored in STORED {
        let (root, other) = (Temp::new(), Temp::new());
        let since: Vec<u32> = (2..=10).collect();
        let ([mut here, mut there], after) =
            synced_past_a_copy([&root, &other], &[200], &since, stored);
        assert!(!after.knew(200), "forgotten");
        for session in [&here, &there] {
            assert_eq!(held_on(session, "A1"), Some(after.clone()), "{stored}");
        }
        let theirs = there.only();
        there.link(theirs, &electro("C3"), program_at(3));
        here.refresh();
        here.close();
        there.close();
        let again = Session::listed(&root);
        assert_eq!(held_on(&again, "A1"), Some(after), "{stored}");
        assert_eq!(held_on(&again, "C3"), Some(program_at(3)));
    }
}

/// Neither drawbar sees the other: one syncs the link as it was, the other unlinks it and
/// links the same slot again at another base.
#[test]
fn a_link_made_again_here_is_not_read_by_a_sync_of_the_one_it_replaced_elsewhere() {
    let (root, other) = (Temp::new(), Temp::new());
    let [mut here, mut there] = linked_on_two(&root, &other);
    let (ours, theirs) = (here.only(), there.only());
    there.link(theirs, &electro("A1"), synced(6, 1..=1));
    here.unlink(ours, &electro("A1"), false);
    let again = Location { bank: 0, slot: 6 };
    let again = link::Held::new(ObjectClass::Program, again, "", print(50)).unwrap();
    here.link(ours, &electro("A1"), again.clone());
    here.refresh();
    there.refresh();
    for session in [&here, &there] {
        assert_eq!(held_on(session, "A1"), Some(again.clone()));
    }
}

/// A link synced three times, unlinked or kept off, made again at the same slot and base
/// and synced once, while the other drawbar, which read only the three, syncs another
/// keyboard and so stores what it read again.
#[test]
fn a_link_made_again_as_it_was_first_made_is_not_read_by_what_the_one_before_it_agreed_on() {
    for apart in [false, true] {
        let (root, other) = (Temp::new(), Temp::new());
        let [mut here, mut there] = linked_on_two(&root, &other);
        let (ours, theirs) = (here.only(), there.only());
        for crc in 1..=3 {
            here.link(ours, &electro("A1"), synced(6, 1..=crc));
        }
        there.refresh();
        here.unlink(ours, &electro("A1"), apart);
        here.link(ours, &electro("A1"), program_at(6));
        let again = program_at(6).agreed(print(50), "");
        here.link(ours, &electro("A1"), again.clone());
        there.link(theirs, &electro("B2"), synced(9, 1..=1));
        assert_eq!(held_on(&there, "A1"), Some(synced(6, 1..=3)), "apart");
        here.refresh();
        there.refresh();
        for session in [&here, &there] {
            assert_eq!(held_on(session, "A1"), Some(again.clone()), "{apart}");
            assert_eq!(held_on(session, "B2"), Some(synced(9, 1..=1)));
        }
        here.close();
        there.close();
        let after = Session::listed(&root);
        assert_eq!(held_on(&after, "A1"), Some(again), "{apart}");
    }
}

/// One drawbar unlinks a file while the other, not seeing that, syncs it. Once each has
/// read the other, the file is linked again to the same slot at the same base.
#[test]
fn a_link_made_again_after_a_sync_of_the_unlinked_one_elsewhere_reads_as_it_is_made() {
    let (root, other) = (Temp::new(), Temp::new());
    let [mut here, mut there] = linked_on_two(&root, &other);
    let (ours, theirs) = (here.only(), there.only());
    here.unlink(ours, &electro("A1"), false);
    there.link(theirs, &electro("A1"), synced(6, 1..=1));
    here.refresh();
    there.refresh();
    for session in [&here, &there] {
        assert_eq!(held_on(session, "A1"), None, "unlinked");
    }
    here.link(ours, &electro("A1"), program_at(6));
    there.refresh();
    for session in [&here, &there] {
        assert_eq!(held_on(session, "A1"), Some(program_at(6)));
    }
    here.close();
    there.close();
    assert_eq!(held_on(&Session::listed(&root), "A1"), Some(program_at(6)));
}

/// toshokan refuses the undo of the change that made an entity once another drawbar
/// wrote to it, so an undo ends only an entity that holds this drawbar's writes alone.
#[test]
fn the_tag_that_made_an_entity_another_drawbar_linked_since_is_not_undone() {
    let (root, other) = (Temp::new(), Temp::new());
    fs::write(root.at("Grand.ne5p"), Fresh::Program.bytes().unwrap()).unwrap();
    let mut here = Session::listed(&root);
    let grand = here.only();
    here.tag(&[grand], "Live");
    let mut there = Session::elsewhere(&root, &other);
    there.link(there.only(), &electro("B2"), program_at(9));
    here.refresh();
    here.undo();
    assert_eq!(here.worn(grand), ["Live"], "not undone");
    assert_eq!(held_on(&here, "B2"), Some(program_at(9)));
}

/// A plan a document holds of a piano library held whole, over the body it was saved
/// as, is kept as its draft, and comes back after a quit as the edit of the file the
/// library rests in then.
#[test]
fn a_plan_over_a_piano_held_whole_comes_back_after_a_quit() {
    let root = Temp::new();
    let mut first = Session::open(&root);
    let Bench { workspace, log, .. } = &mut first.bench;
    let piano = crate::testing::piano(1);
    let id = workspace.ingest("Grand.npno".into(), Origin::Fresh, piano, log);
    first.decided();
    let plan = crate::document::piano::Plan::trimmed("Trimmed", 60, 0);
    let workspace = &mut first.bench.workspace;
    let entity = workspace.get(id).unwrap();
    assert!(entity.holds_body(), "it is held whole");
    let over = entity.stamp;
    workspace.hold_plan(id, Some((plan.clone(), over)));
    workspace.mark_pending(id, true);
    first.autosave();
    first.close();

    let second = Session::open(&root);
    let id = second.only();
    let workspace = &second.bench.workspace;
    assert!(workspace.get(id).unwrap().is_unsaved());
    let plan = crate::rewrite::Edit::Piano(plan);
    assert_eq!(workspace.edit(id), Some(&plan), "the plan came back");
}

/// A plan over a piano library whose last save only memory holds is kept in the body that
/// save made: the file holds an older one.
#[test]
fn a_plan_over_a_piano_saved_only_in_memory_keeps_the_saved_body() {
    let (root, _) = newer_drawbar_wrote();
    let filed = crate::testing::piano(1);
    fs::write(root.at("Grand.npno"), &filed).unwrap();
    let mut session = Session::open(&root);
    assert!(session.store.read_only().is_some());
    let grand = session.named("Grand.npno");
    let saved = crate::testing::piano(2);
    let Bench { workspace, log, .. } = &mut session.bench;
    workspace.replace_bytes(grand, saved.clone(), Cause::User, log);
    workspace.mark_saved(grand);
    session.autosave();
    let workspace = &mut session.bench.workspace;
    let over = workspace.get(grand).unwrap().stamp;
    let plan = crate::document::piano::Plan::trimmed("Trimmed", 60, 0);
    workspace.hold_plan(grand, Some((plan, over)));
    workspace.mark_pending(grand, true);
    session.autosave();
    session.close();

    let again = Session::open(&root);
    let grand = again.named("Grand.npno");
    assert!(again.bytes(grand) == saved, "the saved body is kept");
}
