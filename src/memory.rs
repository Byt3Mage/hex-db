use std::{
    alloc::{Layout, alloc, dealloc, handle_alloc_error, realloc},
    ptr::NonNull,
    sync::atomic::{AtomicU64, Ordering},
};

use crate::Id;

/// The layout would exceed `isize::MAX` bytes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, thiserror::Error)]
#[error("layout size overflows isize")]
pub struct LayoutOverflow;

/// One element's layout, padded to its alignment so that `size * n`
/// addresses row `n`.
///
/// Held once by the structure that owns a block rather than per buffer,
/// so a block is one pointer.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[repr(transparent)]
pub struct RowLayout(Layout);

impl RowLayout {
    /// The row layout of `layout`, padded to its alignment, or `None` when
    /// `layout` is zero-sized.
    #[inline]
    pub const fn new(layout: Layout) -> Option<Self> {
        match layout.size() {
            0 => None,
            _ => Some(Self(layout.pad_to_align())),
        }
    }

    #[inline(always)]
    pub const fn size(&self) -> usize {
        self.0.size()
    }

    #[inline(always)]
    pub const fn align(&self) -> usize {
        self.0.align()
    }

    /// Layout of `n` contiguous rows.
    #[inline]
    pub const fn array(&self, n: u32) -> Result<Layout, LayoutOverflow> {
        match self.size().checked_mul(n as usize) {
            Some(size) => match Layout::from_size_align(size, self.align()) {
                Ok(layout) => Ok(layout),
                Err(_) => Err(LayoutOverflow),
            },
            None => Err(LayoutOverflow),
        }
    }

    #[inline(always)]
    pub(crate) fn dangling_ptr(&self) -> NonNull<u8> {
        self.0.dangling_ptr()
    }

    #[inline(always)]
    pub(crate) fn new_block(&self) -> RawBlock {
        RawBlock { ptr: self.0.dangling_ptr() }
    }
}

/// Untyped storage for rows of one `RowLayout`. Capacity is tracked by
/// the owner. At capacity zero nothing is allocated, and the pointer is
/// dangling and aligned for the layout.
///
/// Elements are `Copy`, so rows are plain bytes. A row may be overwritten
/// or abandoned without any cleanup, and relocation is a byte copy.
#[repr(transparent)]
pub(crate) struct RawBlock {
    ptr: NonNull<u8>,
}

impl RawBlock {
    #[inline(always)]
    pub(crate) fn ptr(&self) -> NonNull<u8> {
        self.ptr
    }

    /// Grow to hold exactly `new_cap` rows.
    ///
    /// # Safety
    /// - `old_cap` is this block's current capacity under `rl`.
    /// - `new_cap > old_cap`.
    pub(crate) unsafe fn grow(&mut self, rl: RowLayout, old_cap: u32, new_cap: u32) {
        debug_assert!(new_cap > old_cap);

        let layout = rl.array(new_cap).expect("capacity overflow");

        // SAFETY: `layout` has non-zero size, since `new_cap > 0` and rows
        // are never zero-sized. On the realloc path `self.ptr` came from
        // `rl.array(old_cap)` per the caller's obligation.
        let ptr = unsafe {
            match old_cap {
                0 => alloc(layout),
                old => realloc(self.ptr.as_ptr(), rl.array(old).expect("capacity overflow"), layout.size()),
            }
        };

        self.ptr = NonNull::new(ptr).unwrap_or_else(|| handle_alloc_error(layout));
    }

    /// Release the allocation.
    ///
    /// # Safety
    /// `cap` is this block's current capacity under `rl`.
    pub(crate) unsafe fn dealloc(&mut self, rl: RowLayout, cap: u32) {
        if cap == 0 {
            return;
        }
        // SAFETY: `self.ptr` came from `rl.array(cap)`
        unsafe { dealloc(self.ptr.as_ptr(), rl.array(cap).expect("capacity overflow")) };
        self.ptr = rl.dangling_ptr();
    }

