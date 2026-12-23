pub mod access;
pub mod combine;
pub mod data;
pub mod filter;
pub mod iter;
#[cfg(feature = "parallel")]
pub(crate) mod par;
pub mod table;
#[cfg(feature = "trackers")]
pub(crate) mod tracker;

use std::marker::PhantomData;

use crate::{
    db::{ArchetypeId, Database, Tick},
    id::{Id, allocator::NotAlive},
};

use data::{QueryData, ReadOnlyData, SliceData};
use filter::QueryFilter;
use iter::QueryIter;

/// Error returned when fetching one id fails.
#[derive(Debug, Clone, Copy, thiserror::Error)]
pub enum GetError {
    #[error(transparent)]
    NotAlive(#[from] NotAlive),
    #[error("id does not match the query")]
    NoMatch,
}

/// What `D` fetches from `id`.
///
/// # Safety
/// The caller holds the access `D` reports for `'w`.
#[inline]
pub(crate) unsafe fn fetch_one<'w, D: QueryData>(db: &'w Database, id: Id) -> Result<D::Value<'w>, GetError> {
    let r = db.ids.row(id)?;
    let archetype = &db.archetypes[r.archetype];
    let state = D::resolve(archetype).ok_or(GetError::NoMatch)?;
    // SAFETY:
    // - `state` was resolved for `id`'s archetype, and `r.row` is its row.
    // - the caller holds `D`'s access.
    unsafe { D::fetch_row(&mut D::fetch(state, db, archetype), r.row as usize) }.ok_or(GetError::NoMatch)
}

/// A query was run against a database other than the one it was created for.
#[derive(Debug, thiserror::Error)]
#[error("database mismatch: expected {expected}, got {received}")]
pub struct DatabaseMismatch {
    pub expected: u64,
    pub received: u64,
}

/// A cached archetype query fetching `D` from every id whose archetype matches
/// `D` and `F`. A `D` that writes something it also reads or writes elsewhere
/// fails to compile.
///
/// The query does not borrow the [`Database`]: [`run`](Self::run) and
/// [`view`](Self::view) lend it with the database for one run, as a
/// [`QueryHandle`]. Archetypes are never removed, so each run only checks
/// archetypes created since the last.
pub struct Query<D: QueryData, F: QueryFilter = ()> {
    db_id: u64,
    /// Every matched archetype, with the state `D` resolved for it, in the
    /// order they were matched.
    matched: Vec<(ArchetypeId, D::State)>,
    /// For each checked archetype, its index in `matched` if it matched.
    slots: Vec<Option<u32>>,
    /// When `F` is ordered, each matched archetype's order and index in
    /// `matched`, sorted by order and, within one order, by index.
    order: Vec<(u32, u32)>,
    marker: PhantomData<fn() -> F>,
}

impl<D: QueryData, F: QueryFilter> Query<D, F> {
    /// Creates an empty query for `db`.
    pub fn new(db: &Database) -> Self {
        const {
            access::check(&D::ACCESS);
            let _ = F::ORDERED;
        };
        Self { db_id: db.db_id(), matched: vec![], slots: vec![], order: vec![], marker: PhantomData }
    }

    /// Checks every archetype created since the last update.
    fn update(&mut self, db: &Database) -> Result<(), DatabaseMismatch> {
        if self.db_id != db.db_id() {
            return Err(DatabaseMismatch { expected: self.db_id, received: db.db_id() });
        }

        let archetypes = &db.archetypes;
        let seen = self.slots.len();

        archetypes.ids_from(seen).for_each(|id| {
            let archetype = &archetypes[id];
            let slot = if F::matches(archetype) {
                D::resolve(archetype).map(|state| {
                    let slot = self.matched.len() as u32;
                    self.matched.push((id, state));
                    if F::ORDERED {
                        let key = F::order(archetype);
                        let at = self.order.partition_point(|&(k, _)| k <= key);
                        self.order.insert(at, (key, slot));
                    }
                    slot
                })
            } else {
                None
            };
            self.slots.push(slot);
        });

        Ok(())
    }

    /// Calls `f` with every matched archetype and its state, in the order
    /// runs visit them.
    #[inline(always)]
    fn visit(&self, mut f: impl FnMut(ArchetypeId, D::State)) {
        if F::ORDERED {
            for &(_, i) in &self.order {
                let (id, state) = self.matched[i as usize];
                f(id, state);
            }
        } else {
            for &(id, state) in &self.matched {
                f(id, state);
            }
        }
    }

