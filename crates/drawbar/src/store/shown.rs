//! What a library's view shows the app: each file drawbar lists, by the key the library
//! knows it by, and the tags. The backend that holds the library sends it whole once, as
//! the library opens, and after that only what each answer changed, so the app never
//! holds a view of its own.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use toshokan::report::{Joined, Moved};
use toshokan::{Changed, EntityId, FileRef, FileState, RelPath, View};

use super::keys::{self, Came, AGREED, BUILT_FROM, LINKS, ORIGIN, TAGS, TAG_NAMES, TAKEN_IN};
use super::{Key, LibPath, Stat};
use crate::link::Link;

#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
pub struct Shown {
    /// Each file drawbar opens, with its path and what the last scan found there.
    pub files: BTreeMap<Key, (LibPath, Option<Stat>)>,
    /// Files drawbar does not open.
    pub others: BTreeMap<Key, LibPath>,
    /// Entities wearing tags whose file is nowhere, with where it was. One that says only
    /// where its file came from keeps nothing worth showing without the file.
    pub lost: BTreeMap<EntityId, LibPath>,
    /// Where the asset of each entity that says so came from.
    pub came: BTreeMap<EntityId, Came>,
    /// The tags each entity wears.
    pub worn: BTreeMap<EntityId, BTreeSet<String>>,
    /// The links of each entity that has any: one per keyboard, in order.
    pub links: BTreeMap<EntityId, Vec<Link>>,
    /// The WAVs each piano library that names any was built from.
    pub built_from: BTreeMap<EntityId, Vec<Source>>,
    /// The library's list of tags.
    pub names: BTreeSet<String>,
    /// The lists older drawbars kept that the library took in, by their hashes.
    pub taken: BTreeSet<String>,
}

/// What one key shows.
#[derive(Clone, Default, PartialEq, Debug, Serialize, Deserialize)]
pub struct Showing {
    file: Option<(LibPath, Option<Stat>)>,
    other: Option<LibPath>,
    lost: Option<LibPath>,
    came: Option<Came>,
    worn: Option<BTreeSet<String>>,
    links: Option<Vec<Link>>,
    built_from: Option<Vec<Source>>,
}

/// A WAV a piano library was built from: the entity it is now, `None` where it is gone,
/// and its file's name when the library was built.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug, Serialize, Deserialize)]
pub struct Source {
    pub name: String,
    pub to: Option<EntityId>,
}

/// What an answer's view changed of what the app shows.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum Change {
    /// Everything, as the library opens, once the app lost an answer, or where most
    /// of what it shows changed.
    Whole(Shown),
    /// What each key the view's changes reach shows now, and the list of tags and the
    /// lists taken in where they changed.
    Keys {
        keys: Vec<(Key, Showing)>,
        names: Option<BTreeSet<String>>,
        taken: Option<BTreeSet<String>>,
    },
}

impl Shown {
    /// What `view` shows, leaving out every path with a name that starts with a dot and
    /// every path that is no [`LibPath`].
    pub fn of(view: &View) -> Shown {
        Shown::seen(&Seen::of(view.clone()))
    }

    fn seen(seen: &Seen) -> Shown {
        let view = &seen.view;
        let mut shown = Shown {
            names: values(view, TAG_NAMES),
            taken: values(view, TAKEN_IN),
            ..Shown::default()
        };
        for entity in view.entities() {
            let key = Key::Entity(entity.id());
            let showing = Showing::of(seen, &key);
            shown.take(key, showing);
        }
        for path in view.unbound() {
            if let Some(at) = LibPath::parse(path.as_str()) {
                let key = Key::File(at);
                let showing = Showing::of(seen, &key);
                shown.take(key, showing);
            }
        }
        shown
    }

    /// Take in `change`, and return the key of each file it changed; `None` where it
    /// changed everything.
    pub fn apply(&mut self, change: Change) -> Option<BTreeSet<Key>> {
        match change {
            Change::Whole(shown) => {
                *self = shown;
                None
            }
            Change::Keys { keys, names, taken } => {
                if let Some(names) = names {
                    self.names = names;
                }
                if let Some(taken) = taken {
                    self.taken = taken;
                }
                let mut reached = BTreeSet::new();
                for (key, showing) in keys {
                    self.forget(&key);
                    self.take(key.clone(), showing);
                    reached.insert(key);
                }
                Some(reached)
            }
        }
    }

    /// The files drawbar does not open, in path order.
    pub fn others(&self) -> Vec<LibPath> {
        let mut others: Vec<LibPath> = self.others.values().cloned().collect();
        others.sort();
        others
    }

    /// The entities wearing the tag `name`.
    pub fn wearing(&self, name: &str) -> Vec<EntityId> {
        let worn = self.worn.iter().filter(|(_, worn)| worn.contains(name));
        worn.map(|(entity, _)| *entity).collect()
    }

