use crate::{
    db::Database,
    query::{
        DatabaseMismatch, Query, QueryHandle,
        access::{self, Term},
        data::{QueryData, RowAccess},
        filter::QueryFilter,
        table::{TableQuery, TableQueryHandle},
    },
};

/// A borrowed query that can run together with others: a `&mut Query` or a
/// `&mut TableQuery`.
///
/// Handles are lent only by [`QuerySet::run`], which borrows the database
/// uniquely and checks every query's access together; lending one through a
/// shared borrow takes `unsafe`:
///
/// ```compile_fail
/// # use hex_db::{Database, Query, QueryParam, schema};
/// # schema! { pub component Pos: u64; }
/// # let db = Database::new();
/// let mut q = Query::<&mut Pos>::new(&db);
/// let mut q = &mut q;
/// QueryParam::update(&mut q, &db).unwrap();
/// let _ = QueryParam::handle(q, &db);
/// ```
///
/// # Safety
/// `TERM` reports everything a handle reads and writes, and what the query's
/// data and filter match.
pub unsafe trait QueryParam<'w> {
    /// The query lent for one run.
    type Handle;

    /// What the query accesses and matches.
    #[doc(hidden)]
    const TERM: Term;

    /// Checks every archetype created since the last update.
    #[doc(hidden)]
    fn update(&mut self, db: &Database) -> Result<(), DatabaseMismatch>;

    /// The query lent for one run against `db`.
    ///
    /// # Safety
    /// - The query was updated against `db` since the database last changed.
    /// - The caller holds the access `TERM` reports for `'w`: nothing else
    ///   reaches what it writes, or writes what it reads, while the handle
    ///   lives.
    #[doc(hidden)]
    unsafe fn handle(self, db: &'w Database) -> Self::Handle;
}

// SAFETY: a handle runs the query, which accesses what `D` reports and
// matches what `D` and `F` match.
unsafe impl<'w, D: QueryData, F: QueryFilter> QueryParam<'w> for &'w mut Query<D, F> {
    type Handle = QueryHandle<'w, D, F>;

    const TERM: Term = Term { access: D::ACCESS, data: D::MATCH, filter: F::MATCH };

    #[inline(always)]
    fn update(&mut self, db: &Database) -> Result<(), DatabaseMismatch> {
        Query::update(self, db)
    }

    #[inline(always)]
    unsafe fn handle(self, db: &'w Database) -> QueryHandle<'w, D, F> {
        // SAFETY: forwarded from the caller.
        unsafe { QueryHandle::new(self, db) }
    }
}

// SAFETY: a handle runs the query, which accesses what `A` and `D` report
// and matches what `D` and `F` match.
unsafe impl<'w, A: RowAccess, D: QueryData, F: QueryFilter> QueryParam<'w> for &'w mut TableQuery<A, D, F> {
    type Handle = TableQueryHandle<'w, A, D, F>;

    const TERM: Term = Term { access: TableQuery::<A, D, F>::ACCESS, data: D::MATCH, filter: F::MATCH };

    #[inline(always)]
    fn update(&mut self, db: &Database) -> Result<(), DatabaseMismatch> {
        TableQuery::update(self, db)
    }

    #[inline(always)]
    unsafe fn handle(self, db: &'w Database) -> TableQueryHandle<'w, A, D, F> {
        // SAFETY: forwarded from the caller.
        unsafe { TableQueryHandle::new(self, db) }
    }
}

/// Two to eight borrowed queries run together, as in
/// `(&mut a, &mut b).run(&mut db)`. Their accesses are checked together at
/// compile time: a target one query writes may not be accessed by another,
/// unless both reach it one row at a time, as a component or a table's rows
/// joined by id, and their matches cannot hold for the same archetype, such
/// as one query requiring a component the other excludes.
pub trait QuerySet<'w> {
    /// One handle per query, in order.
    type Handles;

    /// One handle per query, each living while the queries and `db` are
    /// borrowed. Every query first checks the archetypes created since its
    /// last run.
    fn run(self, db: &'w mut Database) -> Result<Self::Handles, DatabaseMismatch>;
}

macro_rules! impl_query_set {
    ($($Q:ident),+) => {
        impl<'w, $($Q: QueryParam<'w>),+> QuerySet<'w> for ($($Q,)+) {
            type Handles = ($($Q::Handle,)+);

            #[inline]
            fn run(self, db: &'w mut Database) -> Result<Self::Handles, DatabaseMismatch> {
                const { access::check_combined(&[$($Q::TERM),+]) };
                let db: &'w Database = db;
                #[allow(non_snake_case)]
                let ($(mut $Q,)+) = self;
                $($Q.update(db)?;)+
                // SAFETY: every query was just updated against `db`, which is
                // borrowed uniquely for `'w`, and the check above guarantees
                // that no query writes what another reaches.
                Ok(unsafe { ($($Q.handle(db),)+) })
            }
        }
    };
}

impl_query_set!(Q0, Q1);
impl_query_set!(Q0, Q1, Q2);
impl_query_set!(Q0, Q1, Q2, Q3);
impl_query_set!(Q0, Q1, Q2, Q3, Q4);
impl_query_set!(Q0, Q1, Q2, Q3, Q4, Q5);
impl_query_set!(Q0, Q1, Q2, Q3, Q4, Q5, Q6);
impl_query_set!(Q0, Q1, Q2, Q3, Q4, Q5, Q6, Q7);
