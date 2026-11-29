//! Building an intent: one user action, one commit, one undo step.
//!
//! ```ignore
//! let (intent, piano) = lib.intent("Import B3 Split").create(|e| {
//!     e.save(&piano_path, piano_bytes, Expect::Absent);
//! });
//! let (intent, program) = intent.create(|e| {
//!     e.set(ORIGIN, bundle).set(PLAYS, piano);
//! });
//! intent.add(program, TAGS, tag).commit()?;
//! ```
//!
//! Building checks nothing and writes nothing; it only draws the ids of the
//! entities the intent creates, so one intent can create entities that name each
//! other. Commit checks every precondition before anything is written; a refused
//! intent changes nothing.

use std::collections::BTreeSet;

use crate::error::Invalid;
use crate::ids::EntityId;
use crate::log::{Observed, Op, Ref, Run};
use crate::merge::{Folded, Write};
use crate::path::RelPath;
use crate::plan::{Content, Expect, FactChange, FileChange, Plan};
use crate::report::Joined;
use crate::schema::{KeyKind, Raw, Register, Schema, Set, Value};

/// The library an intent is built for and committed through: a driver's.
pub trait Driver {
    /// What the driver fills a saved file from.
    type Source;

    /// A source holding `bytes`.
    fn bytes(bytes: Vec<u8>) -> Self::Source;

    /// An id for an entity the intent creates, from the library's randomness.
    fn entity_id(&mut self) -> EntityId;
}

/// An intent being built for `library`, which commits it.
pub struct Intent<L: Driver> {
    library: L,
    plan: Plan,
    /// What each [`Content`] of the plan is filled from.
    sources: Vec<L::Source>,
    /// The first value that could not be written as JSON; commit refuses with it.
    invalid: Option<Invalid>,
}

/// An entity the intent creates, inside [`Intent::create`].
pub struct Creating<'p, S> {
    plan: &'p mut Plan,
    sources: &'p mut Vec<S>,
    /// The driver's [`Driver::bytes`].
    bytes: fn(Vec<u8>) -> S,
    entity: EntityId,
    invalid: &'p mut Option<Invalid>,
}

impl<L: Driver> Intent<L> {
    pub fn new(library: L, label: &str) -> Self {
        Self {
            library,
            plan: Plan {
                label: label.to_owned(),
                ..Plan::default()
            },
            sources: Vec::new(),
            invalid: None,
        }
    }

    /// The library, the plan so far or why commit will refuse it for an encoding,
    /// and what the plan's contents are filled from, in order.
    pub fn into_parts(self) -> (L, Result<Plan, Invalid>, Vec<L::Source>) {
        let plan = match self.invalid {
            Some(invalid) => Err(invalid),
            None => Ok(self.plan),
        };
        (self.library, plan, self.sources)
    }

