use std::{iter::FusedIterator, marker::PhantomData, ops::Range, ptr::NonNull};

use crate::{
    commands::CommandBuffer,
    db::{ArchetypeId, Archetypes, Database, RowStore},
    id::Id,
    query::{
        DatabaseMismatch, GetError, Query,
        access::{self, Access},
        data::{QueryData, ReadOnlyData, Row, RowAccess},
        filter::QueryFilter,
    },
};

/// A query driven by the rows of a store, walked in the store's order. Each
/// row is joined with `D` from its id's archetype, and rows whose archetype
/// does not match `D` and `F` are skipped. `A` is `&S` to read the rows or
/// `&mut S` to write them.
///
/// As with [`Query`], [`run`](Self::run) and [`view`](Self::view) lend the
/// query with the database for one run, as a [`TableQueryHandle`].
pub struct TableQuery<A: RowAccess, D: QueryData = (), F: QueryFilter = ()> {
    query: Query<D, F>,
    marker: PhantomData<fn() -> A>,
}

impl<A: RowAccess, D: QueryData, F: QueryFilter> TableQuery<A, D, F> {
    /// Everything the query reads and writes.
    pub(crate) const ACCESS: Access = Access::All(&[A::ACCESS, D::ACCESS]);

    /// Whether runs visit every row of the store with one fetch, without
    /// looking up its id's archetype: `D` reaches nothing of the archetype
    /// or row, and `F` accepts every archetype, so every row is visited.
    const DIRECT: bool = D::ROWLESS && F::ALL;

    /// Creates an empty query for `db`.
    pub fn new(db: &Database) -> Self {
        const { access::check(&Self::ACCESS) };
        Self { query: Query::new(db), marker: PhantomData }
    }

    /// Checks every archetype created since the last update.
    #[inline]
    pub(crate) fn update(&mut self, db: &Database) -> Result<(), DatabaseMismatch> {
        self.query.update(db)
    }

    /// The query, lent with `db` for one run that writes what `A` and `D`
    /// write. The archetypes created since the last run are checked first.
    #[inline]
    pub fn run<'w>(&'w mut self, db: &'w mut Database) -> Result<TableQueryHandle<'w, A, D, F>, DatabaseMismatch> {
        self.update(db)?;
        // SAFETY: the query was just updated, and `db` is borrowed uniquely
        // for `'w`.
        Ok(unsafe { TableQueryHandle::new(self, db) })
    }

    /// The query, lent with `db` for one run that only reads. The
    /// archetypes created since the last run are checked first.
    #[inline]
    pub fn view<'w>(&'w mut self, db: &'w Database) -> Result<TableQueryHandle<'w, A, D, F>, DatabaseMismatch>
    where
        Row<A>: ReadOnlyData,
        D: ReadOnlyData,
    {
        self.update(db)?;
        // SAFETY: the query was just updated, it only reads, and `db` is
        // borrowed for `'w`, so nothing writes it.
        Ok(unsafe { TableQueryHandle::new(self, db) })
    }

    /// Starts a run against `db`: stamps what `A` writes, takes the store,
    /// and builds the one fetch of a direct query.
    ///
    /// # Safety
    /// This query was updated against `db`, which stays structurally
    /// unchanged while the run lives, and the caller holds the access
    /// `ACCESS` reports for `'w`.
    unsafe fn build<'w>(&self, db: &'w Database) -> Run<'_, 'w, A, D, F> {
        A::begin(db);
        let store = A::Store::store(db);
        let direct = Self::DIRECT.then(|| {
            let root = &db.archetypes[Archetypes::ROOT];
            let state = D::resolve(root).expect("rowless data resolves for every archetype");
            // SAFETY: `state` was resolved for the root archetype, of `db`,
            // and the caller holds `D`'s access.
            unsafe { D::fetch(state, db, root) }
        });
        Run {
            db,
            store,
            // SAFETY: the store is valid.
            len: unsafe { A::Store::len(store) },
            query: &self.query,
            direct,
            marker: PhantomData,
        }
    }

    /// Calls `f` with the row and item of every row whose id matches.
    ///
    /// # Safety
    /// The caller holds the access `ACCESS` reports for `'w`, this query was
    /// updated against `db`, and `f` keeps no item past its call.
    pub(crate) unsafe fn walk<'w>(&self, db: &'w Database, f: impl FnMut((A::Value<'w>, D::Value<'w>))) {
        // SAFETY: forwarded from the caller; `f` keeps no item past its call.
        unsafe { self.build(db).rows(None) }.for_each(f);
    }

    /// The row and item of `id`.
    ///
    /// # Safety
    /// The caller holds the access `ACCESS` reports for `'w`, and this query
    /// was updated against `db`.
    pub(crate) unsafe fn get_row<'w>(
        &self,
        db: &'w Database,
        id: Id,
    ) -> Result<(A::Value<'w>, D::Value<'w>), GetError> {
        let store = A::Store::store(db);
        // SAFETY: the store is valid.
        let slot = unsafe { A::Store::find(store, id) }.ok_or(GetError::NoMatch)?;
        // SAFETY: forwarded from the caller.
        let value = unsafe { self.query.get_row(db, id) }?;
        A::begin(db);
        // SAFETY: `slot` is `id`'s row, and the caller holds `A`'s access.
        Ok((unsafe { A::get(store, slot) }, value))
    }
}

