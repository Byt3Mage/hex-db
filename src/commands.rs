use std::{
    cell::UnsafeCell,
    marker::PhantomData,
    mem::{self, MaybeUninit, size_of},
    ptr::NonNull,
};

use crate::{
    db::{Archetype, Database, Relation, SetDef, TableRow, ValuesOf},
    id::{
        Id,
        allocator::{IdAllocator, IdsExhausted},
    },
    query::{access::Access, data::QueryData},
};

/// Applies one command to a database: the id it acts on and its payload, read
/// unaligned. Returns whether the command did anything.
type ApplyFn = unsafe fn(&mut Database, Id, *const u8) -> bool;

/// One recorded command, followed in the buffer by `len` payload bytes.
#[derive(Clone, Copy)]
struct Header {
    apply: ApplyFn,
    id: Id,
    len: u32,
}

/// Commands recorded for later, in order. Public only to appear in
/// [`QueryData::record_into`]'s signature; nothing outside the crate can
/// name it.
#[doc(hidden)]
#[derive(Default)]
pub struct CommandBuffer {
    /// Each command's header, followed by its payload, both unaligned. The
    /// bytes are copies of typed values, padding included, so some are
    /// uninitialized.
    bytes: Vec<MaybeUninit<u8>>,
}

impl CommandBuffer {
    /// Moves every command of `other` to the end of this buffer, in order,
    /// leaving `other` empty.
    #[cfg(any(test, feature = "parallel"))]
    #[inline]
    pub(crate) fn append(&mut self, other: &mut CommandBuffer) {
        self.bytes.extend_from_slice(&other.bytes);
        other.bytes.clear();
    }

    /// Applies every command to `db`, in the order recorded, and empties the
    /// buffer, keeping its capacity. Returns how many commands did nothing.
    fn apply(&mut self, db: &mut Database) -> usize {
        let mut skipped = 0;
        let mut at = 0;
        while at < self.bytes.len() {
            // SAFETY: `at` starts a command: a header followed by the
            // payload its apply function reads.
            unsafe {
                let start = self.bytes.as_ptr().add(at);
                let header = start.cast::<Header>().read_unaligned();
                let payload = start.add(size_of::<Header>()).cast::<u8>();
                skipped += !(header.apply)(db, header.id, payload) as usize;
                at += size_of::<Header>() + (header.len as usize);
            }
        }
        self.bytes.clear();
        skipped
    }

    /// Appends a command applied by `apply` to `id` with `payload`.
    ///
    /// # Safety
    /// `apply` reads its payload as a `V`.
    unsafe fn push<V: Copy>(&mut self, apply: ApplyFn, id: Id, payload: V) {
        let header = Header { apply, id, len: size_of::<V>() as u32 };
        let len = size_of::<Header>() + size_of::<V>();
        self.bytes.reserve(len);

        // SAFETY: `len` bytes past the end are reserved, and a
        // `MaybeUninit<u8>` doesn't need initialization before the
        // length covers it.
        unsafe {
            let end = self.bytes.as_mut_ptr().add(self.bytes.len());
            end.cast::<Header>().write_unaligned(header);
            end.add(size_of::<Header>()).cast::<V>().write_unaligned(payload);
            self.bytes.set_len(self.bytes.len() + len);
        }
    }
}

/// The database's commands, recorded through [`Recorder`]s and applied by
/// [`Database::flush_commands`].
#[derive(Default)]
pub(crate) struct CommandQueue(UnsafeCell<CommandBuffer>);

// SAFETY: the buffer is reached only on the thread that holds the database
// uniquely: by `flush_commands` and `commands`, which borrow it uniquely, and
// by the recorders a run hands out and the appending that ends a parallel
// run, both on the thread holding the run's handle. A run that records holds
// the database uniquely, since `Commands` is not `ReadOnlyData`; handles and
// recorders are neither `Send` nor `Sync`; and the workers of a parallel run
// record into buffers of their own.
unsafe impl Sync for CommandQueue {}

impl CommandQueue {
    /// The buffer, for recorders and for appending.
    #[inline(always)]
    pub(crate) fn ptr(&self) -> NonNull<CommandBuffer> {
        // SAFETY: `UnsafeCell::get` never returns null.
        unsafe { NonNull::new_unchecked(self.0.get()) }
    }

    /// Moves every command of `other` to the end of the buffer, in order,
    /// leaving `other` empty.
    ///
    /// # Safety
    /// The caller is on the thread holding the database uniquely, directly or
    /// through a run's handle.
    #[cfg(feature = "parallel")]
    pub(crate) unsafe fn append(&self, other: &mut CommandBuffer) {
        // SAFETY: only this thread reaches the buffer, and no recorder holds
        // a reference into it between its own pushes.
        unsafe { &mut *self.0.get() }.append(other);
    }
}

