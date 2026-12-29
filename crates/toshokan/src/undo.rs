//! Undo and redo: compensating intents, per writer, for this session's intents.

use std::collections::{BTreeMap, BTreeSet};

use crate::contribution::{FieldKey, Name};
use crate::error::{Invalid, Refusal};
use crate::ids::{EntityId, EntryHash, WriterId};
use crate::log::{Displaced, Entry, FileFact, Logged, Op, Ref};
use crate::merge::{Exists, Folded, Write};
use crate::path::RelPath;
use crate::plan::{Expect, FactChange, FileChange, Plan};
use crate::report::HistoryItem;
use crate::schema::Raw;
use crate::view::View;

/// This session's intents, oldest first, with what is undone.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct History {
    items: Vec<HistoryItem>,
    /// The entries the next undos reverse, latest last.
    done: Vec<EntryHash>,
    /// The entries the next redos reverse, latest last.
    undone: Vec<EntryHash>,
    /// The item of each intent, undo and redo.
    origins: BTreeMap<EntryHash, usize>,
    /// Each intent of this session, with what reversing it needs.
    kept: BTreeMap<EntryHash, (Logged, Before)>,
    /// The entry of the latest intent, undo or redo.
    last: Option<EntryHash>,
    /// The final intents, whose writes undo takes for another writer's: a join
    /// holds what the joined entity held, a settlement what another writer did.
    finals: BTreeSet<EntryHash>,
}

/// How an intent being committed enters this session's history.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Entering {
    /// As a step of its own, which ends every redo.
    #[default]
    Step,
    /// As the undo or redo of this entry.
    Reversing(EntryHash),
    /// Not at all: it only joins entities, settles another writer's record, or its
    /// writer commits it as final.
    Final,
}

impl Entering {
    /// How committing `plan` enters the history.
    pub fn of(plan: &Plan) -> Self {
        let only_joins = plan.created.is_empty() && plan.facts.is_empty() && plan.files.is_empty();
        match plan.reverses {
            Some(entry) => Entering::Reversing(entry),
            None if plan.r#final || (only_joins && !plan.joins.is_empty()) => Entering::Final,
            None => Entering::Step,
        }
    }
}

/// What an intent replaced, as reversing it needs: the state it was committed
/// over is gone from the merge once the intent replaced it.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct Before {
    /// Per register the intent wrote, the latest value of the writes it
    /// replaced, `None` for a clear or for none.
    pub registers: BTreeMap<(EntityId, String), Option<Raw>>,
    /// Per entity whose file the intent wrote, the latest file of the writes it
    /// replaced, or where the binding found that file moved.
    pub files: BTreeMap<EntityId, Option<FileFact>>,
    /// Per entity the intent deleted, the changes that give it back the values
    /// the delete ended: each register's latest value, each member and where its
    /// file is.
    pub revived: BTreeMap<EntityId, Vec<FactChange>>,
    /// Per entity the intent brought back, the entity that the latest delete it
    /// replaced which names one had joined it into.
    pub joined: BTreeMap<EntityId, EntityId>,
}

impl Before {
    /// What `ops` replace in `folded`, the state they were committed over, with
    /// each file where `moved`, the pins of the moves the binding found then,
    /// says it was.
    pub fn of(ops: &[Op], folded: &Folded, moved: &[Op]) -> Self {
        fn latest<V: Clone>(writes: Vec<Write<Option<V>>>, replaces: &[Ref]) -> Option<V> {
            let replaced = writes
                .into_iter()
                .filter(|write| replaces.contains(&write.named()));
            replaced
                .max_by_key(|write| (write.at, write.by, write.entry))
                .and_then(|write| write.value)
        }
        let mut before = Self::default();
        for op in ops {
            match op {
                Op::Write {
                    entity,
                    key,
                    replaces,
                    ..
                } => {
                    let value = latest(folded.register_writes(*entity, key), replaces);
                    before.registers.insert((*entity, key.clone()), value);
                }
                Op::File {
                    entity, replaces, ..
                } => {
                    let file = latest(folded.file_writes(*entity), replaces);
                    before.files.insert(*entity, found(moved, *entity).or(file));
                }
                Op::Delete { entity, .. } => {
                    before
                        .revived
                        .insert(*entity, values(folded, moved, *entity));
                }
                Op::Create {
                    entity, replaces, ..
                } => {
                    let replaced = folded.existence(*entity).into_iter();
                    let replaced = replaced.filter(|write| replaces.contains(&write.named()));
                    let joins = replaced.filter_map(|write| match write.value {
                        Exists::Deleted { into } => {
                            Some(((write.at, write.by, write.entry), into?))
                        }
                        Exists::Created => None,
                    });
                    if let Some((_, into)) = joins.max_by_key(|(order, _)| *order) {
                        before.joined.insert(*entity, into);
                    }
                }
                _ => {}
            }
        }
        before
    }
}

