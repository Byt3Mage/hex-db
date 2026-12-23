//! Parallel runs of queries, on rayon's thread pool.
//!
//! A run visits the matched archetypes in the order runs visit them, cuts
//! the rows of each into chunks of [`CHUNK`] rows, and lets rayon split the
//! chunks between its threads. Each chunk is a plain loop over its rows, so
//! a run's per-row work compiles as it does in a sequential run. Every fetch is built
//! on the calling thread before any row is reached. A query that cascades
//! runs one depth at a time: the rows of a depth all finish before the next
//! depth starts. The whole run happens inside the pool, so its depths start
//! from a worker thread instead of each waking the pool from outside.

use std::ops::Range;

use rayon::prelude::*;

use crate::{
    commands::CommandBuffer,
    db::Database,
    query::{Query, QueryHandle, access, data::QueryData, filter::QueryFilter, iter::QueryIter},
};

use part::Part;

/// The rows of a chunk, the smallest piece of a run one thread takes.
pub(crate) const CHUNK: usize = 1024;

/// The rows of chunk `chunk` of `len` rows.
#[inline(always)]
pub(crate) fn chunk_rows(chunk: usize, len: usize) -> Range<usize> {
    let start = chunk * CHUNK;
    start..(start + CHUNK).min(len)
}

/// Folds every piece of a parallel run of a query fetching `D`, on rayon's
/// pool. Each run of consecutive pieces a thread takes starts from its own
/// empty command buffer and its own state made by `init`, and `piece` folds
/// each of its pieces into them. Returns the buffers and states in the order
/// of `pieces`. When `D` doesn't record and `S` is zero-sized, neither holds
/// anything, so nothing is collected and one new pair stands for them all.
pub(crate) fn fold_pieces<D: QueryData, P, S: Send>(
    pieces: impl ParallelIterator<Item = P>,
    init: impl Fn() -> S + Sync,
    piece: impl Fn(P, &mut CommandBuffer, &mut S) + Sync,
) -> Vec<(CommandBuffer, S)> {
    let start = || (CommandBuffer::default(), init());
    if D::RECORDS || (size_of::<S>() > 0) {
        pieces
            .fold(start, |(mut buf, mut state), p| {
                piece(p, &mut buf, &mut state);
                (buf, state)
            })
            .collect()
    } else {
        pieces.for_each(|p| {
            let (mut buf, mut state) = start();
            piece(p, &mut buf, &mut state);
        });
        vec![start()]
    }
}

/// Folds `items` into one state on the calling thread and merges it, for a
/// run too small to split.
#[inline(always)]
pub(crate) fn fold_inline<T, S>(
    items: impl Iterator<Item = T>,
    init: impl Fn() -> S,
    f: impl Fn(&mut S, T),
    mut merge: impl FnMut(S),
) {
    let mut state = init();
    items.for_each(|item| f(&mut state, item));
    merge(state);
}

/// Ends a parallel run: moves every buffer's commands to the end of the
/// database's, then merges every state, both in order. The commands go first,
/// so a panic in `merge` loses none.
///
/// # Safety
/// The caller is on the thread holding the run's handle.
pub(crate) unsafe fn finish<S>(db: &Database, mut folded: Vec<(CommandBuffer, S)>, mut merge: impl FnMut(S)) {
    for (buf, _) in &mut folded {
        // SAFETY: forwarded from the caller.
        unsafe { db.commands.append(buf) };
    }
    for (_, state) in folded {
        merge(state);
    }
}

mod part {
    use std::ptr::NonNull;

    use crate::{commands::CommandBuffer, query::data::QueryData};

    /// A matched archetype with rows: the fetch built for it by one run of a
    /// query fetching `D`, and its rows. The fetch is reached only through
    /// [`fetch_for`](Self::fetch_for), which points its recorders at the
    /// buffer of the piece of the run reaching it.
    pub(super) struct Part<D: QueryData> {
        fetch: D::Fetch,
        len: usize,
    }