    /// Creates an entity, describes it, and returns the intent with the entity's
    /// id, which later changes of this intent, other entities' fields among them,
    /// may name.
    pub fn create(
        mut self,
        describe: impl FnOnce(&mut Creating<'_, L::Source>),
    ) -> (Self, EntityId) {
        let entity = self.library.entity_id();
        self.plan.created.push(entity);
        describe(&mut Creating {
            plan: &mut self.plan,
            sources: &mut self.sources,
            bytes: L::bytes,
            entity,
            invalid: &mut self.invalid,
        });
        (self, entity)
    }

    /// Replaces every write of `key` this writer has observed, which resolves a
    /// conflict.
    pub fn set<T: Value>(mut self, entity: EntityId, key: Register<T>, value: T) -> Self {
        set(&mut self.plan, &mut self.invalid, entity, key, &value);
        self
    }

    pub fn clear<T: Value>(mut self, entity: EntityId, key: Register<T>) -> Self {
        self.plan.facts.push((
            FactChange::Clear {
                entity,
                key: key.name().to_owned(),
            },
            None,
        ));
        self
    }

    pub fn add<T: Value>(mut self, entity: EntityId, key: Set<T>, value: T) -> Self {
        add(&mut self.plan, &mut self.invalid, entity, key, &value);
        self
    }

    /// Adds the member stored as `value`, which may hold more than `T` reads, as a
    /// member a newer writer wrote does.
    pub fn add_stored<T: Value>(mut self, entity: EntityId, key: Set<T>, value: Raw) -> Self {
        self.plan.facts.push((
            FactChange::Add {
                entity,
                key: key.name().to_owned(),
                value,
            },
            None,
        ));
        self
    }

    /// Removes every add of `value` this writer has observed.
    pub fn remove<T: Value>(mut self, entity: EntityId, key: Set<T>, value: &T) -> Self {
        match encode(&mut self.invalid, key.name(), value) {
            Some(value) => self.remove_stored(entity, key, value),
            None => self,
        }
    }

    /// Removes every add of the member stored as `value`, which may hold more than
    /// `T` reads, as a member a newer writer wrote does.
    pub fn remove_stored<T: Value>(mut self, entity: EntityId, key: Set<T>, value: Raw) -> Self {
        self.plan.facts.push((
            FactChange::Remove {
                entity,
                key: key.name().to_owned(),
                value,
            },
            None,
        ));
        self
    }

    /// Deletes the entity, observing every field write this writer has seen. Its
    /// file stays where it is unless the intent also trashes it.
    pub fn delete(mut self, entity: EntityId) -> Self {
        let delete = FactChange::Delete { entity, into: None };
        self.plan.facts.push((delete, None));
        self
    }

    /// Gives `into` each member of each set `entity` holds that `into` does not,
    /// and `entity`'s shown value of each register `into` holds no value of, under
    /// every key, the schema's or not, then deletes `entity`. The delete names
    /// `into`, so a relation that names `entity` resolves to `into`
    /// ([`crate::View::resolve`]). Refused unless both are shown and differ, and
    /// where the intent also deletes or joins `into`, or deletes, brings back or
    /// joins `entity` again. An intent that only joins entities is no step of
    /// undo, which takes its writes for another writer's.
    pub fn join(mut self, entity: EntityId, into: EntityId) -> Self {
        self.plan.joins.push(Joined { entity, into });
        self
    }

    /// Commits it as final: no step of undo, leaving redo as it was, and undo takes
    /// its writes for another writer's.
    pub fn as_final(mut self) -> Self {
        self.plan.r#final = true;
        self
    }

    /// Brings a deleted entity back with the fields it had, or settles a deletion
    /// conflict in favor of keeping it.
    pub fn revive(mut self, entity: EntityId) -> Self {
        self.plan.facts.push((FactChange::Revive { entity }, None));
        self
    }

    /// Makes `change` as this writer's own, settling nothing against any run.
    pub fn change(mut self, change: FactChange) -> Self {
        self.plan.facts.push((change, None));
        self
    }

    /// Takes `change`, one of the changes [`crate::report::Item`] shows of the
    /// run `run`: it is committed as any change, and settles its field against
    /// that run's writes. An intent may take from several runs.
    pub fn take(mut self, run: Run, change: FactChange) -> Self {
        self.plan.facts.push((change, Some(run)));
        self
    }

    /// Dismisses the run `run` of an item: no reader merges or shows it again,
    /// nor the entries after it. Unplaced lines stay hidden while their `run` is
    /// exactly this one.
    pub fn dismiss(mut self, run: Run) -> Self {
        self.plan.dismiss.push(run);
        self
    }

    /// Writes `bytes` as the entity's file at `path`.
    pub fn save(self, entity: EntityId, path: &RelPath, bytes: Vec<u8>, expect: Expect) -> Self {
        self.save_from(entity, path, L::bytes(bytes), expect)
    }

    /// Writes the entity's file at `path` from `source`, which the driver streams
    /// into this writer's staging as the commit runs.
    pub fn save_from(
        mut self,
        entity: EntityId,
        path: &RelPath,
        source: L::Source,
        expect: Expect,
    ) -> Self {
        save(
            &mut self.plan,
            &mut self.sources,
            entity,
            path,
            source,
            expect,
        );
        self
    }

    pub fn rename(mut self, entity: EntityId, to: &RelPath, expect: Expect) -> Self {
        self.plan.files.push(FileChange::Rename {
            entity,
            to: to.clone(),
            expect,
        });
        self
    }

    /// Moves the entity's file to the trash; the entity stays.
    pub fn trash(mut self, entity: EntityId, expect: Expect) -> Self {
        self.plan.files.push(FileChange::Trash { entity, expect });
        self
    }

    /// Makes the directory `path` where nothing is; undo removes it.
    pub fn make_dir(mut self, path: &RelPath) -> Self {
        self.plan
            .files
            .push(FileChange::MakeDir { path: path.clone() });
        self
    }

    /// Removes the directory `path`, which holds no file the library knows; undo
    /// makes it again.
    pub fn remove_dir(mut self, path: &RelPath) -> Self {
        self.plan
            .files
            .push(FileChange::RemoveDir { path: path.clone() });
        self
    }

    pub fn move_tree(mut self, from: &RelPath, to: &RelPath) -> Self {
        self.plan.files.push(FileChange::MoveTree {
            from: from.clone(),
            to: to.clone(),
        });
        self
    }

    /// Writes `bytes` as the file at `path`, which no entity is bound to: a file
    /// nothing is said about stays without an entity.
    pub fn save_file(self, path: &RelPath, bytes: Vec<u8>, expect: Expect) -> Self {
        self.save_file_from(path, L::bytes(bytes), expect)
    }

    /// Writes the file at `path`, which no entity is bound to, from `source`; see
    /// [`Intent::save_from`].
    pub fn save_file_from(mut self, path: &RelPath, source: L::Source, expect: Expect) -> Self {
        self.plan.files.push(FileChange::SaveFile {
            path: path.clone(),
            content: Content(self.sources.len()),
            expect,
        });
        self.sources.push(source);
        self
    }

    /// Renames the file at `from`, which no entity is bound to.
    pub fn rename_file(mut self, from: &RelPath, to: &RelPath, expect: Expect) -> Self {
        self.plan.files.push(FileChange::RenameFile {
            from: from.clone(),
            to: to.clone(),
            expect,
        });
        self
    }

    /// Moves the file at `path`, which no entity is bound to, to the trash.
    pub fn trash_file(mut self, path: &RelPath, expect: Expect) -> Self {
        self.plan.files.push(FileChange::TrashFile {
            path: path.clone(),
            expect,
        });
        self
    }
}

impl<S> Creating<'_, S> {
    /// The new entity's id.
    pub fn id(&self) -> EntityId {
        self.entity
    }