    fn forget(&mut self, key: &Key) {
        self.files.remove(key);
        self.others.remove(key);
        if let Some(entity) = key.entity() {
            self.lost.remove(&entity);
            self.came.remove(&entity);
            self.worn.remove(&entity);
            self.links.remove(&entity);
            self.built_from.remove(&entity);
        }
    }

    fn take(&mut self, key: Key, showing: Showing) {
        let Showing {
            file,
            other,
            lost,
            came,
            worn,
            links,
            built_from,
        } = showing;
        if let Some(entity) = key.entity() {
            if let Some(lost) = lost {
                self.lost.insert(entity, lost);
            }
            if let Some(came) = came {
                self.came.insert(entity, came);
            }
            if let Some(worn) = worn {
                self.worn.insert(entity, worn);
            }
            if let Some(links) = links {
                self.links.insert(entity, links);
            }
            if let Some(built_from) = built_from {
                self.built_from.insert(entity, built_from);
            }
        }
        if let Some(other) = other {
            self.others.insert(key.clone(), other);
        }
        if let Some(file) = file {
            self.files.insert(key, file);
        }
    }
}

impl Showing {
    /// What `seen` shows of `key`.
    fn of(seen: &Seen, key: &Key) -> Showing {
        let (view, joins) = (&seen.view, &seen.joins);
        let mut showing = Showing::default();
        let entity = match key {
            Key::Entity(entity) => *entity,
            Key::File(path) => {
                let Ok(at) = RelPath::new(path.as_str()) else {
                    return showing;
                };
                if view.is_unbound(&at) {
                    showing.list(view, &at);
                }
                return showing;
            }
        };
        let Some(shown) = view.entity(entity) else {
            return showing;
        };
        // Until a change joins it into the file's entity, that entity shows its tags.
        if joins.goes(entity) {
            return showing;
        }
        let holders = joins.holders(entity);
        let came = holders.iter().filter_map(|held| view.entity(*held));
        let came = came.map(|held| toshokan::Field::shown(&held.get(ORIGIN)).copied());
        showing.came = came.flatten().next();
        let (mut worn, mut unreadable) = (BTreeSet::new(), false);
        for members in holders
            .iter()
            .filter_map(|held| Some(view.entity(*held)?.members(TAGS)))
        {
            unreadable |= !members.unreadable.is_empty();
            worn.extend(members.values);
        }
        let links = links(view, &holders);
        showing.links = (!links.is_empty()).then_some(links);
        let building: Vec<EntityId> = holders
            .iter()
            .copied()
            .filter(|held| seen.named.contains_key(held))
            .collect();
        let built_from = built_from(view, joins, &building);
        showing.built_from = (!built_from.is_empty()).then_some(built_from);
        let tagged = !worn.is_empty() || unreadable;
        if !worn.is_empty() {
            showing.worn = Some(worn);
        }
        let Some(file) = shown.file() else {
            return showing;
        };
        match file.state {
            FileState::Missing if tagged => showing.lost = visible(&file.path),
            FileState::Missing => {}
            _ => showing.list(view, &file.path),
        }
        showing
    }

    fn list(&mut self, view: &View, at: &RelPath) {
        let Some(path) = visible(at) else {
            return;
        };
        if !super::opens(path.leaf()) {
            self.other = Some(path);
            return;
        }
        let stat = view.listed(at).map(|listed| Stat {
            len: listed.len,
            modified: listed.modified,
        });
        self.file = Some((path, stat));
    }
}

impl Change {
    /// What `now` shows that differs from what the app was shown of `was`, given what
    /// `changed` between them and the piano libraries whose Built from was `reached`:
    /// everything where the change reaches most of what `now` shows, as the first
    /// listing of every file does.
    fn between(now: &Seen, was: &View, reached: Vec<EntityId>, changed: Changed) -> Change {
        let view = &now.view;
        let mut keys: BTreeSet<Key> = changed.entities.iter().copied().map(Key::Entity).collect();
        let joined = now.joins.pairs();
        let joined = joined.filter(|joined| changed.entities.contains(&joined.entity));
        keys.extend(joined.map(|joined| Key::Entity(joined.into)));
        for path in &changed.files {
            if let Some(entity) = view.at(path).map(|entity| entity.id()) {
                keys.insert(Key::Entity(entity));
            }
            if let Some(at) = LibPath::parse(path.as_str()) {
                keys.insert(Key::File(at));
            }
        }
        let reached = reached.into_iter().map(|holder| now.joins.shown(holder));
        keys.extend(reached.map(Key::Entity));
        let shown = || view.entities().len() + view.unbound().count();
        if keys.len() > MOST_KEYS && 2 * keys.len() > shown() {
            return Change::Whole(Shown::seen(now));
        }
        let changed = |key| {
            let is = values(view, key);
            (is != values(was, key)).then_some(is)
        };
        let keys = keys.into_iter().map(|key| {
            let showing = Showing::of(now, &key);
            (key, showing)
        });
        Change::Keys {
            keys: keys.collect(),
            names: changed(TAG_NAMES),
            taken: changed(TAKEN_IN),
        }
    }
}

