use std::{
    alloc::Layout,
    ops::{Deref, DerefMut, Index, IndexMut},
};

use crate::{
    db::{Tick, component::unassigned},
    id::{Id, IdMap},
    macros::declare_id,
    memory::{Column, RowLayout, TableData},
    utils::KeySlot,
};

declare_id!(TableId, "T");

/// The ticks of one table: of the last row added or removed, and of the
/// last write to each column. Columns are in field order, or one column of
/// whole rows.
#[derive(Clone, Copy)]
pub struct TableTicks<'a>(pub(crate) &'a TableData);

impl TableTicks<'_> {
    /// The tick of the last row added or removed.
    #[inline]
    pub fn rows(&self) -> Tick {
        Tick(self.0.rows_written())
    }

    /// The tick of the last write to column `col`.
    #[inline]
    pub fn column(&self, col: usize) -> Option<Tick> {
        self.0.columns.get(col).map(|c| Tick(c.written()))
    }

    /// The latest tick of the rows and every column.
    #[inline]
    pub fn latest(&self) -> Tick {
        Tick(self.0.latest())
    }
}

/// A static table: the slot holding its id, its path, which is its
/// identity, and what the database registers.
#[derive(Debug)]
pub struct TableKey {
    slot: &'static KeySlot,
    path: &'static str,
    columns: &'static [Layout],
}

impl TableKey {
    /// The key of a table whose rows are stored in columns laid out as
    /// `columns`, none of them zero-sized.
    #[doc(hidden)]
    pub const fn new(slot: &'static KeySlot, path: &'static str, columns: &'static [Layout]) -> Self {
        let mut i = 0;
        while i < columns.len() {
            assert!(
                columns[i].size() != 0,
                "a table's columns hold types with sizes: no field of a column table, and no row of a `#[rows]` table, is zero-sized"
            );
            i += 1;
        }
        Self { slot, path, columns }
    }

    /// The table's id, the same in every database of the process.
    ///
    /// # Panics
    /// Panics if no database has been created yet, or the key was not
    /// submitted as a [`Declared`](crate::Declared).
    #[inline(always)]
    pub fn id(&self) -> TableId {
        match TableId::from_raw(self.slot.load()) {
            Some(id) => id,
            None => unassigned("table", self.path),
        }
    }

    #[inline(always)]
    pub(crate) fn slot(&self) -> &'static KeySlot {
        self.slot
    }

    #[inline(always)]
    pub const fn path(&self) -> &'static str {
        self.path
    }

    /// The layouts of the table's columns: one per field, in order, or one
    /// of whole rows.
    #[inline(always)]
    pub const fn columns(&self) -> &'static [Layout] {
        self.columns
    }
}

/// The row type of a table declared with `schema!`.
///
/// `Ref` and `Mut` view the whole table, with methods finding rows by id.
/// `RowRef` and `RowMut` view one row.
///
/// A table stored in columns has no zero-sized field; a `#[rows]` table
/// stores whole rows, so its fields may be:
///
/// ```compile_fail
/// hex_db::schema! { table Slot { at: u32, marker: () } }
/// fn main() { let _ = hex_db::Database::new(); }
/// ```
///
/// # Safety
/// - `KEY` is submitted as a [`Declared`](crate::Declared). Its columns are
///   the layouts of `Self`'s fields, in order, or the one layout of `Self`.
/// - Every field's type is `Send` and `Sync`.
/// - `view`, `view_mut`, and `columns` access the columns as `KEY` lays
///   them out: column `i` holds field `i`, or column 0 holds whole rows;
///   `row`, `row_mut`, `read`, and `write` read and write through what
///   `columns` returned, the same way.
/// - `row`, `row_mut`, `read`, and `write` reach only the given row.
pub unsafe trait TableRow: Copy + Send + Sync + 'static {
    /// The table, read-only.
    type Ref<'a>;
    /// The table, with writable columns.
    type Mut<'a>;
    /// One row, read-only.
    type RowRef<'a>;
    /// One row, writable.
    type RowMut<'a>;

    /// Where a run reaches the table's values: the first value of each
    /// column, taken once per run.
    #[doc(hidden)]
    type Columns: Copy;

    #[doc(hidden)]
    const KEY: &'static TableKey;

    /// # Safety
    /// `data` and `index` are this table's.
    #[doc(hidden)]
    unsafe fn view<'a>(data: &'a TableData, index: RowIndex<'a>) -> Self::Ref<'a>;

    /// # Safety
    /// `data` and `index` are this table's, and nothing else accesses its
    /// columns while the result lives.
    #[doc(hidden)]
    unsafe fn view_mut<'a>(data: &'a TableData, index: RowIndex<'a>) -> Self::Mut<'a>;

    /// The first value of each of `data`'s columns.
    #[doc(hidden)]
    fn columns(data: &TableData) -> Self::Columns;

    /// # Safety
    /// `columns` came from this table's data, which has had no row added or
    /// removed since and lives for `'a`, and `row` is one of its rows.
    #[doc(hidden)]
    unsafe fn row<'a>(columns: Self::Columns, row: u32) -> Self::RowRef<'a>;

    /// # Safety
    /// As for `row`, and nothing else accesses the row while the result
    /// lives.
    #[doc(hidden)]
    unsafe fn row_mut<'a>(columns: Self::Columns, row: u32) -> Self::RowMut<'a>;

    /// `row` of the table, copied out.
    ///
    /// # Safety
    /// `data` is this table's, and `row` is one of its rows.
    #[doc(hidden)]
    unsafe fn read(data: &TableData, row: u32) -> Self;

    /// Writes `value` to `row` of the table, whose columns may hold nothing
    /// written there yet.
    ///
    /// # Safety
    /// `data` is this table's, and `row` is below its length.
    #[doc(hidden)]
    unsafe fn write(data: &mut TableData, row: u32, value: Self);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct ColRef<'a, T>(pub &'a [T]);