    /// The address of row `i`.
    ///
    /// # Safety
    /// `i <= cap`, and `stride` is the size of this block's row layout.
    #[inline(always)]
    pub(crate) unsafe fn row(&self, stride: usize, i: u32) -> NonNull<u8> {
        // SAFETY: the offset stays within or one past the allocation.
        unsafe { self.ptr.add((i as usize) * stride) }
    }

    /// Copy `count` rows within this block. Ranges may overlap.
    ///
    /// # Safety
    /// Both ranges are within capacity, and `stride` is the size of this
    /// block's row layout.
    #[inline]
    pub(crate) unsafe fn shift(&mut self, stride: usize, src: u32, dst: u32, count: u32) {
        // SAFETY: both ranges are within capacity, so both row addresses and
        // the `count` rows from each stay in the allocation; `copy_to` allows
        // them to overlap.
        unsafe {
            let src = self.row(stride, src);
            let dst = self.row(stride, dst);
            src.copy_to(dst, (count as usize) * stride);
        }
    }

    /// Copy `count` rows into another block.
    ///
    /// # Safety
    /// Both blocks have row size `stride`; both ranges are within their
    /// capacities; the blocks are distinct allocations.
    #[inline]
    pub(crate) unsafe fn copy_rows(&self, stride: usize, src: u32, dest: &RawBlock, dst: u32, count: u32) {
        // SAFETY: both ranges are within their blocks' capacities, and the
        // blocks are distinct allocations, so the ranges don't overlap.
        unsafe {
            let src = self.row(stride, src);
            let dst = dest.row(stride, dst);
            src.copy_to_nonoverlapping(dst, (count as usize) * stride);
        }
    }

    /// Overwrite row `at` with row `last`, mirroring `Vec::swap_remove`
    /// for an owner whose length is tracked elsewhere. The owner's length
    /// becomes `last`.
    ///
    /// # Safety
    /// `at <= last`, both are within capacity, and `stride` is the size of
    /// this block's row layout.
    #[inline]
    pub(crate) unsafe fn swap_remove(&mut self, stride: usize, at: u32, last: u32) {
        // SAFETY: rows `at` and `last` are within capacity, and `stride` is
        // the row size.
        unsafe { self.shift(stride, last, at, 1) };
    }
}

pub(crate) struct Column {
    pub(crate) data: RawBlock,
    pub(crate) layout: RowLayout,
    /// The tick of the last write to any value of the column.
    written: AtomicU64,
}

// SAFETY: a column uniquely owns its allocation, and holds values of one
// type that is `Send` and `Sync`: a component's data (`Component::Data`), a
// relation's edge (`Edge<Relation::Payload>`), a table's row (`TableRow`), or
// one of its fields (each `Send` and `Sync` by `TableRow`'s contract).
unsafe impl Send for Column {}
// SAFETY: as above. Through `&Column` the values are reached only through
// the pointer, under the access a query run holds, and `written` is atomic.
unsafe impl Sync for Column {}

impl Column {
    pub(crate) fn new(layout: RowLayout) -> Self {
        Self { data: layout.new_block(), layout, written: AtomicU64::new(0) }
    }

    /// Records a write to the column at `tick`.
    #[inline(always)]
    pub(crate) fn stamp(&self, tick: u64) {
        self.written.store(tick, Ordering::Relaxed);
    }

    /// The tick of the last write to the column.
    #[inline(always)]
    pub(crate) fn written(&self) -> u64 {
        self.written.load(Ordering::Relaxed)
    }

    /// The value slot at `row`.
    ///
    /// # Safety
    /// `row` is within capacity.
    #[inline(always)]
    pub(crate) unsafe fn row(&self, row: u32) -> NonNull<u8> {
        // SAFETY: `row` is within capacity, and the stride is the column's
        // row size.
        unsafe { self.data.row(self.layout.size(), row) }
    }