    /// The query, lent with `db` for one run that writes what `D` writes.
    /// The archetypes created since the last run are checked first.
    #[inline]
    pub fn run<'w>(&'w mut self, db: &'w mut Database) -> Result<QueryHandle<'w, D, F>, DatabaseMismatch> {
        self.update(db)?;
        // SAFETY: the query was just updated, and `db` is borrowed uniquely
        // for `'w`.
        Ok(unsafe { QueryHandle::new(self, db) })
    }

    /// The query, lent with `db` for one run that only reads. The
    /// archetypes created since the last run are checked first.
    #[inline]
    pub fn view<'w>(&'w mut self, db: &'w Database) -> Result<QueryHandle<'w, D, F>, DatabaseMismatch>
    where
        D: ReadOnlyData,
    {
        self.update(db)?;
        // SAFETY: the query was just updated, `D` only reads, and `db` is
        // borrowed for `'w`, so nothing writes it.
        Ok(unsafe { QueryHandle::new(self, db) })
    }

    /// Calls `f` with the item of every matched row.
    ///
    /// # Safety
    /// The caller holds the access `D` reports for `'w`, this query was
    /// updated against `db`, and `f` keeps no item past its call.
    #[inline]
    unsafe fn walk<'w>(&self, db: &'w Database, f: impl FnMut(D::Value<'w>)) {
        // SAFETY: forwarded from the caller; `f` keeps no item past its call.
        unsafe { QueryIter::new(self, db) }.for_each(f);
    }

    /// Calls `f` with the slices of every non-empty matched archetype in
    /// which anything `D` reads or writes, or any row, changed at or after
    /// `since`.
    ///
    /// # Safety
    /// The caller holds the access `D` reports for `'w`.
    ///
    /// # Panics
    /// Panics if `since` is past the database's tick, so it was not handed out
    /// by this database.
    unsafe fn walk_archetypes<'w>(&self, db: &'w Database, since: Tick, mut f: impl FnMut(D::Slice<'w>))
    where
        D: SliceData,
    {
        assert!(since <= db.tick(), "`since` is past the database's tick, so another database handed it out");

        let Tick(since) = since;
        self.visit(|id, state| {
            let archetype = &db.archetypes[id];
            let len = archetype.num_rows() as usize;

            if len == 0 {
                return;
            }

            if since > 0 {
                let written = archetype.data.rows_written().max(D::written(state, db, archetype));

                if written < since {
                    return;
                }
            }

            // SAFETY:
            // - `state` was resolved for this archetype
            // - `len` is its row count
            // - caller holds `D`'s access
            f(unsafe { D::slice(D::fetch(state, db, archetype), len) });
        });
    }

    /// The item of `id`.
    ///
    /// # Safety
    /// The caller holds the access `D` reports for `'w`, and this query was
    /// updated against `db`.
    unsafe fn get_row<'w>(&self, db: &'w Database, id: Id) -> Result<D::Value<'w>, GetError> {
        let r = db.ids.row(id)?;
        let idx = r.archetype.index();
        let Some(Some(slot)) = self.slots.get(idx) else {
            return Err(GetError::NoMatch);
        };
        let (aid, state) = self.matched[*slot as usize];
        let archetype = &db.archetypes[aid];
        // SAFETY:
        // - `state` was resolved for this archetype,
        // - `r.row` is a live row
        // - caller holds `D`'s access.
        unsafe { D::fetch_row(&mut D::fetch(state, db, archetype), r.row as usize) }.ok_or(GetError::NoMatch)
    }
}

/// A query lent with its database for one run, by [`Query::run`] or
/// [`Query::view`]. While it lives, the run holds the access `D` reports:
/// the database is borrowed uniquely, or `D` only reads and the database is
/// borrowed shared. It stays on the thread it was made on, where its
/// recorders record.
pub struct QueryHandle<'w, D: QueryData, F: QueryFilter> {
    query: &'w Query<D, F>,
    db: &'w Database,
    /// Keeps the handle on its thread.
    marker: PhantomData<*const ()>,
}

impl<'w, D: QueryData, F: QueryFilter> QueryHandle<'w, D, F> {
    /// The handle of `query`, updated against `db`.
    ///
    /// # Safety
    /// `query` was updated against `db` since the database last changed, and
    /// the caller holds the access `D` reports for `'w`.
    #[inline(always)]
    pub(crate) unsafe fn new(query: &'w Query<D, F>, db: &'w Database) -> Self {
        Self { query, db, marker: PhantomData }
    }

