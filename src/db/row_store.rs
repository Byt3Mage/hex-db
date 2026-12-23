use std::ptr::NonNull;

use crate::{
    db::{Database, TableRow, TableRows},
    id::Id,
    query::{access::Target, filter::QueryFilter},
};

/// Rows kept by id outside archetypes, at most one per id, which queries
/// join by id: `Row<&S>` per archetype row, and `TableQuery` walking the
/// rows themselves.
///
/// # Safety
/// - `TARGET` names everything `get` and `get_mut` reach, per row.
/// - `Filter` accepts the archetype of every id the store holds a row for.
/// - `store` returns a handle valid while the database is structurally
///   unchanged.
/// - `find` returns only slots of rows the store holds, the slot of `id`'s
///   row; `len` is the store's row count, and `at` gives each row's id and
///   slot, a different slot for each row.
/// - `get` and `get_mut` reach only the row at `slot`.
pub unsafe trait RowStore: 'static {
    /// One row, read-only.
    type Row<'a>;
    /// One row, writable.
    type RowMut<'a>;

    #[doc(hidden)]
    type Store: Copy;
    #[doc(hidden)]
    type Slot: Copy;

    /// The archetypes `Row<&Self>` matches.
    #[doc(hidden)]
    type Filter: QueryFilter;

    /// What a term reading or writing rows of this store accesses.
    #[doc(hidden)]
    const TARGET: Target;

    /// Whether the rows are only read: `Row<&mut Self>` and
    /// `TableQuery<&mut Self>` fail to compile.
    #[doc(hidden)]
    const READ_ONLY: bool = false;

    #[doc(hidden)]
    fn store(db: &Database) -> Self::Store;

    /// The latest tick of the store's rows and values.
    #[doc(hidden)]
    fn written(db: &Database) -> u64;

    /// Records a write to the store's values at the database's tick.
    #[doc(hidden)]
    fn stamp(db: &Database);

    /// # Safety
    /// `store` is valid.
    #[doc(hidden)]
    unsafe fn find(store: Self::Store, id: Id) -> Option<Self::Slot>;

    /// # Safety
    /// `store` is valid for `'a`, and `slot` is one of its rows.
    #[doc(hidden)]
    unsafe fn get<'a>(store: Self::Store, slot: Self::Slot) -> Self::Row<'a>;

    /// # Safety
    /// `store` is valid for `'a`, `slot` is one of its rows, and nothing
    /// else accesses the row while the result lives.
    #[doc(hidden)]
    unsafe fn get_mut<'a>(store: Self::Store, slot: Self::Slot) -> Self::RowMut<'a>;

    /// How many rows the store holds. They are numbered from 0.
    ///
    /// # Safety
    /// `store` is valid.
    #[doc(hidden)]
    unsafe fn len(store: Self::Store) -> usize;

    /// The id and slot of row `index`.
    ///
    /// # Safety
    /// `store` is valid, and `index` is less than its `len`.
    #[doc(hidden)]
    unsafe fn at(store: Self::Store, index: usize) -> (Id, Self::Slot);
}

/// A declared table, held by one query run: the table, for finding rows by
/// id, and where its ids and its columns' values start, with its row count,
/// all taken once when the run begins. They stay valid while the database
/// is structurally unchanged, as a store must, since only adding and
/// removing rows moves or resizes them.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct TableStore<T: TableRow> {
    rows: NonNull<TableRows>,
    /// The first id; row `i`'s id is `i` places on.
    ids: NonNull<Id>,
    len: usize,
    columns: T::Columns,
}

// SAFETY: a table's rows are found through its index, reached only by
// `TableRow::row` and `TableRow::row_mut` at one row, and walked in order.
// Every archetype is accepted.
unsafe impl<T: TableRow> RowStore for T {
    type Row<'a> = T::RowRef<'a>;
    type RowMut<'a> = T::RowMut<'a>;
    type Store = TableStore<T>;
    type Slot = u32;
    type Filter = ();

    const TARGET: Target = Target::TableRows(T::KEY);

    #[inline(always)]
    fn store(db: &Database) -> TableStore<T> {
        let rows = &db.tables[T::KEY.id()];
        let ids = rows.index().ids();
        TableStore {
            rows: NonNull::from(rows),
            ids: NonNull::from(ids).cast(),
            len: ids.len(),
            columns: T::columns(rows.data()),
        }
    }

    #[inline(always)]
    fn written(db: &Database) -> u64 {
        db.tables[T::KEY.id()].data().latest()
    }

    #[inline(always)]
    fn stamp(db: &Database) {
        db.tables[T::KEY.id()].data().stamp_all(db.tick);
    }

    #[inline(always)]
    unsafe fn find(store: TableStore<T>, id: Id) -> Option<u32> {
        // SAFETY: the caller guarantees the store is valid.
        unsafe { store.rows.as_ref() }.index().find(id)
    }

    #[inline(always)]
    unsafe fn get<'a>(store: TableStore<T>, slot: u32) -> T::RowRef<'a> {
        // SAFETY: the columns are this table's, taken when the store was,
        // valid for `'a`, and `slot` is a row.
        unsafe { T::row(store.columns, slot) }
    }

    #[inline(always)]
    unsafe fn get_mut<'a>(store: TableStore<T>, slot: u32) -> T::RowMut<'a> {
        // SAFETY: as in `get`, and the caller guarantees exclusive access to
        // the row.
        unsafe { T::row_mut(store.columns, slot) }
    }

    #[inline(always)]
    unsafe fn len(store: TableStore<T>) -> usize {
        store.len
    }

    #[inline(always)]
    unsafe fn at(store: TableStore<T>, index: usize) -> (Id, u32) {
        // SAFETY: the store is valid, and the caller guarantees `index` is
        // a row, below `len`; a table's rows are numbered as its ids are
        // listed.
        (unsafe { store.ids.add(index).read() }, index as u32)
    }
}