    /// Release the allocation.
    ///
    /// # Safety
    /// `cap` is the column's current capacity.
    #[inline(always)]
    unsafe fn dealloc(&mut self, cap: u32) {
        // SAFETY: `cap` is the column's capacity under its own layout.
        unsafe { self.data.dealloc(self.layout, cap) };
    }

    /// Grow to hold exactly `new_cap` rows.
    ///
    /// # Safety
    /// `old_cap` is the column's current capacity, and `new_cap > old_cap`.
    #[inline(always)]
    pub(crate) unsafe fn grow(&mut self, old_cap: u32, new_cap: u32) {
        // SAFETY: forwarded from the caller, under the column's own layout.
        unsafe { self.data.grow(self.layout, old_cap, new_cap) };
    }
}

/// The row layout of one id.
const ID_ROW: RowLayout = RowLayout::new(Layout::new::<Id>()).expect("Id has a size");

/// The fewest rows a table grows to.
const MIN_CAP: u32 = 4;

/// Rows of ids with one column per stored component.
///
/// The id block and every column hold `cap` rows, of which the first `len`
/// are written.
pub struct TableData {
    pub(crate) columns: Box<[Column]>,
    /// The id of each row.
    ids: RawBlock,
    len: u32,
    cap: u32,
    /// The tick of the last row added or removed.
    rows: u64,
}

// SAFETY: the id block is uniquely owned and holds `Id`s, which are `Send`
// and `Sync`, and every column is `Send`.
unsafe impl Send for TableData {}
// SAFETY: every column is `Sync`, and through `&TableData` the ids are only
// read.
unsafe impl Sync for TableData {}

impl TableData {
    pub(crate) fn new(columns: Box<[Column]>) -> Self {
        Self { columns, ids: ID_ROW.new_block(), len: 0, cap: 0, rows: 0 }
    }

    /// The tick of the last row added or removed.
    #[inline(always)]
    pub(crate) fn rows_written(&self) -> u64 {
        self.rows
    }

    /// The latest tick of the rows and every column.
    #[inline]
    pub(crate) fn latest(&self) -> u64 {
        self.columns.iter().map(Column::written).fold(self.rows, u64::max)
    }

    /// Records a write at `tick` to each column of `cols`.
    #[inline(always)]
    pub(crate) fn stamp(&self, cols: &[u32], tick: u64) {
        for &col in cols {
            self.columns[col as usize].stamp(tick);
        }
    }

    /// Records a write at `tick` to every column.
    #[inline(always)]
    pub(crate) fn stamp_all(&self, tick: u64) {
        for column in &self.columns {
            column.stamp(tick);
        }
    }

    /// The id of each row.
    #[inline(always)]
    pub(crate) fn ids(&self) -> &[Id] {
        // SAFETY: the id block holds `len` written ids, aligned for `Id`.
        unsafe { std::slice::from_raw_parts(self.ids.ptr().cast().as_ptr(), self.len as usize) }
    }

    #[inline(always)]
    pub(crate) fn len(&self) -> u32 {
        self.len
    }

    /// Borrow a column by index.
    #[inline(always)]
    pub(crate) fn column(&self, col: u32) -> &Column {
        &self.columns[col as usize]
    }

    /// Column `col`'s first value, through which a run reaches the column
    /// while the table's rows are neither added nor removed. Reading or
    /// writing through it needs the column to store `T`.
    #[doc(hidden)]
    #[inline(always)]
    pub fn column_ptr<T>(&self, col: usize) -> NonNull<T> {
        self.columns[col].data.ptr().cast()
    }

    /// The values of column `col`.
    ///
    /// # Safety
    /// Column `col` stores `T`.
    #[doc(hidden)]
    #[inline(always)]
    pub unsafe fn slice<T>(&self, col: usize) -> &[T] {
        // SAFETY: the column holds `len` initialized values of `T`.
        unsafe { std::slice::from_raw_parts(self.columns[col].data.ptr().cast().as_ptr(), self.len as usize) }
    }