    pub fn set<T: Value>(&mut self, key: Register<T>, value: T) -> &mut Self {
        set(self.plan, self.invalid, self.entity, key, &value);
        self
    }

    pub fn add<T: Value>(&mut self, key: Set<T>, value: T) -> &mut Self {
        add(self.plan, self.invalid, self.entity, key, &value);
        self
    }

    /// Gives the new entity the library file at `path`, which holds what `expect`
    /// says: a file no entity is bound to, such as a copy.
    pub fn adopt(&mut self, path: &RelPath, expect: Expect) -> &mut Self {
        self.plan.files.push(FileChange::Adopt {
            entity: self.entity,
            path: path.clone(),
            expect,
        });
        self
    }

    /// Writes `bytes` as the new entity's file.
    pub fn save(&mut self, path: &RelPath, bytes: Vec<u8>, expect: Expect) -> &mut Self {
        let source = (self.bytes)(bytes);
        self.save_from(path, source, expect)
    }

    /// Writes the new entity's file from `source`; see [`Intent::save_from`].
    pub fn save_from(&mut self, path: &RelPath, source: S, expect: Expect) -> &mut Self {
        save(self.plan, self.sources, self.entity, path, source, expect);
        self
    }
}

fn save<S>(
    plan: &mut Plan,
    sources: &mut Vec<S>,
    entity: EntityId,
    path: &RelPath,
    source: S,
    expect: Expect,
) {
    plan.files.push(FileChange::Save {
        entity,
        path: path.clone(),
        content: Content(sources.len()),
        expect,
    });
    sources.push(source);
}

fn set<T: Value>(
    plan: &mut Plan,
    invalid: &mut Option<Invalid>,
    entity: EntityId,
    key: Register<T>,
    value: &T,
) {
    if let Some(value) = encode(invalid, key.name(), value) {
        plan.facts.push((
            FactChange::Set {
                entity,
                key: key.name().to_owned(),
                value,
            },
            None,
        ));
    }
}

fn add<T: Value>(
    plan: &mut Plan,
    invalid: &mut Option<Invalid>,
    entity: EntityId,
    key: Set<T>,
    value: &T,
) {
    if let Some(value) = encode(invalid, key.name(), value) {
        plan.facts.push((
            FactChange::Add {
                entity,
                key: key.name().to_owned(),
                value,
            },
            None,
        ));
    }
}

/// The value's JSON, or `None` after keeping the first failure in `invalid`.
fn encode<T: Value>(invalid: &mut Option<Invalid>, key: &str, value: &T) -> Option<Raw> {
    match Raw::of(value) {
        Ok(raw) => Some(raw),
        Err(error) => {
            invalid.get_or_insert(Invalid::Unencodable {
                key: key.to_owned(),
                reason: error.to_string(),
            });
            None
        }
    }
}