/// A view as it was shown to the app, with what showing it read of it: the joins it
/// waits for, and what each piano library names as built from.
pub struct Seen {
    view: View,
    joins: Joins,
    named: BTreeMap<EntityId, Named>,
}

impl Seen {
    pub fn of(view: View) -> Seen {
        let joins = Joins::of(&view);
        let named = named(&view, &joins);
        Seen { view, joins, named }
    }

    /// `view` as the app is shown it next, after `before`, and what that changes: all of
    /// it where there was none or the joins waited for differ. With them, where each file
    /// went that an entity shows moved, from and to, given what a scan `found` moved. What
    /// was read of `before`'s entities is read again only for the entities that changed,
    /// and for the piano libraries that name one.
    pub fn next(
        view: View,
        before: Option<Seen>,
        found: &[Moved],
    ) -> (Seen, Change, Vec<(LibPath, LibPath)>) {
        let Some(Seen {
            view: was,
            joins,
            named: was_named,
        }) = before
        else {
            let now = Seen::of(view);
            let change = Change::Whole(Shown::seen(&now));
            let moves = found
                .iter()
                .filter_map(|moved| paths(&moved.from, &moved.to));
            return (now, change, moves.collect());
        };
        let changed = view.changed_since(&was);
        let moves = moves(&was, &view, &changed, found);
        let (now, reached) = match changed.entities.is_empty() {
            true => {
                let now = Seen {
                    view,
                    joins,
                    named: was_named,
                };
                (now, Vec::new())
            }
            false => {
                let now = Joins::after(&view, &joins, &changed);
                if now.into != joins.into {
                    let named = named(&view, &now);
                    let now = Seen {
                        view,
                        joins: now,
                        named,
                    };
                    let change = Change::Whole(Shown::seen(&now));
                    return (now, change, moves);
                }
                let (named, reached) = named_after(&view, &now, was_named, &changed);
                let now = Seen {
                    view,
                    joins: now,
                    named,
                };
                (now, reached)
            }
        };
        let change = Change::between(&now, &was, reached, changed);
        (now, change, moves)
    }

    pub(super) fn view(&self) -> &View {
        &self.view
    }

    pub(super) fn joins(&self) -> &Joins {
        &self.joins
    }
}

/// Where the files `was` lists went, from and to, by the entities `changed` that are at
/// another path in `now`. Where `was` has no file for an entity, `found` says where the
/// entity was.
///
/// ⚠️ Several entities may name one path, so an entity's move may not be that of the file
/// listed there. One to where that same file is listed now comes before any other from
/// its path, and one from a path that lists the same file still is left out. What is
/// listed says nothing of a file whose last look failed, which is where its entity says.
fn moves(was: &View, now: &View, changed: &Changed, found: &[Moved]) -> Vec<(LibPath, LibPath)> {
    let file = |view: &View, entity| view.entity(entity)?.file();
    let moved = |&entity: &EntityId| {
        let scanned = || found.iter().find(|moved| moved.entity == entity);
        let from = file(was, entity).map(|file| file.path);
        let from = from.or_else(|| Some(scanned()?.from.clone()))?;
        let FileRef { path: to, state } = file(now, entity)?;
        let listed = was.listed(&from);
        let same = now.listed(&to) == listed;
        let looked = state != FileState::Unscanned;
        let stays = looked && listed.is_some() && now.listed(&from) == listed;
        let paths = paths(&from, &to).filter(|(from, to)| from != to)?;
        (same || !stays).then_some((same, paths))
    };
    let mut moves: Vec<_> = changed.entities.iter().filter_map(moved).collect();
    moves.sort_by_key(|(same, _)| !same);
    moves.into_iter().map(|(_, paths)| paths).collect()
}

fn paths(from: &RelPath, to: &RelPath) -> Option<(LibPath, LibPath)> {
    Some((LibPath::parse(from.as_str())?, LibPath::parse(to.as_str())?))
}

/// What a value of [`BUILT_FROM`] names: as stored, and the entity it shows as now.
type Named = BTreeSet<(EntityId, Option<EntityId>)>;

/// The most keys a change names before it may be sent whole.
const MOST_KEYS: usize = 1024;

/// The joins `view` waits for, each entity with the one it goes into: those a scan
/// found, and each entity a write made without seeing its join shows again ([`rejoin`]).
/// What the entities that go hold shows on the one they go into until they are joined.
pub(super) struct Joins {
    into: BTreeMap<EntityId, EntityId>,
    /// Each entity some go into, with those.
    from: BTreeMap<EntityId, Vec<EntityId>>,
    /// Each entity a write showed again after its join ([`unjoined`]), whether or not it
    /// waits for a join.
    unjoined: BTreeSet<EntityId>,
}

impl Joins {
    pub(super) fn of(view: &View) -> Joins {
        let entities = view.entities().into_iter().map(|entity| entity.id());
        let unjoined = entities.filter(|entity| unjoined(view, *entity).is_some());
        Joins::with(view, unjoined.collect())
    }