/// One run of a table query: the store, with its row count, and what
/// serves each row: the one fetch of a direct query, or the query's matched
/// archetypes, whose fetches are built as rows reach them. Every piece of a
/// parallel run reads the same `Run`, each through its own
/// [`TableQueryIter`].
struct Run<'q, 'w, A: RowAccess, D: QueryData, F: QueryFilter> {
    db: &'w Database,
    store: <A::Store as RowStore>::Store,
    len: usize,
    query: &'q Query<D, F>,
    /// The fetch serving every row, when the query is direct.
    direct: Option<D::Fetch>,
    marker: PhantomData<fn() -> A>,
}

impl<A: RowAccess, D: QueryData, F: QueryFilter> Clone for Run<'_, '_, A, D, F> {
    #[inline(always)]
    fn clone(&self) -> Self {
        *self
    }
}

impl<A: RowAccess, D: QueryData, F: QueryFilter> Copy for Run<'_, '_, A, D, F> {}

// SAFETY: the run that builds it holds the query's access for the whole run,
// and the access checks guarantee that items of different rows may be
// produced and used on different threads at once. Each piece reaches its own
// rows only, through its own iterator, recording into its own buffer.
#[cfg(feature = "parallel")]
unsafe impl<A: RowAccess, D: QueryData, F: QueryFilter> Sync for Run<'_, '_, A, D, F> {}

impl<'q, 'w, A: RowAccess, D: QueryData, F: QueryFilter> Run<'q, 'w, A, D, F> {
    /// The rows and items of every row whose id matches, recording into
    /// `buf` instead of the database's commands when given.
    ///
    /// # Safety
    /// The run holds its access for `'w`; the caller keeps an item past the
    /// production of the next only when items of different rows may
    /// coexist, and `buf`, if given, stays valid and is reached only through
    /// the iterator's recorders while the iterator lives.
    #[inline(always)]
    unsafe fn rows(self, buf: Option<NonNull<CommandBuffer>>) -> TableQueryIter<'q, 'w, A, D, F> {
        // SAFETY: forwarded from the caller.
        unsafe { self.range(0..self.len, buf) }
    }

    /// As [`rows`](Self::rows), for the rows in `rows` only.
    ///
    /// # Safety
    /// As for `rows`, and `rows` lies within the store.
    #[inline(always)]
    unsafe fn range(self, rows: Range<usize>, buf: Option<NonNull<CommandBuffer>>) -> TableQueryIter<'q, 'w, A, D, F> {
        let redirect = |fetch| buf.map_or(fetch, |buf| D::record_into(fetch, buf));
        TableQueryIter { run: self, rows, archetype: None, fetch: self.direct.map(redirect), buf }
    }
}

/// The rows and items of a table query's rows whose ids match, in the
/// store's order. Made by [`TableQueryHandle::iter`] and
/// [`TableQueryHandle::iter_mut`].
pub struct TableQueryIter<'q, 'w, A: RowAccess, D: QueryData, F: QueryFilter> {
    run: Run<'q, 'w, A, D, F>,
    /// The rows of the store not yet reached.
    rows: Range<usize>,
    /// The archetype of the last row looked up.
    archetype: Option<ArchetypeId>,
    /// The fetch serving `archetype`'s rows, if it matched, or every row
    /// when the query is direct.
    fetch: Option<D::Fetch>,
    /// Where the fetch's recorders record, when not the database's
    /// commands.
    buf: Option<NonNull<CommandBuffer>>,
}