/// Records commands into a buffer, to be applied in the order recorded by
/// [`Database::flush_commands`]. An id it creates is reserved from the
/// database, and becomes live, with no components, when ids are next created
/// or deleted there: when the commands are flushed, at the latest.
///
/// A recorder comes from [`Database::commands`], or from a query run through
/// the [`Commands`] term.
pub struct Recorder<'a> {
    ids: &'a IdAllocator,
    buf: NonNull<CommandBuffer>,
    /// Borrows the buffer for `'a`, and keeps the recorder on its thread.
    marker: PhantomData<(&'a mut CommandBuffer, *const ())>,
}

impl<'a> Recorder<'a> {
    /// A recorder reserving ids from `ids` and recording into `buf`.
    ///
    /// # Safety
    /// `buf` is valid for `'a`, and while the recorder lives, it is reached
    /// only on this thread, by recorders and by code holding no reference into
    /// it across a push.
    #[inline(always)]
    pub(crate) unsafe fn new(ids: &'a IdAllocator, buf: NonNull<CommandBuffer>) -> Self {
        Self { ids, buf, marker: PhantomData }
    }

    /// Records a command applied by `apply` to `id` with `payload`.
    ///
    /// # Safety
    /// `apply` reads its payload as a `V`.
    #[inline(always)]
    unsafe fn record<V: Copy>(&mut self, apply: ApplyFn, id: Id, payload: V) {
        // SAFETY: the buffer is valid and reached only on this thread, and
        // nothing holds a reference into it during the push; the caller
        // states what `apply` reads.
        unsafe { self.buf.as_mut().push(apply, id, payload) };
    }

    /// Reserves an [Id] with no components.
    #[inline]
    pub fn insert_empty(&mut self) -> Result<Id, IdsExhausted> {
        self.ids.reserve()
    }

    /// Reserves an [Id] and records writing `values`, one per component of
    /// `S`, to it.
    #[inline]
    pub fn insert<S: SetDef>(&mut self, values: ValuesOf<S>) -> Result<Id, IdsExhausted> {
        let id = self.ids.reserve()?;
        self.write::<S>(id, values);
        Ok(id)
    }

    /// Records writing `values` to `id`'s components of `S`, adding those
    /// `id` lacks.
    #[inline]
    pub fn write<S: SetDef>(&mut self, id: Id, values: ValuesOf<S>) {
        // SAFETY: `write::<S>` reads its payload as `ValuesOf<S>`.
        unsafe { self.record(apply::write::<S>, id, values) };
    }

    /// Records removing `id`'s components of `S`, ignoring any it lacks.
    #[inline]
    pub fn remove<S: SetDef>(&mut self, id: Id) {
        // SAFETY: `remove::<S>` reads no payload.
        unsafe { self.record(apply::remove::<S>, id, ()) };
    }

    /// Records destroying `id`, its row, and its row in every table.
    #[inline]
    pub fn delete(&mut self, id: Id) {
        // SAFETY: `delete` reads no payload.
        unsafe { self.record(apply::delete, id, ()) };
    }

    /// Records putting `row` into `id`'s row of its table, replacing any
    /// row `id` has there.
    #[inline]
    pub fn put<T: TableRow>(&mut self, id: Id, row: T) {
        // SAFETY: `put::<T>` reads its payload as a `T`.
        unsafe { self.record(apply::put::<T>, id, row) };
    }

    /// Records removing `id`'s row of table `T`.
    #[inline]
    pub fn evict<T: TableRow>(&mut self, id: Id) {
        // SAFETY: `evict::<T>` reads no payload.
        unsafe { self.record(apply::evict::<T>, id, ()) };
    }

    /// Records relating `src` to `tgt` in `R`, with the default payload.
    #[inline]
    pub fn relate<R: Relation>(&mut self, src: Id, tgt: Id)
    where
        R::Payload: Default,
    {
        self.relate_with::<R>(src, tgt, R::Payload::default());
    }

    /// Records relating `src` to `tgt` in `R`, with `payload`.
    #[inline]
    pub fn relate_with<R: Relation>(&mut self, src: Id, tgt: Id, payload: R::Payload) {
        // SAFETY: `relate::<R>` reads its payload as `(Id, R::Payload)`.
        unsafe { self.record(apply::relate::<R>, src, (tgt, payload)) };
    }