    /// The joins `view` waits for, where `before` are those of a view from which the
    /// entities `changed` differ: only those, and those shown again before, are read.
    pub(super) fn after(view: &View, before: &Joins, changed: &Changed) -> Joins {
        let read = before.unjoined.iter().chain(&changed.entities).copied();
        let unjoined = read.filter(|entity| unjoined(view, *entity).is_some());
        Joins::with(view, unjoined.collect())
    }

    fn with(view: &View, unjoined: BTreeSet<EntityId>) -> Joins {
        let scanned = view.joined().iter().copied();
        let rejoined = unjoined.iter().filter_map(|&entity| {
            let into = rejoin(view, entity)?;
            Some(Joined { entity, into })
        });
        let pairs = scanned.chain(rejoined);
        let into: BTreeMap<_, _> = pairs.map(|joined| (joined.entity, joined.into)).collect();
        let mut from: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for (&entity, &to) in &into {
            from.entry(to).or_default().push(entity);
        }
        Joins {
            into,
            from,
            unjoined,
        }
    }

    pub(super) fn pairs(&self) -> impl Iterator<Item = Joined> + '_ {
        let pairs = self.into.iter();
        pairs.map(|(&entity, &into)| Joined { entity, into })
    }

    pub(super) fn goes(&self, entity: EntityId) -> bool {
        self.into.contains_key(&entity)
    }

    /// The entity `entity` shows as: the one it goes into, where it waits.
    pub(super) fn shown(&self, entity: EntityId) -> EntityId {
        self.into.get(&entity).copied().unwrap_or(entity)
    }

    /// `entity`, then each that a join will bring into it.
    pub(super) fn holders(&self, entity: EntityId) -> Vec<EntityId> {
        let goes = self.from.get(&entity).into_iter().flatten().copied();
        std::iter::once(entity).chain(goes).collect()
    }
}

/// The entity `entity`'s join named, where a write made without seeing that join shows
/// it again, in a deletion conflict with no file. One a scan reports joined is the
/// scan's to join.
fn unjoined(view: &View, entity: EntityId) -> Option<EntityId> {
    let scanned = view
        .joined()
        .binary_search_by_key(&entity, |joined| joined.entity);
    let shown = view.entity(entity)?;
    let unjoined = shown.deletion_conflicted() && shown.file().is_none() && scanned.is_err();
    unjoined
        .then(|| view.folded().joined_into(entity))
        .flatten()
}

/// The entity `entity`, [`unjoined`], waits to be joined into: where its joins lead. A
/// join leads only to a lower id, as binding's do, so two writers never join two
/// entities into each other.
fn rejoin(view: &View, entity: EntityId) -> Option<EntityId> {
    let mut into = entity;
    while let Some(next) = unjoined(view, into).and_then(|named| view.resolve(named)) {
        if next >= into {
            break;
        }
        into = next;
    }
    (into != entity && unjoined(view, into).is_none()).then_some(into)
}

/// The WAVs `holders` name as built from, one for each entity they name now, or for
/// each id named where it names none.
fn built_from(view: &View, joins: &Joins, holders: &[EntityId]) -> Vec<Source> {
    let related = holders.iter().filter_map(|held| view.entity(*held));
    let related = related.flat_map(|held| held.relations(BUILT_FROM).related);
    let mut sources: BTreeMap<EntityId, Source> = BTreeMap::new();
    for related in related {
        let to = related.to.map(|to| joins.shown(to));
        let source = Source {
            name: related.value.name,
            to,
        };
        let one = sources
            .entry(to.unwrap_or(related.value.to))
            .or_insert(source.clone());
        *one = source.min(one.clone());
    }
    let mut sources: Vec<Source> = sources.into_values().collect();
    sources.sort();
    sources
}

/// What the values of [`BUILT_FROM`] that `held` holds name.
fn holding(held: &toshokan::EntityView<'_>, joins: &Joins) -> Named {
    let related = held.relations(BUILT_FROM).related.into_iter();
    let named = related.map(|related| (related.value.to, related.to.map(|to| joins.shown(to))));
    named.collect()
}

/// What each piano library names, where `before` is what it named in a view from which
/// the entities `changed` differ and `view` waits for the same joins: each that changed
/// is read again, and of the others only what names an entity that changed or another
/// than it names. With the libraries whose Built from differs.
fn named_after(
    view: &View,
    joins: &Joins,
    mut before: BTreeMap<EntityId, Named>,
    changed: &Changed,
) -> (BTreeMap<EntityId, Named>, Vec<EntityId>) {
    let mut reached = Vec::new();
    for entity in &changed.entities {
        let now = view.entity(*entity).map(|held| holding(&held, joins));
        let now = now.filter(|now| !now.is_empty());
        let was = match now {
            Some(now) => before.insert(*entity, now),
            None => before.remove(entity),
        };
        if was.as_ref() != before.get(entity) {
            reached.push(*entity);
        }
    }
    for (holder, named) in before.iter_mut() {
        let stale = |(stored, to): &(EntityId, Option<EntityId>)| {
            changed.entities.contains(stored) || *to != Some(*stored)
        };
        if changed.entities.contains(holder) || !named.iter().any(stale) {
            continue;
        }
        let again = named.iter().map(|(stored, _)| {
            let to = view.resolve(*stored).map(|to| joins.shown(to));
            (*stored, to)
        });
        let again: Named = again.collect();
        if again != *named {
            *named = again;
            reached.push(*holder);
        }
    }
    (before, reached)
}