/// The ops that log `plan`'s facts against what this writer has observed in
/// `folded`: a create for each entity it creates, then each fact change in order,
/// then each join, then a dismissal of the runs `plan` dismisses. A write replaces
/// every live write of its register, an add or remove every live write of its
/// member, and a delete observes every live field write of its entity. Each fact
/// change taken from an item names its run.
///
/// Refuses a key the schema does not declare with the change's kind, a change
/// to an entity that is neither shown, created nor revived by the plan, and a
/// join of an entity not shown, into one not shown or into itself. Of several
/// changes to one register of one entity, or to one entity's existence, the last
/// is logged. A join of an entity the plan's ops delete, bring back or join
/// again, or into one they delete or join, is refused as of an entity not shown.
/// A plan that changes nothing is refused unless it reverses an entry or
/// dismisses a run.
pub fn ops(plan: &Plan, folded: &Folded, schema: &Schema) -> Result<Vec<Op>, Invalid> {
    let nothing = plan.created.is_empty()
        && plan.facts.is_empty()
        && plan.files.is_empty()
        && plan.joins.is_empty();
    if nothing && plan.reverses.is_none() && plan.dismiss.is_empty() {
        return Err(Invalid::Empty);
    }
    let revived: BTreeSet<EntityId> = plan
        .facts
        .iter()
        .filter_map(|(change, _)| match change {
            FactChange::Revive { entity } => Some(*entity),
            _ => None,
        })
        .collect();
    let writable = |entity: EntityId| {
        let known =
            plan.created.contains(&entity) || folded.present(entity) || revived.contains(&entity);
        match known {
            true => Ok(entity),
            false => Err(Invalid::NoEntity(entity)),
        }
    };
    let declared = |key: &str, kind: KeyKind| match schema.kind(key) == Some(kind) {
        true => Ok(key.to_owned()),
        false => Err(Invalid::UndeclaredKey(key.to_owned())),
    };

    let mut ops: Vec<Op> = plan
        .created
        .iter()
        .map(|&entity| Op::Create {
            entity,
            replaces: Vec::new(),
            take: None,
        })
        .collect();
    for (index, (change, take)) in plan.facts.iter().enumerate() {
        if superseded(&plan.facts[index + 1..], change) {
            continue;
        }
        let take = *take;
        let op = match change {
            FactChange::Set { entity, key, value } => {
                let entity = writable(*entity)?;
                register_write(
                    folded,
                    entity,
                    declared(key, KeyKind::Register)?,
                    Some(value),
                    take,
                )
            }
            FactChange::Clear { entity, key } => {
                let entity = writable(*entity)?;
                register_write(
                    folded,
                    entity,
                    declared(key, KeyKind::Register)?,
                    None,
                    take,
                )
            }
            FactChange::Add { entity, key, value } => {
                let entity = writable(*entity)?;
                let key = declared(key, KeyKind::Set)?;
                Op::Add {
                    replaces: member_writes(folded, entity, &key, value),
                    entity,
                    key,
                    value: value.clone(),
                    take,
                }
            }
            FactChange::Remove { entity, key, value } => {
                let entity = writable(*entity)?;
                let key = declared(key, KeyKind::Set)?;
                let tags = member_writes(folded, entity, &key, value);
                if tags.is_empty() && take.is_none() {
                    continue;
                }
                Op::Remove {
                    entity,
                    key,
                    value: value.clone(),
                    tags,
                    take,
                }
            }
            FactChange::Delete { entity, into } => {
                if !folded.present(*entity) && !revived.contains(entity) {
                    return Err(Invalid::NoEntity(*entity));
                }
                if *into == Some(*entity) {
                    return Err(Invalid::JoinedIntoItself(*entity));
                }
                delete(folded, *entity, *into, take)
            }
            FactChange::Revive { entity } => {
                let replaces = existence(folded, *entity);
                if replaces.is_empty() && take.is_none() {
                    return Err(Invalid::NoEntity(*entity));
                }
                Op::Create {
                    entity: *entity,
                    replaces,
                    take,
                }
            }
            FactChange::File { entity, file } => Op::Pin {
                entity: writable(*entity)?,
                file: file.clone(),
                replaces: folded
                    .file_writes(*entity)
                    .iter()
                    .map(Write::named)
                    .collect(),
                take,
            },
        };
        ops.push(op);
    }
    let (mut made, mut ended) = (BTreeSet::new(), BTreeSet::new());
    for op in &ops {
        match op {
            Op::Create { entity, .. } => made.insert(*entity),
            Op::Delete { entity, .. } => ended.insert(*entity),
            _ => false,
        };
    }
    for joined in &plan.joins {
        if made.contains(&joined.entity) || !ended.insert(joined.entity) {
            return Err(Invalid::NoEntity(joined.entity));
        }
    }
    for joined in &plan.joins {
        if joined.into != joined.entity && ended.contains(&joined.into) {
            return Err(Invalid::NoEntity(joined.into));
        }
        ops.extend(join(folded, *joined)?);
    }
    if !plan.dismiss.is_empty() {
        ops.push(Op::Dismiss {
            runs: plan.dismiss.clone(),
        });
    }
    Ok(ops)
}