    /// Records removing the edge from `src` to `tgt` in `R`.
    #[inline]
    pub fn unrelate<R: Relation>(&mut self, src: Id, tgt: Id) {
        // SAFETY: `unrelate::<R>` reads its payload as an `Id`.
        unsafe { self.record(apply::unrelate::<R>, src, tgt) };
    }

    /// Records replacing the payload of the edge from `src` to `tgt` in `R`.
    #[inline]
    pub fn set_payload<R: Relation>(&mut self, src: Id, tgt: Id, payload: R::Payload) {
        // SAFETY: `set_payload::<R>` reads its payload as `(Id, R::Payload)`.
        unsafe { self.record(apply::set_payload::<R>, src, (tgt, payload)) };
    }
}

/// A query term giving each matched row a [`Recorder`] of the database's
/// commands. It matches every archetype and conflicts with no other access,
/// so queries run together may all record. A query holding it writes, so it
/// runs through `run`, not `view`:
///
/// ```
/// # use hex_db::{Commands, Database, Id, Query, insert, schema};
/// # schema! { pub component Hp: f32; pub component Dead; }
/// # let mut db = Database::new();
/// # insert!(db, { Hp: 0.0 }).unwrap();
/// let mut q = Query::<(Id, &Hp, Commands)>::new(&db);
/// q.run(&mut db).unwrap().each(|(id, hp, mut cmd)| {
///     if *hp <= 0.0 {
///         cmd.write::<Dead>(id, Dead);
///     }
/// });
/// assert_eq!(db.flush_commands(), 0);
/// assert_eq!(Query::<(), hex_db::With<Dead>>::new(&db).view(&db).unwrap().iter().count(), 1);
/// ```
///
/// ```compile_fail
/// # use hex_db::{Commands, Database, Query, schema};
/// # schema! { pub component Hp: f32; }
/// # let db = Database::new();
/// let mut q = Query::<(&Hp, Commands)>::new(&db);
/// let _ = q.view(&db);
/// ```
///
/// A run's handle stays on the thread it was made on, and so does each
/// recorder:
///
/// ```compile_fail
/// # use hex_db::{Commands, Database, Query, schema};
/// # schema! { pub component Hp: f32; }
/// # let mut db = Database::new();
/// let mut q = Query::<(&Hp, Commands)>::new(&db);
/// let mut run = q.run(&mut db).unwrap();
/// std::thread::scope(|s| {
///     s.spawn(move || run.each(|_| {}));
/// });
/// ```
///
/// ```compile_fail
/// # use hex_db::Database;
/// # let mut db = Database::new();
/// let recorder = db.commands();
/// std::thread::scope(|s| {
///     s.spawn(move || drop(recorder));
/// });
/// ```
pub struct Commands;

/// What the [`Commands`] term builds for a run: where its recorders reserve
/// ids and record.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct CommandsFetch {
    ids: NonNull<IdAllocator>,
    buf: NonNull<CommandBuffer>,
}

// SAFETY: each value is a recorder of the buffer the fetch points to, which
// `record_into` replaces, and reaches no archetype data and no row, as
// `ROWLESS` states. `fetch` points to
// the database's queue; a query holding this term runs only through `run`,
// which holds the database uniquely, since the term is not `ReadOnlyData`.
unsafe impl QueryData for Commands {
    type Value<'a> = Recorder<'a>;
    type State = ();
    type Fetch = CommandsFetch;

    const ACCESS: Access = Access::Nothing;

    #[doc(hidden)]
    const RECORDS: bool = true;

    #[doc(hidden)]
    const ROWLESS: bool = true;

    #[inline]
    fn resolve(_: &Archetype) -> Option<Self::State> {
        Some(())
    }

    #[inline(always)]
    unsafe fn fetch(_: Self::State, db: &Database, _: &Archetype) -> Self::Fetch {
        CommandsFetch { ids: NonNull::from(&db.ids), buf: db.commands.ptr() }
    }

    #[inline(always)]
    fn written(_: Self::State, _: &Database, _: &Archetype) -> u64 {
        0
    }

    #[inline(always)]
    fn record_into(fetch: Self::Fetch, buf: NonNull<CommandBuffer>) -> Self::Fetch {
        CommandsFetch { buf, ..fetch }
    }

    #[inline(always)]
    unsafe fn fetch_row<'a>(fetch: &mut Self::Fetch, _: usize) -> Option<Self::Value<'a>> {
        // SAFETY: the allocator outlives the run, and the buffer is the
        // database's queue, reached only on the run's thread, or a worker's
        // own buffer, which outlives the worker's items.
        Some(unsafe { Recorder::new(fetch.ids.as_ref(), fetch.buf) })
    }
}