/// Each holder of a value of [`BUILT_FROM`] with what its values name.
fn named(view: &View, joins: &Joins) -> BTreeMap<EntityId, Named> {
    let mut named: BTreeMap<_, Named> = BTreeMap::new();
    for related in view.relations(BUILT_FROM).related {
        let to = related.to.map(|to| joins.shown(to));
        named
            .entry(related.from)
            .or_default()
            .insert((related.value.to, to));
    }
    named
}

/// What `holders` hold under [`AGREED`], whatever the values beside each other are.
pub(super) fn agreed(view: &View, holders: &[EntityId]) -> keys::Agreed {
    let held = holders.iter();
    let held = held.flat_map(|held| view.folded().register(*held, AGREED.name()));
    keys::Agreed::of(held.map(|write| write.value))
}

/// The links `view` shows for the file the first of `holders` is bound to, one for each
/// keyboard, in order: of the members that the holders hold on a keyboard, the greatest
/// as stored, as it stands in what they hold under [`AGREED`].
fn links(view: &View, holders: &[EntityId]) -> Vec<Link> {
    let agreed = agreed(view, holders);
    let held = holders.iter();
    let held = held.flat_map(|held| view.folded().members(*held, LINKS.name()));
    let members = keys::members(held).into_iter();
    let greatest: BTreeMap<_, _> = members
        .map(|(_, member)| (member.keyboard.clone(), member))
        .collect();
    greatest
        .values()
        .map(|member| agreed.link(member))
        .collect()
}

/// Every value of the set `key` on any entity.
fn values(view: &View, key: toshokan::Set<String>) -> BTreeSet<String> {
    let listed = view.values(key).values.into_iter();
    listed.map(|(value, _)| value).collect()
}

/// `path` as drawbar shows it: none with a name that starts with a dot.
fn visible(path: &RelPath) -> Option<LibPath> {
    let path = LibPath::parse(path.as_str())?;
    let hidden = path.components().any(|name| name.starts_with('.'));
    (!hidden).then_some(path)
}

#[cfg(test)]
mod tests {
    use toshokan::blocking::Library;
    use toshokan::env::{ExactNames, SeededRandom, TestClock};
    use toshokan::simulator::Machine;
    use toshokan::{Expect, Io, MemDisk, Root};

    use super::*;
    use crate::store::keys::{self, Recording};

    type Writer = Library<Machine>;

    /// A folder that holds Take.wav and Grand.npno, which writers of one library share.
    struct Folder {
        disk: MemDisk,
        clock: TestClock,
    }

    impl Folder {
        fn new() -> Folder {
            let disk = MemDisk::new();
            for (path, bytes) in [(TAKE, &b"take"[..]), (GRAND, &b"grand"[..])] {
                let path = RelPath::new(path).unwrap();
                let bytes = bytes.to_vec();
                let made = Io::Create {
                    root: Root::Folder,
                    path,
                    bytes,
                };
                disk.perform(made).unwrap();
            }
            Folder {
                disk,
                clock: TestClock::at(1_000),
            }
        }

        /// A writer of its own install, open, that has read the library once.
        fn writer(&self, seed: u64) -> Writer {
            let random = Box::new(SeededRandom::new(seed));
            let clock = Box::new(self.clock.clone());
            let env = super::super::keeper::env(clock, random, Box::new(ExactNames));
            let machine = Machine {
                folder: self.disk.clone(),
                local: MemDisk::new(),
            };
            let (mut library, _) =
                Library::open(machine, keys::layout(), &keys::schema(), env).unwrap();
            library.rescan().unwrap();
            library
        }
    }

    const TAKE: &str = "Take.wav";
    const GRAND: &str = "Grand.npno";

    fn listed(view: &View, at: &RelPath) -> Expect {
        let listed = view.listed(at).unwrap();
        Expect::Listed {
            len: listed.len,
            modified: listed.modified,
        }
    }

    /// A new entity, with no file, wearing `tag`.
    fn plain(writer: &mut Writer, tag: &str) -> EntityId {
        let (made, entity) = writer.intent("Tag").create(|e| {
            e.add(TAGS, tag.to_string());
        });
        made.commit().unwrap();
        entity
    }