impl<'w, A: RowAccess, D: QueryData, F: QueryFilter> TableQueryIter<'_, 'w, A, D, F> {
    /// The row and item of row `index` of the store, if its id matches.
    ///
    /// # Safety
    /// `index` is a row of the store this iterator has not reached before.
    #[inline(always)]
    unsafe fn item(&mut self, index: usize) -> Option<(A::Value<'w>, D::Value<'w>)> {
        let run = self.run;
        // SAFETY: the store is valid and unchanged while `'w` lasts, and
        // `index` is one of its rows.
        let (id, slot) = unsafe { A::Store::at(run.store, index) };
        let row = if TableQuery::<A, D, F>::DIRECT {
            0
        } else {
            let r = run.db.ids.row(id).expect("a store holds rows of live ids");
            if self.archetype != Some(r.archetype) {
                self.archetype = Some(r.archetype);
                let m = run.query.slots.get(r.archetype.index()).copied().flatten();
                self.fetch = m.map(|m| {
                    let (aid, state) = run.query.matched[m as usize];
                    // SAFETY: `state` was resolved for this archetype, of the
                    // database the query was updated against, and the run
                    // holds `D`'s access.
                    let fetch = unsafe { D::fetch(state, run.db, &run.db.archetypes[aid]) };
                    self.buf.map_or(fetch, |buf| D::record_into(fetch, buf))
                });
            }
            r.row as usize
        };
        // SAFETY:
        // - the fetch serves every row when the query is direct, as `D` is
        //   rowless; otherwise it was built for the archetype `row` is a row
        //   of, and nothing changes while `'w` lasts.
        // - the run holds `D`'s access, and the creator of the iterator keeps
        //   items only where they may coexist.
        // - the recorders record into the database's commands, or into
        //   `buf`, which outlives the item.
        let value = unsafe { D::fetch_row(self.fetch.as_mut()?, row) }?;
        // SAFETY: `slot` is a row of the store, reached once, and the run
        // holds `A`'s access.
        Some((unsafe { A::get(run.store, slot) }, value))
    }
}

impl<'w, A: RowAccess, D: QueryData, F: QueryFilter> Iterator for TableQueryIter<'_, 'w, A, D, F> {
    type Item = (A::Value<'w>, D::Value<'w>);

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        while let Some(index) = self.rows.next() {
            // SAFETY: `index` is a row of the store, reached once.
            if let Some(item) = unsafe { self.item(index) } {
                return Some(item);
            }
        }
        None
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.rows.len()))
    }

    /// Visits the rest of the rows in one loop, instead of returning to
    /// [`next`](Self::next) between rows. [`for_each`](Iterator::for_each)
    /// and most consuming adapters run through it.
    #[inline]
    fn fold<B, G>(mut self, init: B, mut g: G) -> B
    where
        G: FnMut(B, Self::Item) -> B,
    {
        let mut acc = init;
        for index in self.rows.clone() {
            // SAFETY: `index` is a row of the store, reached once.
            if let Some(item) = unsafe { self.item(index) } {
                acc = g(acc, item);
            }
        }
        acc
    }
}

impl<A: RowAccess, D: QueryData, F: QueryFilter> FusedIterator for TableQueryIter<'_, '_, A, D, F> {}

/// A table query lent with its database for one run, by [`TableQuery::run`]
/// or [`TableQuery::view`]. While it lives, the run holds the access the
/// query reports: the database is borrowed uniquely, or the query only reads
/// and the database is borrowed shared. It stays on the thread it was made
/// on, where its recorders record.
pub struct TableQueryHandle<'w, A: RowAccess, D: QueryData, F: QueryFilter> {
    query: &'w TableQuery<A, D, F>,
    db: &'w Database,
    /// Keeps the handle on its thread.
    marker: PhantomData<*const ()>,
}

impl<'w, A: RowAccess, D: QueryData, F: QueryFilter> TableQueryHandle<'w, A, D, F> {
    /// The handle of `query`, updated against `db`.
    ///
    /// # Safety
    /// `query` was updated against `db` since the database last changed, and
    /// the caller holds the access the query reports for `'w`.
    #[inline(always)]
    pub(crate) unsafe fn new(query: &'w TableQuery<A, D, F>, db: &'w Database) -> Self {
        Self { query, db, marker: PhantomData }
    }

    /// Calls `f` with the row and item of every row whose id matches. Each
    /// item lives for one call.
    pub fn each(&mut self, f: impl for<'r> FnMut((A::Value<'r>, D::Value<'r>))) {
        // SAFETY: the query was updated against the database, the handle
        // holds its access, and `self` is borrowed uniquely while each item
        // lives, which `f` can't keep.
        unsafe { self.query.walk(self.db, f) };
    }

    /// The row and item of every row whose id matches, in the store's order,
    /// living as long as the database's borrow.
    pub fn iter(&mut self) -> TableQueryIter<'_, 'w, A, D, F>
    where
        Row<A>: ReadOnlyData,
        D: ReadOnlyData,
    {
        // SAFETY: the query was updated against the database, the handle
        // holds its access, and items of a query that only reads may
        // coexist.
        unsafe { self.query.build(self.db).rows(None) }
    }