/// Where the pin of `entity` among `moved` says its file is.
fn found(moved: &[Op], entity: EntityId) -> Option<FileFact> {
    moved.iter().find_map(|op| match op {
        Op::Pin {
            entity: pinned,
            file,
            ..
        } if *pinned == entity => Some(file.clone()),
        _ => None,
    })
}

/// The changes that write `entity`'s register values, members and file as
/// `folded` shows them, its file where `moved` says it is.
fn values(folded: &Folded, moved: &[Op], entity: EntityId) -> Vec<FactChange> {
    let mut changes = Vec::new();
    let files = folded.file_writes(entity).into_iter();
    let file = files.max_by_key(|write| (write.at, write.by, write.entry));
    let file = file.and_then(|write| write.value);
    if let Some(file) = found(moved, entity).or(file) {
        changes.push(FactChange::File { entity, file });
    }
    for key in folded.registers(entity) {
        let writes = folded.register_writes(entity, key);
        let latest = writes
            .into_iter()
            .max_by_key(|write| (write.at, write.by, write.entry));
        if let Some(value) = latest.and_then(|write| write.value) {
            let key = key.to_owned();
            changes.push(FactChange::Set { entity, key, value });
        }
    }
    let members: BTreeSet<(Name, Raw)> = folded
        .live_writes(entity)
        .into_iter()
        .filter_map(|(field, _)| match field {
            FieldKey::Member(_, key, member) => Some((key, member)),
            _ => None,
        })
        .collect();
    for (key, member) in members {
        if folded.members(entity, &key).contains(&member) {
            let key = key.to_string();
            changes.push(FactChange::Add {
                entity,
                key,
                value: member,
            });
        }
    }
    changes
}

/// Whether an intent whose ops are `ops` may be a step of the history: one that
/// only dismisses runs is not.
pub fn is_step<'a>(ops: impl IntoIterator<Item = &'a Op>) -> bool {
    let mut ops = ops.into_iter().peekable();
    ops.peek().is_none() || !ops.all(|op| matches!(op, Op::Dismiss { .. }))
}

impl History {
    /// Adds this writer's next intent `entry`, which logs `logged`, committed over
    /// what `before` says it replaced. An intent reversing the latest done intent
    /// is its undo; one reversing the latest undo is a redo, which the next undo
    /// reverses. Any other intent starts a new item and ends every redo. An intent
    /// that only dismisses runs, or enters as [`Entering::Final`], is no item.
    pub fn push(&mut self, entry: &Entry, logged: Logged, entering: Entering, before: Before) {
        let reverses = match entering {
            Entering::Final => {
                self.finals.insert(entry.hash());
                return;
            }
            Entering::Step => None,
            Entering::Reversing(reverses) => Some(reverses),
        };
        if !is_step(&logged.ops) {
            return;
        }
        let label = logged.label.clone();
        let hash = entry.hash();
        self.last = Some(hash);
        self.kept.insert(hash, (logged, before));
        let reversed = reverses.and_then(|reverses| {
            let item = *self.origins.get(&reverses)?;
            if self.done.last() == Some(&reverses) {
                self.done.pop();
                self.undone.push(hash);
                Some((item, true))
            } else if self.undone.last() == Some(&reverses) {
                self.undone.pop();
                self.done.push(hash);
                Some((item, false))
            } else {
                None
            }
        });
        match reversed {
            Some((item, undone)) => {
                self.items[item].undone = undone;
                self.origins.insert(hash, item);
            }
            None => {
                self.origins.insert(hash, self.items.len());
                self.items.push(HistoryItem {
                    intent: hash,
                    label,
                    at: entry.at(),
                    undone: false,
                });
                self.done.push(hash);
                self.undone.clear();
            }
        }
    }

    pub fn items(&self) -> &[HistoryItem] {
        &self.items
    }

    /// The entry of this session's latest intent, undo or redo.
    pub fn last(&self) -> Option<EntryHash> {
        self.last
    }