impl<T> Deref for ColRef<'_, T> {
    type Target = [T];

    #[inline(always)]
    fn deref(&self) -> &[T] {
        self.0
    }
}

impl<T> Index<u32> for ColRef<'_, T> {
    type Output = T;

    #[inline(always)]
    fn index(&self, index: u32) -> &T {
        &self.0[index as usize]
    }
}

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct ColMut<'a, T>(pub &'a mut [T]);

impl<T> Deref for ColMut<'_, T> {
    type Target = [T];

    #[inline(always)]
    fn deref(&self) -> &[T] {
        self.0
    }
}

impl<T> DerefMut for ColMut<'_, T> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut [T] {
        self.0
    }
}

impl<T> Index<u32> for ColMut<'_, T> {
    type Output = T;

    #[inline(always)]
    fn index(&self, index: u32) -> &T {
        &self.0[index as usize]
    }
}

impl<T> IndexMut<u32> for ColMut<'_, T> {
    #[inline(always)]
    fn index_mut(&mut self, index: u32) -> &mut T {
        &mut self.0[index as usize]
    }
}

/// The ids of a table's rows and the row of each id.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct RowIndex<'a> {
    ids: &'a [Id],
    index: &'a IdMap<u32>,
}

impl<'a> RowIndex<'a> {
    /// The id of each row.
    #[inline(always)]
    pub fn ids(self) -> &'a [Id] {
        self.ids
    }

    /// The row of `id`, if the table holds one.
    #[inline(always)]
    pub fn find(self, id: Id) -> Option<u32> {
        self.index.get(id)
    }
}

/// The rows of one table, at most one per id.
pub(crate) struct TableRows {
    data: TableData,
    index: IdMap<u32>,
}

impl TableRows {
    /// No rows, stored in columns laid out as `columns`, none of them
    /// zero-sized.
    pub(crate) fn new(columns: &[Layout]) -> Self {
        let columns: Box<[Column]> =
            columns.iter().map(|&layout| Column::new(RowLayout::new(layout).expect("columns have sizes"))).collect();
        Self { data: TableData::new(columns), index: IdMap::default() }
    }

    #[inline(always)]
    pub(crate) fn index(&self) -> RowIndex<'_> {
        RowIndex { ids: self.data.ids(), index: &self.index }
    }

    /// The table as `T`.
    ///
    /// # Safety
    /// These are `T`'s rows.
    #[inline(always)]
    pub(crate) unsafe fn view<T: TableRow>(&self) -> T::Ref<'_> {
        // SAFETY: forwarded from the caller.
        unsafe { T::view(&self.data, self.index()) }
    }

    /// The table as `T`, with writable columns.
    ///
    /// # Safety
    /// These are `T`'s rows, and nothing else accesses their columns while
    /// the result lives.
    #[inline(always)]
    pub(crate) unsafe fn view_mut<T: TableRow>(&self) -> T::Mut<'_> {
        // SAFETY: forwarded from the caller.
        unsafe { T::view_mut(&self.data, self.index()) }
    }

    /// The rows' storage, for their ticks.
    #[inline(always)]
    pub(crate) fn data(&self) -> &TableData {
        &self.data
    }

    /// Writes `value` to `id`'s row, adding one when the table holds none for
    /// `id`.
    ///
    /// # Safety
    /// These are `T`'s rows.
    #[inline(always)]
    pub(crate) unsafe fn put<T: TableRow>(&mut self, id: Id, value: T, tick: u64) {
        let row = match self.index.get(id) {
            Some(row) => row,
            None => {
                self.data.reserve(1);
                // SAFETY: one row is reserved, and `T::write` writes every
                // column below.
                let row = unsafe { self.data.push_row(id, tick) };
                self.index.insert(id, row);
                row
            }
        };
        self.data.stamp_all(tick);
        // SAFETY: these are `T`'s rows, and `row` is below the length.
        unsafe { T::write(&mut self.data, row, value) };
    }

    /// `id`'s row, copied out.
    ///
    /// # Safety
    /// These are `T`'s rows.
    #[inline(always)]
    pub(crate) unsafe fn get<T: TableRow>(&self, id: Id) -> Option<T> {
        let row = self.index.get(id)?;
        // SAFETY: these are `T`'s rows, and `row` is one of them.
        Some(unsafe { T::read(&self.data, row) })
    }

    /// Removes `id`'s row, moving the last row into its place. Returns
    /// whether the table held a row for `id`.
    pub(crate) fn evict(&mut self, id: Id, tick: u64) -> bool {
        let Some(row) = self.index.get(id) else {
            return false;
        };
        if let Some(moved) = self.data.swap_remove_row(row, tick) {
            self.index.insert(moved, row);
        }
        self.index.remove(id.index);
        true
    }
}