    impl<D: QueryData> Clone for Part<D> {
        #[inline(always)]
        fn clone(&self) -> Self {
            *self
        }
    }

    impl<D: QueryData> Copy for Part<D> {}

    // SAFETY: a part's rows are split between threads, each producing items
    // only of its own rows and recording into its own buffer. The run that
    // builds parts holds the query's access for the whole run, and the access
    // checks guarantee that items of different rows may be produced and used
    // on different threads at once.
    unsafe impl<D: QueryData> Send for Part<D> {}
    // SAFETY: as for `Send`; a shared part is only read for its fetch and rows.
    unsafe impl<D: QueryData> Sync for Part<D> {}

    impl<D: QueryData> Part<D> {
        #[inline(always)]
        pub(super) fn new(fetch: D::Fetch, len: usize) -> Self {
            Self { fetch, len }
        }

        #[inline(always)]
        pub(super) fn len(&self) -> usize {
            self.len
        }

        /// The fetch, with its recorders recording into `buf`.
        #[inline(always)]
        pub(super) fn fetch_for(&self, buf: &mut CommandBuffer) -> D::Fetch {
            D::record_into(self.fetch, NonNull::from(buf))
        }
    }
}

/// The parts of a run, and where each group that may run together ends.
struct Parts<D: QueryData> {
    parts: Vec<Part<D>>,
    /// The end of each group of parts that may run together, in order.
    groups: Vec<usize>,
}

impl<D: QueryData> Parts<D> {
    /// Each group of parts that may run together, in order.
    fn groups(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        let mut start = 0;
        self.groups.iter().map(move |&end| {
            let range = start..end;
            start = end;
            range
        })
    }
}

/// Calls `f` with `state` and the item of every row of chunk `chunk` of
/// `part`, recording into `buf`.
///
/// # Safety
/// The run that built `part` holds the access `D` reports for `'w`, items of
/// different rows may be produced on different threads at once, each chunk
/// is reached once, and `f` keeps no item past its call.
#[inline(always)]
unsafe fn walk_chunk<'w, D: QueryData, S>(
    part: &Part<D>,
    chunk: usize,
    buf: &mut CommandBuffer,
    state: &mut S,
    f: &impl Fn(&mut S, D::Value<'w>),
) {
    let mut fetch = part.fetch_for(buf);
    let len = part.len();
    for row in chunk_rows(chunk, len) {
        // SAFETY:
        // - `row` is a row of the archetype the fetch was built for, which is
        //   unchanged during the run.
        // - the run holds `D`'s access, and items of different rows may be
        //   produced at once.
        // - the recorders record into `buf`, which outlives every item.
        if let Some(value) = unsafe { D::fetch_row(&mut fetch, row) } {
            f(state, value);
        }
    }
}

impl<D: QueryData, F: QueryFilter> Query<D, F> {
    /// The parts of a run against `db`, which this query was updated
    /// against: one per matched archetype with rows, grouped by depth when
    /// the query cascades.
    ///
    /// # Safety
    /// The caller holds the access `D` reports while the fetches are used.
    unsafe fn parts(&self, db: &Database) -> Parts<D> {
        let mut parts = Parts { parts: vec![], groups: vec![] };
        let push = |parts: &mut Vec<Part<D>>, id, state| {
            let archetype = &db.archetypes[id];
            let len = archetype.num_rows() as usize;
            if len > 0 {
                // SAFETY: `state` was resolved for this archetype.
                let fetch = unsafe { D::fetch(state, db, archetype) };
                parts.push(Part::new(fetch, len));
            }
        };

        if F::ORDERED {
            let mut depth = None;
            for &(key, slot) in &self.order {
                if depth.is_some_and(|d| d != key) {
                    parts.groups.push(parts.parts.len());
                }
                depth = Some(key);
                let (id, state) = self.matched[slot as usize];
                push(&mut parts.parts, id, state);
            }
        } else {
            for &(id, state) in &self.matched {
                push(&mut parts.parts, id, state);
            }
        }
        parts.groups.push(parts.parts.len());
        parts
    }