    /// Lets go of the intent the next undo would reverse, as once its undo is
    /// refused: the next undo reaches the one before it.
    pub fn forget_undo(&mut self) {
        self.done.pop();
    }

    /// Lets go of the undo the next redo would reverse, as once its redo is refused.
    pub fn forget_redo(&mut self) {
        self.undone.pop();
    }

    /// The plan reversing the latest intent not undone, with [`Plan::reverses`]
    /// naming it. `writer` is this writer's id.
    pub fn plan_undo(&self, writer: WriterId, view: &View) -> Result<Plan, Refusal> {
        self.reverse_latest(&self.done, writer, view.folded())
    }

    /// The plan reapplying the latest undone intent, while nothing was committed
    /// since its undo.
    pub fn plan_redo(&self, writer: WriterId, view: &View) -> Result<Plan, Refusal> {
        self.reverse_latest(&self.undone, writer, view.folded())
    }

    fn reverse_latest(
        &self,
        stack: &[EntryHash],
        writer: WriterId,
        folded: &Folded,
    ) -> Result<Plan, Refusal> {
        let latest = stack.last().ok_or(Refusal::Nothing)?;
        let (logged, before) = self.kept.get(latest).ok_or(Refusal::Nothing)?;
        let reversing = Reversing {
            writer,
            finals: &self.finals,
            folded,
            before,
            displaced: &logged.displaced,
        };
        reverse(*latest, logged, &reversing)
    }
}

/// The plan that compensates `intent`, one of the reversing writer's intents,
/// which logged `logged`.
fn reverse(intent: EntryHash, logged: &Logged, reversing: &Reversing) -> Result<Plan, Refusal> {
    let before = reversing.before;
    let recreated: BTreeSet<EntityId> = logged
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Create { entity, .. } => Some(*entity),
            _ => None,
        })
        .collect();
    let mut plan = Plan {
        label: logged.label.clone(),
        reverses: Some(intent),
        ..Plan::default()
    };
    let mut trees: Vec<MovedBack> = logged
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Tree { from, to } => Some(MovedBack {
                from: to.clone(),
                to: from.clone(),
                held: Vec::new(),
            }),
            _ => None,
        })
        .collect();
    let mut undone: Vec<Option<FileChange>> = Vec::new();
    let mut facts = Vec::new();
    for op in &logged.ops {
        match op {
            Op::Create { entity, .. } => {
                reversing.existence(*entity, Exists::Created)?;
                reversing.only_own_writes(*entity)?;
                facts.push(FactChange::Delete {
                    entity: *entity,
                    into: before.joined.get(entity).copied(),
                });
            }
            Op::Delete { entity, into, .. } => {
                reversing.existence(*entity, Exists::Deleted { into: *into })?;
                facts.push(FactChange::Revive { entity: *entity });
                let revived = before.revived.get(entity).into_iter().flatten();
                facts.extend(revived.cloned());
            }
            Op::Write {
                entity, key, value, ..
            } if !recreated.contains(entity) => {
                facts.push(reversing.write(*entity, key, value)?);
            }
            Op::Add {
                entity, key, value, ..
            } if !recreated.contains(entity) => {
                facts.extend(reversing.add(*entity, key, value)?);
            }
            Op::Remove {
                entity, key, value, ..
            } if !recreated.contains(entity) => {
                facts.push(reversing.remove(*entity, key, value)?);
            }
            Op::File { entity, file, .. } => {
                let change = reversing.file(*entity, file.as_ref())?;
                undone.extend(carried(&mut trees, file.as_ref(), change).map(Some));
            }
            Op::Path { from, file } => {
                let change = reversing.path(from.as_ref(), file.as_ref());
                undone.extend(carried(&mut trees, file.as_ref(), change).map(Some));
            }
            Op::Dir { path, made } => undone.push(Some(match made {
                true => FileChange::RemoveDir { path: path.clone() },
                false => FileChange::MakeDir { path: path.clone() },
            })),
            Op::Tree { .. } => undone.push(None),
            Op::Write { .. }
            | Op::Add { .. }
            | Op::Remove { .. }
            | Op::Pin { .. }
            | Op::Dismiss { .. }
            | Op::Unknown(_) => {}
        }
    }
    let mut trees = trees.into_iter().map(|tree| FileChange::MoveBack {
        from: tree.from,
        to: tree.to,
        held: tree.held,
    });
    let in_order: Vec<FileChange> = undone
        .into_iter()
        .filter_map(|change| change.or_else(|| trees.next()))
        .collect();
    plan.files.extend(in_order.into_iter().rev());
    // ⚠️ The log keeps trees, then directories, then files, whatever order the intent
    // made them in, so a directory the intent removed is made again before anything
    // moves back into it, and one it made is removed after everything moved out.
    // One it made in a tree it moved is named as the move left it, so it is removed
    // before the tree moves back.
    let moved: Vec<&RelPath> = logged
        .ops
        .iter()
        .filter_map(|op| match op {
            Op::Tree { to, .. } => Some(to),
            _ => None,
        })
        .collect();
    let in_moved = |path: &RelPath| moved.iter().any(|to| path.starts_with(to) && path != *to);
    plan.files.sort_by_key(|change| match change {
        FileChange::MakeDir { .. } => 0,
        FileChange::RemoveDir { path } if in_moved(path) => 0,
        FileChange::RemoveDir { .. } => 2,
        _ => 1,
    });
    plan.facts = facts.into_iter().map(|change| (change, None)).collect();
    Ok(plan)
}