/// The ops that give `joined.into` what `joined.entity` holds and it does not:
/// each member of each set, and the shown value of each register it holds no
/// value of, under every key, declared or not. Then the delete of
/// `joined.entity`, which names `joined.into`.
fn join(folded: &Folded, joined: Joined) -> Result<Vec<Op>, Invalid> {
    let Joined { entity, into } = joined;
    if entity == into {
        return Err(Invalid::JoinedIntoItself(entity));
    }
    if let Some(absent) = [entity, into].into_iter().find(|e| !folded.present(*e)) {
        return Err(Invalid::NoEntity(absent));
    }
    let mut ops = Vec::new();
    for name in folded.sets(entity) {
        let held = folded.members(into, name);
        let lacking = folded.members(entity, name).into_iter();
        let lacking = lacking.filter(|member| held.binary_search(member).is_err());
        ops.extend(lacking.map(|value| Op::Add {
            replaces: member_writes(folded, into, name, &value),
            entity: into,
            key: name.to_owned(),
            value,
            take: None,
        }));
    }
    for name in folded.registers(entity) {
        let shown = folded.register(entity, name).pop();
        let unset = folded.register(into, name).is_empty();
        if let (Some(shown), true) = (shown, unset) {
            let value = Some(&shown.value);
            ops.push(register_write(folded, into, name.to_owned(), value, None));
        }
    }
    ops.push(delete(folded, entity, Some(into), None));
    Ok(ops)
}

/// A delete of `entity` observing every live field write of it, which names the
/// entity `into` where a join deletes it.
fn delete(folded: &Folded, entity: EntityId, into: Option<EntityId>, take: Option<Run>) -> Op {
    let observed = folded.live_writes(entity).into_iter();
    let observed = observed.filter_map(|(field, write)| {
        Some(Observed {
            target: field.target()?,
            at: write.named(),
        })
    });
    Op::Delete {
        entity,
        replaces: existence(folded, entity),
        observed: observed.collect(),
        into,
        take,
    }
}

/// Whether a later change in `rest` writes the same register, or the same
/// entity's existence, as `change`.
fn superseded(rest: &[(FactChange, Option<Run>)], change: &FactChange) -> bool {
    let slot = |change: &FactChange| match change {
        FactChange::Set { entity, key, .. } | FactChange::Clear { entity, key } => {
            Some((*entity, Some(key.clone())))
        }
        FactChange::Delete { entity, .. } | FactChange::Revive { entity } => Some((*entity, None)),
        FactChange::Add { .. } | FactChange::Remove { .. } | FactChange::File { .. } => None,
    };
    let Some(own) = slot(change) else {
        return false;
    };
    rest.iter()
        .any(|(later, _)| slot(later).as_ref() == Some(&own))
}

fn register_write(
    folded: &Folded,
    entity: EntityId,
    key: String,
    value: Option<&Raw>,
    take: Option<Run>,
) -> Op {
    let replaces = folded
        .register_writes(entity, &key)
        .iter()
        .map(Write::named)
        .collect();
    Op::Write {
        entity,
        key,
        value: value.cloned(),
        replaces,
        take,
    }
}

/// The live adds and removes of `value` in a set.
fn member_writes(folded: &Folded, entity: EntityId, key: &str, value: &Raw) -> Vec<Ref> {
    folded
        .tags(entity, key, value)
        .iter()
        .map(Write::named)
        .collect()
}

fn existence(folded: &Folded, entity: EntityId) -> Vec<Ref> {
    folded.existence(entity).iter().map(Write::named).collect()
}