    /// Folds the item of every matched row with `f`, from several threads.
    /// Each run of consecutive chunks a thread takes folds into its own state
    /// made by `init` and records into its own buffer; returns the buffers and
    /// states in the order a sequential run reaches the rows.
    ///
    /// # Safety
    /// The query was updated against `db`, the caller holds the access `D`
    /// reports for `'w`, items of different rows may be produced on different
    /// threads at once, and `f` keeps no item past its call.
    unsafe fn fold_par<'w, S: Send>(
        &self,
        db: &'w Database,
        init: &(impl Fn() -> S + Sync),
        f: &(impl Fn(&mut S, D::Value<'w>) + Sync),
    ) -> Vec<(CommandBuffer, S)> {
        // SAFETY: forwarded from the caller.
        let parts = unsafe { self.parts(db) };
        let mut folded = vec![];
        rayon::scope(|_| {
            for group in parts.groups() {
                let pieces = parts.parts[group]
                    .par_iter()
                    .flat_map(|part| (0..part.len().div_ceil(CHUNK)).into_par_iter().map(move |chunk| (part, chunk)));
                folded.extend(fold_pieces::<D, _, _>(pieces, init, |(part, chunk), buf, state| {
                    // SAFETY: each chunk is reached once, and the rest is
                    // forwarded from the caller.
                    unsafe { walk_chunk(part, chunk, buf, state, f) };
                }));
            }
        });
        folded
    }
}

impl<D: QueryData, F: QueryFilter> QueryHandle<'_, D, F> {
    /// Calls `f` with the item of every matched row, from several threads
    /// of rayon's pool. Rows are split by archetype, and large archetypes
    /// by chunks of rows; the order of calls is unspecified. A query that
    /// cascades runs one depth at a time, so its rows may read their
    /// parents through `up` even where they write what they read.
    ///
    /// Items of different rows exist at once on different threads, so a
    /// query that writes a whole table or relation, or that writes a
    /// component it also reads through `up` other than through the relation
    /// it cascades in, fails to compile.
    ///
    /// With [`Commands`](crate::Commands), each run of consecutive chunks a
    /// thread takes records into its own buffer, and the buffers join the
    /// database's commands in the order a sequential run reaches the rows
    /// when the run ends. Ids reserved during the run come from a shared
    /// counter, so which id each new record gets depends on timing.
    ///
    /// A run of at most one chunk, 1,024 rows, can't be split, so it runs on
    /// the calling thread, as [`each`](Self::each) would run it.
    ///
    /// ```
    /// # use hex_db::{Cascade, Database, Query, Up, schema};
    /// # schema! { pub component Local: f32; pub component World: f32; pub relation ChildOf { hierarchy } }
    /// # let mut db = Database::new();
    /// let mut pass =
    ///     Query::<(&Local, &mut World, Option<Up<ChildOf, &World>>), Cascade<ChildOf>>::new(&db);
    /// pass.run(&mut db).unwrap().par_each(|(local, world, parent)| {
    ///     *world = parent.map_or(*local, |p| *p + *local);
    /// });
    /// ```
    ///
    /// ```compile_fail
    /// # use hex_db::{Database, Query, Up, schema};
    /// # schema! { pub component World: f32; pub relation ChildOf { hierarchy } }
    /// # let mut db = Database::new();
    /// let mut q = Query::<(&mut World, Option<Up<ChildOf, &World>>)>::new(&db);
    /// q.run(&mut db).unwrap().par_each(|_| {});
    /// ```
    ///
    /// ```compile_fail
    /// # use hex_db::{Cascade, Database, Query, Up, schema};
    /// # schema! { pub component World: f32; pub relation ChildOf { hierarchy } pub relation Follows { targets: one, cycles: forbidden } }
    /// # let mut db = Database::new();
    /// let mut q = Query::<(&mut World, Option<Up<Follows, &World>>), Cascade<ChildOf>>::new(&db);
    /// q.run(&mut db).unwrap().par_each(|_| {});
    /// ```
    ///
    /// ```compile_fail
    /// # use hex_db::{Database, Query, Table, schema};
    /// # schema! { pub component Pos: f32; pub table Score { points: u32 } }
    /// # let mut db = Database::new();
    /// let mut q = Query::<(&Pos, Table<&mut Score>)>::new(&db);
    /// q.run(&mut db).unwrap().par_each(|_| {});
    /// ```
    pub fn par_each(&mut self, f: impl for<'r> Fn(D::Value<'r>) + Sync) {
        self.par_fold(|| (), |(), item| f(item), |()| {});
    }

    /// Folds the item of every matched row into states of type `S`, from
    /// several threads of rayon's pool, and hands every state to `merge` on
    /// the calling thread when the run ends. For output a parallel run can't
    /// write in place: results pushed to a list, counts, or the largest value.
    ///
    /// Each run of consecutive chunks a thread takes makes a state with
    /// `init` and folds its rows into it with `f`, in order. `merge` gets the
    /// states in the order a sequential run reaches their rows, so lists
    /// appended in `merge` hold what [`each`](Self::each) would have pushed,
    /// in the same order. How many states there are, and which rows each
    /// covers, depends on timing, and a state may cover no row; so a fold
    /// whose result depends on the grouping, as a sum of floats does, may
    /// vary between runs. States of a zero-sized type hold nothing, so one
    /// merged state may stand for several.
    ///
    /// Rows are split, checked at compile time, and recorded from as in
    /// [`par_each`](Self::par_each). A run of at most one chunk folds into a
    /// single state on the calling thread.
    ///
    /// ```
    /// # use hex_db::{Database, Id, Query, schema};
    /// # schema! { pub component Health: f32; }
    /// # let mut db = Database::new();
    /// # let hurt = db.insert::<Health>(5.0).unwrap();
    /// # let _ = db.insert::<Health>(90.0).unwrap();
    /// let mut low: Vec<Id> = vec![];
    /// let mut q = Query::<(Id, &Health)>::new(&db);
    /// q.run(&mut db).unwrap().par_fold(
    ///     Vec::new,
    ///     |found, (id, health)| {
    ///         if *health < 10.0 {
    ///             found.push(id);
    ///         }
    ///     },
    ///     |mut found| low.append(&mut found),
    /// );
    /// assert_eq!(low, [hurt]);
    /// ```
    ///
    /// ```compile_fail
    /// # use hex_db::{Database, Query, Table, schema};
    /// # schema! { pub component Pos: f32; pub table Score { points: u32 } }
    /// # let mut db = Database::new();
    /// let mut q = Query::<(&Pos, Table<&mut Score>)>::new(&db);
    /// q.run(&mut db).unwrap().par_fold(|| (), |(), _| {}, |()| {});
    /// ```
    pub fn par_fold<S: Send>(
        &mut self,
        init: impl Fn() -> S + Sync,
        f: impl for<'r> Fn(&mut S, D::Value<'r>) + Sync,
        merge: impl FnMut(S),
    ) {
        const { access::check_parallel(&D::ACCESS, F::CASCADE) };
        // SAFETY: the query was updated against the database, the handle
        // holds `D`'s access, `self` is borrowed uniquely while each item
        // lives, and `f` keeps no item past its call.
        let rows = unsafe { QueryIter::new(self.query, self.db) };
        if rows.size_hint().1.is_some_and(|n| n <= CHUNK) {
            fold_inline(rows, init, f, merge);
            return;
        }
        // SAFETY: the query was updated against the database, the handle
        // holds `D`'s access, `self` is borrowed uniquely during the run, the
        // check above lets items be produced on threads at once, and `f` keeps
        // no item past its call.
        let folded = unsafe { self.query.fold_par(self.db, &init, &f) };
        // SAFETY: this is the thread holding the run's handle.
        unsafe { finish(self.db, folded, merge) };
    }
}