    /// The entity of the file at `path` as `view` reads it, made in `built` where it has
    /// none.
    fn entity_at<'w>(
        built: toshokan::intent::Intent<&'w mut Writer>,
        view: &View,
        path: &str,
    ) -> (toshokan::intent::Intent<&'w mut Writer>, EntityId) {
        let at = RelPath::new(path).unwrap();
        match view.at(&at) {
            Some(entity) => (built, entity.id()),
            None => built.create(|e| {
                e.adopt(&at, listed(view, &at));
            }),
        }
    }

    fn tag(writer: &mut Writer, entity: EntityId, tag: &str) {
        let made = writer.intent("Tag").add(entity, TAGS, tag.to_string());
        made.commit().unwrap();
    }

    fn join(writer: &mut Writer, entity: EntityId, into: EntityId) {
        writer.intent("Join").join(entity, into).commit().unwrap();
    }

    fn waiting(writer: &Writer) -> Vec<Joined> {
        Joins::of(&writer.view()).pairs().collect()
    }

    /// Three entities with no file, lowest first, each wearing its own tag.
    fn three(writer: &mut Writer) -> [EntityId; 3] {
        let mut made = [plain(writer, "a"), plain(writer, "b"), plain(writer, "c")];
        made.sort();
        made
    }

    /// One drawbar joins the highest of three entities into the middle one and that into
    /// the lowest; another, which read none of it, tags the two it joined away. Both wait
    /// to be joined into the lowest.
    #[test]
    fn a_chain_of_joins_a_write_undid_waits_to_join_into_its_end() {
        let folder = Folder::new();
        let mut joiner = folder.writer(1);
        let [low, mid, high] = three(&mut joiner);
        let mut unseen = folder.writer(2);
        join(&mut joiner, high, mid);
        join(&mut joiner, mid, low);
        tag(&mut unseen, high, "x");
        tag(&mut unseen, mid, "y");
        let into_low = |entity| Joined { entity, into: low };
        assert_eq!(waiting(&folder.writer(3)), [mid, high].map(into_low));
    }

    /// Two entities joined each into the other, each shown again by a write that did not
    /// see the join: neither join leads to a lower id, so neither waits.
    #[test]
    fn entities_joined_into_each_other_wait_for_no_join() {
        let folder = Folder::new();
        let mut joiner = folder.writer(1);
        let low = plain(&mut joiner, "a");
        let high = plain(&mut joiner, "b");
        let (low, high) = (low.min(high), low.max(high));
        let mut unseen = folder.writer(2);
        join(&mut joiner, low, high);
        tag(&mut unseen, low, "x");
        joiner.refresh().unwrap();
        join(&mut joiner, high, low);
        tag(&mut unseen, high, "y");
        let reader = folder.writer(3);
        let view = reader.view();
        assert_eq!(waiting(&reader), []);
        assert!(view.entity(low).is_some() && view.entity(high).is_some());
    }

    /// Two drawbars each make an entity of Take.wav, and a third joins the higher into an
    /// entity with no file. The one that made the higher saves Take.wav through it, as it
    /// was, before it reads the join: a scan finds that entity's file is the lower one's,
    /// and it waits to be joined into that one, not into where its join went.
    #[test]
    fn an_entity_a_scan_finds_joined_waits_for_the_scans_join() {
        let folder = Folder::new();
        let at = RelPath::new(TAKE).unwrap();
        let mut writers: Vec<Writer> = (1..=2).map(|seed| folder.writer(seed)).collect();
        let made: Vec<EntityId> = writers
            .iter_mut()
            .map(|writer| {
                let view = writer.view();
                let (made, entity) = writer.intent("Tag").create(|e| {
                    e.adopt(&at, listed(&view, &at)).add(TAGS, "t".to_string());
                });
                made.commit().unwrap();
                entity
            })
            .collect();
        let (bound, saver) = match made[0] < made[1] {
            true => (made[0], 1),
            false => (made[1], 0),
        };
        let held = made[saver];
        let mut joiner = folder.writer(3);
        let elsewhere = plain(&mut joiner, "elsewhere");
        joiner.refresh().unwrap();
        join(&mut joiner, held, elsewhere);
        let writer = &mut writers[saver];
        let expect = listed(&writer.view(), &at);
        let saved = writer
            .intent("Save")
            .save(held, &at, b"take".to_vec(), expect);
        saved.commit().unwrap();
        let reader = folder.writer(4);
        let view = reader.view();
        assert_eq!(view.folded().joined_into(held), Some(elsewhere));
        let pair = Joined {
            entity: held,
            into: bound,
        };
        assert!(waiting(&reader).contains(&pair), "{:?}", waiting(&reader));
    }

    /// Two drawbars each join the highest of three entities, one into each of the other
    /// two, before either reads the other's; a third tags it unseen. It waits to be joined
    /// into the one the later join names.
    #[test]
    fn an_entity_joined_into_two_at_once_waits_for_the_later_join() {
        let folder = Folder::new();
        let mut maker = folder.writer(1);
        let [one, other, high] = three(&mut maker);
        let [mut first, mut second, mut unseen] = [2, 3, 4].map(|seed| folder.writer(seed));
        join(&mut first, high, one);
        join(&mut second, high, other);
        tag(&mut unseen, high, "x");
        let reader = folder.writer(5);
        let later = reader.view().folded().joined_into(high).unwrap();
        assert!([one, other].contains(&later));
        let pair = Joined {
            entity: high,
            into: later,
        };
        assert_eq!(waiting(&reader), [pair]);
    }

    /// A drawbar that writes nothing reads a library whose WAV was joined away and shown
    /// again by a tag no join has followed: the library's Built from names the WAV's file,
    /// the tag is on it, and the WAV is listed once.
    #[test]
    fn a_reader_that_joins_nothing_shows_what_waits_on_the_entity_it_joins_into() {
        let folder = Folder::new();
        let mut writers: Vec<Writer> = (1..=2).map(|seed| folder.writer(seed)).collect();
        let made: Vec<EntityId> = writers
            .iter_mut()
            .map(|writer| {
                let view = writer.view();
                let built = writer.intent("Build");
                let (built, wav) = entity_at(built, &view, TAKE);
                let (built, piano) = built.create(|e| {
                    e.add(TAGS, "piano".to_string());
                });
                let recording = Recording {
                    to: wav,
                    name: TAKE.into(),
                };
                built.add(piano, BUILT_FROM, recording).commit().unwrap();
                wav
            })
            .collect();
        let (stays, goes) = (made[0].min(made[1]), made[0].max(made[1]));
        let mut joiner = folder.writer(3);
        join(&mut joiner, goes, stays);
        let goer = usize::from(made[1] == goes);
        tag(&mut writers[goer], goes, "late");
        let reader = folder.writer(4);
        let view = reader.view();
        assert!(view.entity(goes).is_some(), "shown again");
        let shown = Shown::of(&view);
        let worn = &shown.worn[&stays];
        assert!(worn.contains("late"), "{worn:?}");
        assert!(shown.files.contains_key(&Key::Entity(stays)));
        let sources: Vec<_> = shown.built_from.values().flatten().collect();
        assert!(!sources.is_empty());
        for source in sources {
            assert_eq!(source.to, Some(stays));
        }
    }

    /// One drawbar tags Grand.npno and another builds it from Take.wav, each through an
    /// entity of its own. Until they are joined, Grand.npno shows the Built from of both,
    /// whichever entity keeps the file.
    #[test]
    fn a_library_two_entities_hold_shows_the_built_from_of_both_until_they_are_joined() {
        let mut kept = BTreeSet::new();
        for seed in (1..20).step_by(2) {
            let folder = Folder::new();
            let [mut tagger, mut builder] = [seed, seed + 1].map(|seed| folder.writer(seed));
            let view = tagger.view();
            let (made, grand) = entity_at(tagger.intent("Tag"), &view, GRAND);
            made.add(grand, TAGS, "piano".to_string()).commit().unwrap();
            let view = builder.view();
            let built = builder.intent("Build");
            let (built, wav) = entity_at(built, &view, TAKE);
            let (built, piano) = entity_at(built, &view, GRAND);
            let recording = Recording {
                to: wav,
                name: TAKE.into(),
            };
            built.add(piano, BUILT_FROM, recording).commit().unwrap();
            let reader = folder.writer(seed + 2);
            let view = reader.view();
            let bound = view.at(&RelPath::new(GRAND).unwrap()).unwrap().id();
            assert_eq!(bound, grand.min(piano), "{seed}");
            let shown = Shown::of(&view);
            let source = Source {
                name: TAKE.into(),
                to: Some(wav),
            };
            assert_eq!(shown.built_from.get(&bound), Some(&vec![source]), "{seed}");
            assert_eq!(shown.built_from.len(), 1, "{seed}");
            kept.insert(bound == piano);
        }
        assert_eq!(kept.len(), 2, "either entity keeps the file");
    }

    /// Grand names C, which was joined into B, and B was deleted, so it names nothing.
    /// A join of B into A made before that delete was read then arrives: Grand names A.
    /// What changed reaches Grand, though neither the entity it stores nor the one it
    /// names now is among the entities that changed.
    #[test]
    fn a_join_far_along_what_a_library_names_reaches_the_library() {
        let folder = Folder::new();
        let at = RelPath::new(TAKE).unwrap();
        let mut maker = folder.writer(1);
        let view = maker.view();
        let built = maker.intent("Make");
        let (built, a) = built.create(|e| {
            e.adopt(&at, listed(&view, &at)).add(TAGS, "x".to_string());
        });
        let (built, b) = built.create(|e| {
            e.add(TAGS, "x".to_string());
        });
        let (built, c) = built.create(|e| {
            e.add(TAGS, "x".to_string());
        });
        let (built, grand) = built.create(|e| {
            e.add(TAGS, "piano".to_string());
        });
        let recording = Recording {
            to: c,
            name: TAKE.into(),
        };
        built.add(grand, BUILT_FROM, recording).commit().unwrap();
        join(&mut maker, c, b);
        let mut late = folder.writer(2);
        maker.intent("Delete").delete(b).commit().unwrap();
        let mut reader = folder.writer(3);
        let before = reader.view();
        assert_eq!(before.resolve(c), None);
        join(&mut late, b, a);
        reader.refresh().unwrap();
        let view = reader.view();
        assert_eq!(view.resolve(c), Some(a));
        let mut shown = Shown::of(&before);
        let (_, change, _) = Seen::next(view.clone(), Some(Seen::of(before.clone())), &[]);
        shown.apply(change);
        assert_eq!(shown, Shown::of(&view));
        assert_eq!(shown.built_from[&grand][0].to, Some(a));
    }

    /// A view in which no entity changed takes over what was read of the one before, and
    /// what it changes for the app is what showing it whole would differ by.
    #[test]
    fn a_view_where_no_entity_changed_shows_as_one_read_whole() {
        let folder = Folder::new();
        let mut writer = folder.writer(1);
        let view = writer.view();
        let built = writer.intent("Build");
        let (built, wav) = entity_at(built, &view, TAKE);
        let (built, piano) = entity_at(built, &view, GRAND);
        let recording = Recording {
            to: wav,
            name: TAKE.into(),
        };
        built.add(piano, BUILT_FROM, recording).commit().unwrap();
        let before = writer.view();
        let made = Io::Create {
            root: Root::Folder,
            path: RelPath::new("Other.ne5p").unwrap(),
            bytes: b"other".to_vec(),
        };
        folder.disk.perform(made).unwrap();
        writer.rescan().unwrap();
        let view = writer.view();
        assert!(view.changed_since(&before).entities.is_empty());
        let mut shown = Shown::of(&before);
        let (_, change, _) = Seen::next(view.clone(), Some(Seen::of(before)), &[]);
        assert!(matches!(change, Change::Keys { .. }), "{change:?}");
        shown.apply(change);
        assert_eq!(shown, Shown::of(&view));
    }

    /// Until a change joins them, the file two drawbars each tagged before either saw the
    /// other's tag shows the tags of both, and the entity joined into its own shows nothing.
    #[test]
    fn a_file_two_entities_hold_shows_the_tags_of_both_until_they_are_joined() {
        let folder = MemDisk::new();
        let at = RelPath::new("Grand.ne5p").unwrap();
        let bytes = b"grand".to_vec();
        let path = at.clone();
        let made = Io::Create {
            root: Root::Folder,
            path,
            bytes,
        };
        folder.perform(made).unwrap();
        let clock = TestClock::at(1_000);
        let open = |seed| {
            let random = Box::new(SeededRandom::new(seed));
            let env =
                super::super::keeper::env(Box::new(clock.clone()), random, Box::new(ExactNames));
            let machine = Machine {
                folder: folder.clone(),
                local: MemDisk::new(),
            };
            let (mut library, _) =
                Library::open(machine, keys::layout(), &keys::schema(), env).unwrap();
            library.rescan().unwrap();
            library
        };
        let (mut here, mut there) = (open(1), open(2));
        for (library, tag) in [(&mut here, "Live"), (&mut there, "Studio")] {
            let listed = library.view().listed(&at).unwrap();
            let expect = Expect::Listed {
                len: listed.len,
                modified: listed.modified,
            };
            let intent = library.intent("Tag").create(|e| {
                e.adopt(&at, expect).add(TAGS, tag.to_string());
            });
            intent.0.commit().unwrap();
        }
        here.refresh().unwrap();
        let view = here.view();
        let [joined] = view.joined() else {
            panic!("one entity joined: {:?}", view.joined());
        };
        let shown = Shown::of(&view);
        let both = BTreeSet::from(["Live".to_string(), "Studio".to_string()]);
        assert_eq!(shown.worn.get(&joined.into), Some(&both));
        assert_eq!(shown.worn.get(&joined.entity), None);
        assert_eq!(shown.lost, BTreeMap::new());
        let file = LibPath::parse("Grand.ne5p").unwrap();
        let files: Vec<&LibPath> = shown.files.values().map(|(path, _)| path).collect();
        assert_eq!(files, [&file]);
    }

    /// A file moved by copying it, which gives it a new time, is followed, as nothing is
    /// left where it was.
    #[test]
    fn a_file_moved_by_a_copy_with_a_new_time_is_followed() {
        let folder = Folder::new();
        let mut writer = folder.writer(1);
        let view = writer.view();
        let (built, _) = entity_at(writer.intent("Tag"), &view, TAKE);
        built.commit().unwrap();
        let before = writer.view();
        let [from, to] = [TAKE, "Moved.wav"].map(|path| RelPath::new(path).unwrap());
        let (root, bytes) = (Root::Folder, b"take".to_vec());
        let path = to.clone();
        folder
            .disk
            .perform(Io::Create { root, path, bytes })
            .unwrap();
        let path = from.clone();
        folder.disk.perform(Io::Remove { root, path }).unwrap();
        let found = writer.rescan().unwrap().scan.moved;
        let view = writer.view();
        assert_ne!(view.listed(&to), before.listed(&from), "a new time");
        let (_, _, moves) = Seen::next(view, Some(Seen::of(before)), &found);
        assert_eq!(moves, [paths(&from, &to).unwrap()]);
    }
}