impl Database {
    /// A recorder of the database's commands, applied in the order recorded
    /// by [`flush_commands`](Self::flush_commands).
    #[inline]
    pub fn commands(&mut self) -> Recorder<'_> {
        let buf = self.commands.ptr();
        // SAFETY: `self` is borrowed uniquely for as long as the recorder.
        unsafe { Recorder::new(&self.ids, buf) }
    }

    /// Applies every recorded command, in the order recorded, and empties the
    /// queue. Ids reserved by recorders become live first. A command whose ids
    /// are not alive when it is applied, or whose relating fails, does
    /// nothing. Returns how many commands did nothing.
    pub fn flush_commands(&mut self) -> usize {
        self.settled();
        let mut buffer = mem::take(self.commands.0.get_mut());
        let skipped = buffer.apply(self);
        *self.commands.0.get_mut() = buffer;
        skipped
    }
}

/// The apply function of each command. Each reads its payload unaligned.
mod apply {
    use super::*;

    /// # Safety
    /// `payload` points to a `ValuesOf<S>`.
    pub(super) unsafe fn write<S: SetDef>(db: &mut Database, id: Id, payload: *const u8) -> bool {
        // SAFETY: forwarded from the caller.
        db.write::<S>(id, unsafe { payload.cast::<ValuesOf<S>>().read_unaligned() }).is_ok()
    }

    pub(super) unsafe fn remove<S: SetDef>(db: &mut Database, id: Id, _: *const u8) -> bool {
        db.remove::<S>(id).is_ok()
    }

    pub(super) unsafe fn delete(db: &mut Database, id: Id, _: *const u8) -> bool {
        db.delete(id).is_ok()
    }

    /// # Safety
    /// `payload` points to a `T`.
    pub(super) unsafe fn put<T: TableRow>(db: &mut Database, id: Id, payload: *const u8) -> bool {
        // SAFETY: forwarded from the caller.
        db.put(id, unsafe { payload.cast::<T>().read_unaligned() }).is_ok()
    }

    pub(super) unsafe fn evict<T: TableRow>(db: &mut Database, id: Id, _: *const u8) -> bool {
        db.is_alive(id) && {
            db.evict::<T>(id);
            true
        }
    }

    /// # Safety
    /// `payload` points to an `(Id, R::Payload)`.
    pub(super) unsafe fn relate<R: Relation>(db: &mut Database, src: Id, payload: *const u8) -> bool {
        // SAFETY: forwarded from the caller.
        let (tgt, payload) = unsafe { payload.cast::<(Id, R::Payload)>().read_unaligned() };
        db.relate_with::<R>(src, tgt, payload).is_ok()
    }

    /// # Safety
    /// `payload` points to an `Id`.
    pub(super) unsafe fn unrelate<R: Relation>(db: &mut Database, src: Id, payload: *const u8) -> bool {
        // SAFETY: forwarded from the caller.
        let tgt = unsafe { payload.cast::<Id>().read_unaligned() };
        db.unrelate::<R>(src, tgt).is_ok()
    }

    /// # Safety
    /// `payload` points to an `(Id, R::Payload)`.
    pub(super) unsafe fn set_payload<R: Relation>(db: &mut Database, src: Id, payload: *const u8) -> bool {
        // SAFETY: forwarded from the caller.
        let (tgt, payload) = unsafe { payload.cast::<(Id, R::Payload)>().read_unaligned() };
        db.set_payload::<R>(src, tgt, payload).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use super::*;

    unsafe fn ignore(_: &mut Database, _: Id, _: *const u8) -> bool {
        true
    }

    /// Headers and `(Id, u8)` payloads hold padding, which appending copies
    /// as it is and reading back skips.
    #[test]
    fn padded_commands_survive_append() {
        let id = Id::new(3, NonZeroU32::MIN);
        let mut a = CommandBuffer::default();
        let mut b = CommandBuffer::default();
        // SAFETY: `ignore` reads no payload.
        unsafe {
            a.push(ignore, id, (id, 7u8));
            b.push(ignore, id, (id, 9u8));
        }
        a.append(&mut b);
        assert!(b.bytes.is_empty());

        let mut seen = vec![];
        let mut at = 0;
        while at < a.bytes.len() {
            // SAFETY: `at` starts a header followed by an `(Id, u8)`.
            let (header, (target, value)) = unsafe {
                let start = a.bytes.as_ptr().add(at);
                (
                    start.cast::<Header>().read_unaligned(),
                    start.add(size_of::<Header>()).cast::<(Id, u8)>().read_unaligned(),
                )
            };
            assert_eq!((header.id, target), (id, id));
            seen.push(value);
            at += size_of::<Header>() + header.len as usize;
        }
        assert_eq!(seen, [7, 9]);
    }
}