    /// The values of column `col`, writable.
    ///
    /// # Safety
    /// Column `col` stores `T`, and nothing else accesses it while the
    /// result lives.
    #[doc(hidden)]
    #[inline(always)]
    #[allow(clippy::mut_from_ref)]
    pub unsafe fn slice_mut<T>(&self, col: usize) -> &mut [T] {
        // SAFETY: the column holds `len` initialized values of `T`, and the
        // caller guarantees exclusive access.
        unsafe { std::slice::from_raw_parts_mut(self.columns[col].data.ptr().cast().as_ptr(), self.len as usize) }
    }

    /// The [Id] at `row`.
    ///
    /// # Panics
    /// Panics if `row` is out of bounds.
    pub(crate) fn id(&self, row: u32) -> Id {
        assert!(row < self.len, "row out of bounds");
        // SAFETY: the id block holds `len` initialized ids, and `row` is
        // below `len`.
        unsafe { self.ids.ptr.cast().add(row as usize).read() }
    }

    /// Ensures room for at least `additional` more rows, growing the id
    /// block and every column to the same capacity: the rows needed, twice
    /// the current capacity, or `MIN_CAP`, whichever is largest.
    ///
    /// # Panics
    /// Panics if the table would hold more than `u32::MAX` rows.
    #[inline(always)]
    pub(crate) fn reserve(&mut self, additional: usize) {
        let needed = u32::try_from(additional)
            .ok()
            .and_then(|n| self.len.checked_add(n))
            .expect("a table holds at most `u32::MAX` rows");
        if needed > self.cap {
            self.grow(needed);
        }
    }

    /// Grows the id block and every column to hold at least `needed` rows,
    /// more than they hold now.
    #[cold]
    #[inline(never)]
    fn grow(&mut self, needed: u32) {
        let old = self.cap;
        let new = needed.max(old.saturating_mul(2)).max(MIN_CAP);
        // SAFETY: `old` is the capacity of the id block and every column, and
        // `new > old`.
        unsafe {
            self.ids.grow(ID_ROW, old, new);
            for column in self.columns.iter_mut() {
                column.grow(old, new);
            }
        }
        self.cap = new;
    }

    /// Append a row slot for `id` at `tick`. Columns are uninitialized at the
    /// new row.
    ///
    /// Returns the new row index.
    ///
    /// # Safety
    /// - The table has room for one more row (see [`reserve`](Self::reserve)).
    /// - Caller must initialize every column at the returned row before any read.
    pub(crate) unsafe fn push_row(&mut self, id: Id, tick: u64) -> u32 {
        let row = self.len;
        // SAFETY: `row < cap`, so the slot is within the id block.
        unsafe { self.ids.row(ID_ROW.size(), row).cast::<Id>().write(id) };
        self.len = row + 1;
        self.rows = tick;
        row
    }

    /// Swap-remove `row`: the last row's id and values are copied into it and
    /// the table shrinks by one.
    ///
    /// Returns the id moved into `row`, if any.
    ///
    /// # Panics
    /// Panics if `row` is out of bounds.
    pub(crate) fn swap_remove_row(&mut self, row: u32, tick: u64) -> Option<Id> {
        assert!(row < self.len, "row {row} is out of bounds");
        let last = self.len - 1;
        self.len = last;
        self.rows = tick;

        if row == last {
            return None;
        }

        // SAFETY: `row < last`, and `last` was the final written row, so both
        // are within capacity in the id block and every column.
        unsafe {
            self.ids.swap_remove(ID_ROW.size(), row, last);
            for col in self.columns.iter_mut() {
                col.data.swap_remove(col.layout.size(), row, last);
            }
        }

        Some(self.ids()[row as usize])
    }
}