    /// The row and item of every row whose id matches, in the store's order,
    /// living while `self` is borrowed. Items may be kept while later ones
    /// are produced, so a query that writes a component and also reads it
    /// through `up`, or that writes a whole table or relation, fails to
    /// compile; `each` takes those.
    pub fn iter_mut(&mut self) -> TableQueryIter<'_, '_, A, D, F> {
        const { access::check_items(&TableQuery::<A, D, F>::ACCESS) };
        // SAFETY: the query was updated against the database, the handle
        // holds its access, `self` is borrowed uniquely while the items live,
        // and the check above lets items coexist.
        unsafe { self.query.build(self.db).rows(None) }
    }

    /// The row and item of `id`, living as long as the handle's borrows.
    pub fn get(&self, id: Id) -> Result<(A::Value<'w>, D::Value<'w>), GetError>
    where
        Row<A>: ReadOnlyData,
        D: ReadOnlyData,
    {
        // SAFETY: the query was updated against the database, and the
        // handle holds its access, which only reads.
        unsafe { self.query.get_row(self.db, id) }
    }

    /// The row and item of `id`, living while `self` is borrowed.
    pub fn get_mut(&mut self, id: Id) -> Result<(A::Value<'_>, D::Value<'_>), GetError> {
        // SAFETY: the query was updated against the database, the handle
        // holds its access, and `self` is borrowed uniquely while the item
        // lives.
        unsafe { self.query.get_row(self.db, id) }
    }
}

#[cfg(feature = "parallel")]
mod par {
    use std::ptr::NonNull;

    use rayon::prelude::*;

    use super::{TableQuery, TableQueryHandle};
    use crate::query::{
        access,
        data::{QueryData, RowAccess},
        filter::QueryFilter,
        par::{CHUNK, chunk_rows, finish, fold_inline, fold_pieces},
    };

    impl<A: RowAccess, D: QueryData, F: QueryFilter> TableQueryHandle<'_, A, D, F> {
        /// Calls `f` with the row and item of every row whose id matches, from
        /// several threads of rayon's pool, which takes the store's rows in
        /// chunks. The order of calls is unspecified. Items of different rows
        /// exist at once, so a query whose items can't coexist fails to
        /// compile, as with [`iter_mut`](Self::iter_mut). With
        /// [`Commands`](crate::Commands), each run of consecutive chunks a
        /// thread takes records into its own buffer, and the buffers join the
        /// database's commands in the store's order when the run ends. A store
        /// of at most one chunk, 1,024 rows, can't be split, so it runs on the
        /// calling thread, as [`each`](Self::each) would run it.
        pub fn par_each(&mut self, f: impl for<'r> Fn((A::Value<'r>, D::Value<'r>)) + Sync) {
            self.par_fold(|| (), |(), item| f(item), |()| {});
        }

        /// Folds the row and item of every row whose id matches into states of
        /// type `S`, from several threads of rayon's pool, and hands every
        /// state to `merge` on the calling thread when the run ends, in the
        /// store's order. States are made and merged as in
        /// [`QueryHandle::par_fold`](crate::QueryHandle::par_fold); rows are
        /// split, checked at compile time, and recorded from as in
        /// [`par_each`](Self::par_each). A store of at most one chunk folds
        /// into a single state on the calling thread.
        pub fn par_fold<S: Send>(
            &mut self,
            init: impl Fn() -> S + Sync,
            f: impl for<'r> Fn(&mut S, (A::Value<'r>, D::Value<'r>)) + Sync,
            merge: impl FnMut(S),
        ) {
            const { access::check_parallel(&TableQuery::<A, D, F>::ACCESS, None) };
            let db = self.db;
            // SAFETY: the query was updated against the database, and the
            // handle holds its access for as long as `run` lives.
            let run = unsafe { self.query.build(db) };
            if run.len <= CHUNK {
                // SAFETY: the run holds its access, and `f` keeps no item past
                // its call.
                fold_inline(unsafe { run.rows(None) }, init, f, merge);
                return;
            }
            let chunks = (0..run.len.div_ceil(CHUNK)).into_par_iter();
            let folded = fold_pieces::<D, _, _>(chunks, init, |chunk, buf, state| {
                let rows = chunk_rows(chunk, run.len);
                // SAFETY:
                // - the run holds its access, the check above lets items be
                //   produced on threads at once, and `f` keeps no item past
                //   its call.
                // - each chunk lies within the store and is reached once.
                // - `buf` is this piece's own, reached only through the
                //   iterator's recorders while it lives.
                unsafe { run.range(rows, Some(NonNull::from(buf))) }.for_each(|item| f(state, item));
            });
            // SAFETY: this is the thread holding the run's handle.
            unsafe { finish(db, folded, merge) };
        }
    }
}