/// A tree move being undone as one move back, with the files it carries back.
struct MovedBack {
    from: RelPath,
    to: RelPath,
    held: Vec<(RelPath, Expect)>,
}

impl MovedBack {
    /// Takes `change` when it renames the file at `at` to where the move back
    /// carries it, keeping only what it expects there.
    fn takes(&mut self, at: &RelPath, change: &FileChange) -> bool {
        let (FileChange::Rename { to, expect, .. } | FileChange::RenameFile { to, expect, .. }) =
            change
        else {
            return false;
        };
        let carried = at.rebase(&self.from, &self.to).as_ref() == Some(to);
        if carried {
            self.held.push((at.clone(), *expect));
        }
        carried
    }
}

/// `change` to the file `file` describes, unless one of `trees` carries it back.
fn carried(
    trees: &mut [MovedBack],
    file: Option<&FileFact>,
    change: Option<FileChange>,
) -> Option<FileChange> {
    let change = change?;
    let taken =
        file.is_some_and(|file| trees.iter_mut().any(|tree| tree.takes(&file.path, &change)));
    (!taken).then_some(change)
}

struct Reversing<'a> {
    writer: WriterId,
    finals: &'a BTreeSet<EntryHash>,
    folded: &'a Folded,
    before: &'a Before,
    displaced: &'a [Displaced],
}

fn changed<V>(write: &Write<V>) -> Refusal {
    Refusal::ChangedSince {
        by: write.by,
        entry: write.entry,
    }
}