impl Drop for TableData {
    fn drop(&mut self) {
        // SAFETY: `cap` is the capacity of the id block and every column.
        unsafe {
            self.ids.dealloc(ID_ROW, self.cap);
            for column in self.columns.iter_mut() {
                column.dealloc(self.cap);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;

    fn id(index: u32) -> Id {
        Id::new(index, NonZeroU32::MIN)
    }

    fn table() -> TableData {
        let layout = RowLayout::new(Layout::new::<u64>()).unwrap();
        TableData::new(Box::new([Column::new(layout)]))
    }

    /// Writes `value` to the only column of `data` at `row`.
    fn write(data: &mut TableData, row: u32, value: u64) {
        // SAFETY: the column stores `u64`s, and `row` is within capacity.
        unsafe { data.column(0).row(row).cast::<u64>().write(value) };
    }

    #[test]
    fn rows_survive_growth_and_swap_removal() {
        let mut data = table();
        for i in 0..100 {
            data.reserve(1);
            // SAFETY: one row is reserved, and its column is written below.
            let row = unsafe { data.push_row(id(i), 0) };
            write(&mut data, row, u64::from(i) * 10);
        }
        assert_eq!(data.len(), 100);
        assert!(data.cap >= 100);

        assert_eq!(data.swap_remove_row(10, 1), Some(id(99)));
        assert_eq!(data.swap_remove_row(98, 1), None);
        assert_eq!(data.len(), 98);
        assert_eq!(data.ids()[10], id(99));

        // SAFETY: the column stores `u64`s.
        let values = unsafe { data.slice::<u64>(0) };
        for (row, &i) in data.ids().iter().enumerate() {
            assert_eq!(values[row], u64::from(i.index) * 10);
        }
    }

    #[test]
    #[should_panic(expected = "a table holds at most")]
    fn reserving_past_u32_rows_panics() {
        table().reserve((u32::MAX as usize) + 1);
    }

    /// Row `i` of a block of `u32`s.
    fn read(block: &RawBlock, i: u32) -> u32 {
        // SAFETY: the block holds written `u32`s at every row the tests read.
        unsafe { block.row(4, i).cast::<u32>().read() }
    }

    /// Writes `value` to row `i` of a block of `u32`s.
    fn put(block: &mut RawBlock, i: u32, value: u32) {
        // SAFETY: the tests write only rows within capacity.
        unsafe { block.row(4, i).cast::<u32>().write(value) };
    }

    #[test]
    fn blocks_keep_their_rows_through_growth_shifts_and_copies() {
        let rl = RowLayout::new(Layout::new::<u32>()).unwrap();
        let mut a = rl.new_block();
        let mut b = rl.new_block();

        // SAFETY: each block grows from its current capacity.
        unsafe { a.grow(rl, 0, 4) };
        for i in 0..4 {
            put(&mut a, i, i);
        }
        // SAFETY: as above.
        unsafe { a.grow(rl, 4, 16) };
        for i in 0..4 {
            assert_eq!(read(&a, i), i, "growing keeps the rows");
        }
        for i in 4..16 {
            put(&mut a, i, i);
        }

        // SAFETY: rows 0..10 are within capacity; the ranges overlap.
        unsafe { a.shift(4, 0, 2, 8) };
        assert_eq!((read(&a, 0), read(&a, 1)), (0, 1));
        for i in 0..8 {
            assert_eq!(read(&a, i + 2), i, "shifting forward keeps the order");
        }
        // SAFETY: as above.
        unsafe { a.shift(4, 2, 0, 8) };
        for i in 0..8 {
            assert_eq!(read(&a, i), i, "shifting back restores the rows");
        }

        // SAFETY: `b` grows from capacity 0; both ranges are within the
        // capacities of their distinct blocks.
        unsafe {
            b.grow(rl, 0, 8);
            a.copy_rows(4, 0, &b, 0, 8);
        }
        for i in 0..8 {
            assert_eq!(read(&b, i), i);
        }

        // SAFETY: rows 2 and 7 are within capacity.
        unsafe { b.swap_remove(4, 2, 7) };
        assert_eq!(read(&b, 2), 7);

        // SAFETY: each capacity is the block's current one.
        unsafe {
            a.dealloc(rl, 16);
            b.dealloc(rl, 8);
        }
    }
}