    /// Calls `f` with the item of every matched row. Each item lives for
    /// one call.
    pub fn each(&mut self, f: impl for<'r> FnMut(D::Value<'r>)) {
        // SAFETY: the query was updated against the database, the handle
        // holds `D`'s access, and `self` is borrowed uniquely while each item
        // lives, which `f` can't keep.
        unsafe { self.query.walk(self.db, f) };
    }

    /// The items of every matched row, living as long as the handle's
    /// borrows.
    pub fn iter(&self) -> QueryIter<'w, 'w, D, F>
    where
        D: ReadOnlyData,
    {
        // SAFETY: the query was updated against the database, the handle
        // holds `D`'s access, and items of a query that only reads may
        // coexist.
        unsafe { QueryIter::new(self.query, self.db) }
    }

    /// The items of every matched row, in the order [`each`](Self::each)
    /// visits them, living while `self` is borrowed. Items may be kept while
    /// later ones are produced, so a query that writes a component and also
    /// reads it through `up`, or that writes a whole table or relation,
    /// fails to compile; `each` takes those.
    ///
    /// ```
    /// # use hex_db::{Database, Query, schema};
    /// # schema! { pub component Pos: f32; pub component Vel: f32; }
    /// # let mut db = Database::new();
    /// # db.insert::<Pos>(1.0).unwrap();
    /// let mut q = Query::<&mut Pos>::new(&db);
    /// let mut run = q.run(&mut db).unwrap();
    /// let mut all: Vec<&mut f32> = run.iter_mut().collect();
    /// all.sort_by(|a, b| a.total_cmp(b));
    /// *all[0] = 0.0;
    /// ```
    ///
    /// ```compile_fail
    /// # use hex_db::{Cascade, Database, Query, Up, schema};
    /// # schema! { pub component World: f32; pub relation ChildOf { hierarchy } }
    /// # let mut db = Database::new();
    /// let mut q = Query::<(&mut World, Option<Up<ChildOf, &World>>), Cascade<ChildOf>>::new(&db);
    /// let _ = q.run(&mut db).unwrap().iter_mut().count();
    /// ```
    ///
    /// ```compile_fail
    /// # use hex_db::{Database, Query, Table, schema};
    /// # schema! { pub component Pos: f32; pub table Score { points: u32 } }
    /// # let mut db = Database::new();
    /// let mut q = Query::<(&Pos, Table<&mut Score>)>::new(&db);
    /// let _ = q.run(&mut db).unwrap().iter_mut().count();
    /// ```
    ///
    /// ```compile_fail
    /// # use hex_db::{Database, Query, Rel, schema};
    /// # schema! { pub component Pos: f32; pub relation Likes {} }
    /// # let mut db = Database::new();
    /// let mut q = Query::<(&Pos, Rel<&mut Likes>)>::new(&db);
    /// let _ = q.run(&mut db).unwrap().iter_mut().count();
    /// ```
    pub fn iter_mut(&mut self) -> QueryIter<'_, '_, D, F> {
        const { access::check_items(&D::ACCESS) };
        // SAFETY: the query was updated against the database, the handle
        // holds `D`'s access, `self` is borrowed uniquely while the items
        // live, and the check above lets items coexist.
        unsafe { QueryIter::new(self.query, self.db) }
    }

    /// The item of `id`, living as long as the handle's borrows.
    pub fn get(&self, id: Id) -> Result<D::Value<'w>, GetError>
    where
        D: ReadOnlyData,
    {
        // SAFETY: the query was updated against the database, and the
        // handle holds `D`'s access, which only reads.
        unsafe { self.query.get_row(self.db, id) }
    }

    /// The item of `id`, living while `self` is borrowed.
    pub fn get_mut(&mut self, id: Id) -> Result<D::Value<'_>, GetError> {
        // SAFETY: the query was updated against the database, the handle
        // holds `D`'s access, and `self` is borrowed uniquely while the item
        // lives.
        unsafe { self.query.get_row(self.db, id) }
    }

    /// Calls `f` with the column slices of every non-empty matched archetype
    /// in which anything `D` reads or writes, or any row, changed at or after
    /// `since`; with `Tick::ZERO`, every non-empty matched archetype. Slices
    /// of different archetypes never overlap, so they live while `self` is
    /// borrowed.
    ///
    /// # Panics
    /// Panics if `since` is past the database's tick, so it was not handed out
    /// by this database.
    pub fn each_archetype<'s>(&'s mut self, since: Tick, f: impl FnMut(D::Slice<'s>))
    where
        D: SliceData,
    {
        // SAFETY: the query was updated against the database, the handle
        // holds `D`'s access, and `self` is borrowed uniquely while the slices
        // live.
        unsafe { self.query.walk_archetypes(self.db, since, f) };
    }
}