impl Reversing<'_> {
    /// Whether another writer made `write`, or this one made it in a final intent.
    fn foreign<V>(&self, write: &Write<V>) -> bool {
        write.by != self.writer || self.finals.contains(&write.entry)
    }

    /// Refuses unless every surviving existence write of `entity` is as `left`.
    fn existence(&self, entity: EntityId, left: Exists) -> Result<(), Refusal> {
        let survivors = self.folded.existence(entity);
        match survivors.iter().rev().find(|write| write.value != left) {
            Some(write) => Err(changed(write)),
            None => Ok(()),
        }
    }

    /// Refuses when a [`Reversing::foreign`] field write on `entity` is live.
    fn only_own_writes(&self, entity: EntityId) -> Result<(), Refusal> {
        let live = self.folded.live_writes(entity);
        match live.iter().rev().find(|(_, write)| self.foreign(write)) {
            Some((_, write)) => Err(changed(write)),
            None => Ok(()),
        }
    }

    /// Refuses unless `entity` is shown and no delete of it survives, naming the
    /// latest delete.
    fn shown(&self, entity: EntityId) -> Result<(), Refusal> {
        let existence = self.folded.existence(entity);
        let delete = existence.iter().rev().find(|write| !write.value.created());
        match (delete, existence.is_empty()) {
            (Some(write), _) => Err(changed(write)),
            (None, true) => Err(Refusal::Invalid(Invalid::NoEntity(entity))),
            (None, false) => Ok(()),
        }
    }

    /// Writes back the latest value the write replaced, once the register holds
    /// only what the write left.
    fn write(
        &self,
        entity: EntityId,
        key: &str,
        value: &Option<Raw>,
    ) -> Result<FactChange, Refusal> {
        self.shown(entity)?;
        let survivors = self.folded.register_writes(entity, key);
        if let Some(write) = survivors.iter().rev().find(|write| write.value != *value) {
            return Err(changed(write));
        }
        let key = key.to_owned();
        let previous = self
            .before
            .registers
            .get(&(entity, key.clone()))
            .cloned()
            .flatten();
        Ok(match previous {
            Some(value) => FactChange::Set { entity, key, value },
            None => FactChange::Clear { entity, key },
        })
    }

    /// Removes `value` again, unless another writer added or removed it since.
    /// `None` when only this writer's removal of it is live.
    fn add(&self, entity: EntityId, key: &str, value: &Raw) -> Result<Option<FactChange>, Refusal> {
        self.shown(entity)?;
        let tags = self.folded.tags(entity, key, value);
        if let Some(tag) = tags.iter().rev().find(|tag| self.foreign(tag)) {
            return Err(changed(tag));
        }
        if !tags.iter().any(|tag| tag.value) {
            return Ok(None);
        }
        Ok(Some(FactChange::Remove {
            entity,
            key: key.to_owned(),
            value: value.clone(),
        }))
    }

    /// Adds `value` back, unless another writer added it since.
    fn remove(&self, entity: EntityId, key: &str, value: &Raw) -> Result<FactChange, Refusal> {
        self.shown(entity)?;
        let tags = self.folded.tags(entity, key, value);
        if let Some(tag) = tags.iter().rev().find(|tag| self.foreign(tag)) {
            return Err(changed(tag));
        }
        Ok(FactChange::Add {
            entity,
            key: key.to_owned(),
            value: value.clone(),
        })
    }

    /// The file effect that puts back what an effect on a file no entity is bound
    /// to changed: the displaced bytes from the trash, the old name, or the trash
    /// for a file the effect added.
    fn path(&self, from: Option<&RelPath>, file: Option<&FileFact>) -> Option<FileChange> {
        let restore = |path: &RelPath, expect| {
            let item = self.displaced.iter().find(|item| item.from == *path)?;
            Some(FileChange::RestoreFile {
                item: item.item,
                to: path.clone(),
                expect,
            })
        };
        match (from, file) {
            (Some(from), Some(file)) if *from == file.path => {
                restore(from, Expect::Holds(file.identity))
            }
            (Some(from), Some(file)) => Some(FileChange::RenameFile {
                from: file.path.clone(),
                to: from.clone(),
                expect: Expect::Holds(file.identity),
            }),
            (None, Some(file)) => Some(FileChange::TrashFile {
                path: file.path.clone(),
                expect: Expect::Holds(file.identity),
            }),
            (Some(from), None) => restore(from, Expect::Absent),
            (None, None) => None,
        }
    }

    /// The file effect that puts back what a file write changed: the displaced
    /// bytes from the trash, the old name, or the trash for a file the write
    /// added.
    fn file(
        &self,
        entity: EntityId,
        file: Option<&FileFact>,
    ) -> Result<Option<FileChange>, Refusal> {
        // Where moves copy, putting a file back gives it a new modification time: only
        // its path and identity say whether it is still the file this intent wrote.
        let held = |fact: Option<&FileFact>| fact.map(|fact| (fact.path.clone(), fact.identity));
        let wrote = held(file);
        let survivors = self.folded.file_writes(entity);
        if let Some(write) = survivors
            .iter()
            .rev()
            .find(|write| held(write.value.as_ref()) != wrote)
        {
            return Err(changed(write));
        }
        let old = self.before.files.get(&entity).cloned().flatten();
        let restore = |path: &RelPath, expect| {
            let item = self.displaced.iter().find(|item| item.from == *path)?;
            Some(FileChange::Restore {
                entity,
                item: item.item,
                to: path.clone(),
                expect,
            })
        };
        Ok(match (file, old) {
            (Some(new), old) => {
                let back = match old {
                    Some(old) if old.path != new.path => Some(FileChange::Rename {
                        entity,
                        to: old.path,
                        expect: Expect::Holds(new.identity),
                    }),
                    Some(_) => None,
                    None => Some(FileChange::Trash {
                        entity,
                        expect: Expect::Holds(new.identity),
                    }),
                };
                restore(&new.path, Expect::Holds(new.identity)).or(back)
            }
            (None, Some(old)) => restore(&old.path, Expect::Absent),
            (None, None) => None,
        })
    }
}
