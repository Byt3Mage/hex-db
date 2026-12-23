use std::{
    alloc::Layout,
    marker::PhantomData,
    mem,
    ptr::NonNull,
    sync::atomic::{AtomicU64, Ordering},
};

use crate::{
    db::{
        Database,
        component::{Component, ComponentDef, ComponentId, ComponentKey, unassigned},
        notes::EdgeTrackers,
        set::RowSource,
    },
    id::{
        Id, IdMap,
        allocator::{EntryFlags, NotAlive},
    },
    macros::declare_id,
    memory::{RawBlock, RowLayout, TableData},
    utils::KeySlot,
};

declare_id!(RelationId, "R");

/// How many edges one side of a relation may have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Arity {
    One,
    Many,
}

/// Whether following a relation's edges may lead back to where it started.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Cycles {
    Allowed,
    /// Relating fails when the new edge would close a cycle.
    Forbidden,
}

/// What happens to the sources of a deleted target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OnDelete {
    /// Each source loses its edge to the target.
    Remove,
    /// Each source is deleted too.
    Delete,
}

/// The constraints of a relation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RelationDesc {
    /// Edges per source.
    pub targets: Arity,
    /// Edges per target.
    pub sources: Arity,
    pub cycles: Cycles,
    pub on_target_delete: OnDelete,
    /// Each edge also runs the other way: both ends hold it, with the same
    /// payload, and a record's sources are its edges' targets. `targets`
    /// and `sources` are equal, and cycles are allowed.
    pub symmetric: bool,
    /// Each record's depth, the number of edges from it to its root, is part
    /// of its archetype, so archetypes split by depth and run parents first
    /// under `Cascade`. Each source has one target, cycles are forbidden, and
    /// the relation is not symmetric.
    pub hierarchy: bool,
}

/// What the database needs to store a relation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelationDef {
    pub desc: RelationDesc,
    /// The layout of one edge: an `Edge` of the relation's payload.
    pub edge: Layout,
}

impl RelationDef {
    /// The relation's component on each source with edges: the edge itself
    /// with one target per source, a tag with many.
    #[inline]
    pub const fn component(&self) -> ComponentDef {
        match self.desc.targets {
            Arity::One => ComponentDef::managed(self.edge),
            Arity::Many => ComponentDef::managed(Layout::new::<()>()),
        }
    }
}

/// One edge of a relation: its target, at offset 0, and its payload. With
/// one target per source, it is the source's component; with many, it is a
/// record of the source's list.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Edge<P> {
    target: Id,
    pub payload: P,
}

impl<P> Edge<P> {
    #[cfg(feature = "trackers")]
    pub(crate) fn new(target: Id, payload: P) -> Self {
        Self { target, payload }
    }

    /// The id the edge points to.
    #[inline(always)]
    pub fn target(&self) -> Id {
        self.target
    }
}

/// A static relation: the slot holding its id, its path, which is its
/// identity, and what the database registers. It holds the key of its
/// component, built from its own definition.
#[derive(Debug)]
pub struct RelationKey {
    slot: &'static KeySlot,
    path: &'static str,
    def: RelationDef,
    component: ComponentKey,
}

impl RelationKey {
    /// The key of a relation described by `desc`, whose edges carry values of
    /// `P` and whose component holds values of `D`: `Edge<P>` with one target
    /// per source, the relation's own tag with many. `slot` holds the
    /// relation's id and `component_slot` its component's.
    #[doc(hidden)]
    pub const fn new<D, P>(
        slot: &'static KeySlot,
        component_slot: &'static KeySlot,
        path: &'static str,
        desc: RelationDesc,
    ) -> Self {
        let def = RelationDef { desc, edge: Layout::new::<Edge<P>>() };
        assert!(
            !def.desc.symmetric
                || matches!(
                    (def.desc.targets, def.desc.sources),
                    (Arity::One, Arity::One) | (Arity::Many, Arity::Many)
                ),
            "a symmetric relation takes one arity for both ends"
        );
        assert!(
            !def.desc.symmetric || matches!(def.desc.cycles, Cycles::Allowed),
            "a symmetric relation allows cycles"
        );
        assert!(
            !def.desc.hierarchy
                || (matches!(def.desc.targets, Arity::One)
                    && matches!(def.desc.cycles, Cycles::Forbidden)
                    && !def.desc.symmetric),
            "a hierarchy has one target per source, forbids cycles, and is not symmetric"
        );
        let edges = def.component().layout();
        assert!(
            (size_of::<D>() == edges.size()) && (align_of::<D>() == edges.align()),
            "a relation's component holds its edges, or is its tag"
        );
        Self { slot, path, def, component: ComponentKey::edges(component_slot, path, def) }
    }

    /// The relation's id, the same in every database of the process.
    ///
    /// # Panics
    /// Panics if no database has been created yet, or the key was not
    /// submitted as a [`Declared`](crate::Declared).
    #[inline(always)]
    pub fn id(&self) -> RelationId {
        match RelationId::from_raw(self.slot.load()) {
            Some(id) => id,
            None => unassigned("relation", self.path),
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

    #[inline(always)]
    pub const fn def(&self) -> RelationDef {
        self.def
    }

    /// The relation's component on each source with edges.
    #[inline(always)]
    pub const fn component(&self) -> &ComponentKey {
        &self.component
    }
}

/// A relation declared with `schema!`, named by its own type. With one
/// target per source, the type is a component holding the source's
/// [`Edge`]; with many, it is a tag marking that the source has edges.
///
/// A symmetric relation's payloads are written only by `relate` and
/// `set_payload`, which write both ends, and its sources are its edges'
/// targets. Everything else that writes payloads, and `sources`, fails to
/// compile for it:
///
/// ```compile_fail
/// # use hex_db::{Database, schema};
/// # schema! { pub relation Friends { symmetric: many, payload: u32 } }
/// # let mut db = Database::new();
/// let _ = db.relation_mut::<Friends>();
/// ```
///
/// ```compile_fail
/// # use hex_db::{Database, Query, Rel, schema};
/// # schema! { pub relation Friends { symmetric: many, payload: u32 } }
/// # let db = Database::new();
/// let _ = Query::<Rel<&mut Friends>>::new(&db);
/// ```
///
/// ```compile_fail
/// # use hex_db::{Database, Query, Row, schema};
/// # schema! { pub relation Friends { symmetric: many, payload: u32 } }
/// # let db = Database::new();
/// let _ = Query::<Row<&mut Friends>>::new(&db);
/// ```
///
/// ```compile_fail
/// # use hex_db::{Database, schema};
/// # schema! { pub relation Friends { symmetric: many } }
/// # let mut db = Database::new();
/// # let a = db.insert_empty().unwrap();
/// let _ = db.relation::<Friends>().sources(a);
/// ```
///
/// A symmetric relation takes one arity for both ends, and allows cycles:
///
/// ```compile_fail
/// # use hex_db::schema;
/// schema! { pub relation Friends { symmetric: one, targets: many } }
/// ```
///
/// ```compile_fail
/// # use hex_db::schema;
/// schema! { pub relation Friends { symmetric: many, cycles: forbidden } }
/// ```
///
/// Parents and children take one target per source; ancestors and
/// descendants also take forbidden cycles; depth takes a hierarchy:
///
/// ```compile_fail
/// # use hex_db::{Database, schema};
/// # schema! { pub relation Likes {} }
/// # let mut db = Database::new();
/// # let a = db.insert_empty().unwrap();
/// let _ = db.relation::<Likes>().parent(a);
/// ```
///
/// ```compile_fail
/// # use hex_db::{Database, schema};
/// # schema! { pub relation Near { targets: one } }
/// # let mut db = Database::new();
/// # let a = db.insert_empty().unwrap();
/// let _ = db.relation::<Near>().ancestors(a);
/// ```
///
/// ```compile_fail
/// # use hex_db::{Database, schema};
/// # schema! { pub relation Owns { targets: one, cycles: forbidden } }
/// # let mut db = Database::new();
/// # let a = db.insert_empty().unwrap();
/// let _ = db.relation::<Owns>().depth(a);
/// ```
///
/// # Safety
/// - `RELATION` is submitted as a [`Declared`](crate::Declared), built by
///   `RelationKey::new::<Self::Data, Self::Payload>`.
/// - `Self::KEY` is `RELATION`'s component, and is submitted as one too.
/// - `Self::Data` is `Edge<Self::Payload>` with one target per source, and
///   `Self` with many.
pub unsafe trait Relation: Component {
    /// The value each edge carries.
    type Payload: Copy + Send + Sync + 'static;

    #[doc(hidden)]
    const RELATION: &'static RelationKey;
}

/// A relating operation failed. Nothing was changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum RelateError {
    #[error(transparent)]
    NotAlive(#[from] NotAlive),
    #[error("the edge would close a cycle")]
    FormsCycle,
}

/// The span of one id's list, in records.
#[derive(Debug, Clone, Copy)]
struct Span {
    start: u32,
    len: u32,
    /// A power of two.
    cap: u32,
}

/// One id's list: the id, and where its records lie in the block.
#[derive(Debug, Clone, Copy)]
struct ListRow {
    id: Id,
    span: Span,
}

/// One list of records per id, each contiguous, in one block. A record
/// starts with an `Id`. A list's capacity is a power of two; freed spans are
/// reused by lists of the same capacity.
///
/// Every id with a non-empty list has one row in `rows`, found through
/// `index`; ids with an empty list have none. The order of rows is not
/// specified.
pub(crate) struct Lists {
    /// Each id's row in `rows`.
    index: IdMap<u32>,
    rows: Vec<ListRow>,
    record: RowLayout,
    block: RawBlock,
    /// Records `block` has capacity for.
    cap: u32,
    /// Records handed out to spans, freed or not.
    end: u32,
    /// Starts of freed spans, by log2 of their capacity.
    free: Vec<Vec<u32>>,
}

// SAFETY: `Lists` uniquely owns `block`, which holds ids, or edges of a
// relation: an id and a `Relation::Payload`, which is `Send` and `Sync`.
unsafe impl Send for Lists {}
// SAFETY: as above. Through `&Lists` the records are reached only through
// the pointer, under the access a query run holds.
unsafe impl Sync for Lists {}

impl Drop for Lists {
    fn drop(&mut self) {
        // SAFETY: `cap` is the block's capacity under `record`.
        unsafe { self.block.dealloc(self.record, self.cap) };
    }
}

impl Lists {
    /// Lists of records laid out as `record`, which starts with an `Id`.
    fn new(record: Layout) -> Self {
        let record = RowLayout::new(record).expect("a record holds an id");
        Self {
            index: IdMap::default(),
            rows: Vec::new(),
            record,
            block: record.new_block(),
            cap: 0,
            end: 0,
            free: Vec::new(),
        }
    }

    /// The record at `slot`.
    ///
    /// # Safety
    /// `slot` is within capacity.
    #[inline(always)]
    unsafe fn at_record(&self, slot: u32) -> NonNull<u8> {
        // SAFETY: forwarded from the caller.
        unsafe { self.block.row(self.record.size(), slot) }
    }

    /// The first record of `span`, dangling when it is empty, and how many
    /// records it holds.
    #[inline(always)]
    fn records(&self, span: Span) -> (NonNull<u8>, usize) {
        match span.len {
            0 => (self.record.dangling_ptr(), 0),
            // SAFETY: the span is within capacity.
            len => (unsafe { self.at_record(span.start) }, len as usize),
        }
    }

    /// The row of `id`'s list, if it has one.
    #[inline(always)]
    pub(crate) fn slot(&self, id: Id) -> Option<u32> {
        self.index.get(id)
    }

    /// The records of the list at row `slot`: the first, and how many.
    ///
    /// # Safety
    /// `slot` is a row.
    #[inline(always)]
    pub(crate) unsafe fn at(&self, slot: u32) -> (NonNull<u8>, usize) {
        // SAFETY: the caller guarantees `slot` is a row.
        let row = unsafe { self.rows.get_unchecked(slot as usize) };
        self.records(row.span)
    }

    /// `id`'s records: the first, and how many. Dangling when there are none.
    #[inline]
    fn get(&self, id: Id) -> (NonNull<u8>, usize) {
        match self.index.get(id) {
            Some(slot) => self.records(self.rows[slot as usize].span),
            None => (self.record.dangling_ptr(), 0),
        }
    }

    /// How many records `id` has.
    #[inline]
    fn len(&self, id: Id) -> usize {
        self.get(id).1
    }

    /// The ids starting `id`'s records.
    fn ids(&self, id: Id) -> impl Iterator<Item = Id> + '_ {
        let (first, len) = self.get(id);
        let size = self.record.size();
        // SAFETY: each of the `len` records starts with an `Id`.
        (0..len).map(move |i| unsafe { first.add(i * size).cast::<Id>().read() })
    }

    /// `id`'s record starting with `item`.
    fn find(&self, id: Id, item: Id) -> Option<NonNull<u8>> {
        let i = self.ids(id).position(|x| x == item)?;
        // SAFETY: record `i` is one of `id`'s records.
        Some(unsafe { self.get(id).0.add(i * self.record.size()) })
    }

    /// The start of a free span of capacity `1 << class`.
    ///
    /// # Panics
    /// Panics if the span would end past `u32::MAX` records.
    fn alloc(&mut self, class: u32) -> u32 {
        if let Some(start) = self.free.get_mut(class as usize).and_then(Vec::pop) {
            return start;
        }

        let start = self.end;
        self.end = 1u32.checked_shl(class).and_then(|cap| start.checked_add(cap)).expect("relation lists overflow");
        if self.cap < self.end {
            let cap = self.end.max(self.cap.saturating_mul(2));
            // SAFETY: `cap` exceeds the block's capacity.
            unsafe { self.block.grow(self.record, self.cap, cap) };
            self.cap = cap;
        }
        start
    }

    /// Frees the span at `start` of capacity `cap`.
    fn release(&mut self, start: u32, cap: u32) {
        let class = cap.trailing_zeros() as usize;
        if self.free.len() <= class {
            self.free.resize_with(class + 1, Vec::new);
        }
        self.free[class].push(start);
    }

    /// Removes the row at `slot`, whose span is already freed, moving the
    /// last row into its place.
    fn remove_row(&mut self, slot: u32) {
        let row = self.rows.swap_remove(slot as usize);
        self.index.remove(row.id.index);
        if let Some(moved) = self.rows.get(slot as usize) {
            self.index.insert(moved.id, slot);
        }
    }

    /// Appends a record to `id`'s list. Returns it, uninitialized.
    fn push(&mut self, id: Id) -> NonNull<u8> {
        let slot = match self.index.get(id) {
            Some(slot) => slot,
            None => {
                // One row per id index, and indices are `u32`s.
                let slot = self.rows.len() as u32;
                let span = Span { start: self.alloc(0), len: 0, cap: 1 };
                self.rows.push(ListRow { id, span });
                self.index.insert(id, slot);
                slot
            }
        };

        let mut span = self.rows[slot as usize].span;
        if span.len == span.cap {
            let start = self.alloc(span.cap.trailing_zeros() + 1);
            // SAFETY: both spans are within capacity.
            unsafe { self.block.shift(self.record.size(), span.start, start, span.len) };
            self.release(span.start, span.cap);
            span = Span { start, len: span.len, cap: span.cap * 2 };
        }

        let record = span.start + span.len;
        span.len += 1;
        self.rows[slot as usize].span = span;
        // SAFETY: `record` is within capacity.
        unsafe { self.at_record(record) }
    }

    /// Removes `id`'s record starting with `item`, keeping the others in
    /// order. Returns whether there was one.
    fn remove(&mut self, id: Id, item: Id) -> bool {
        let Some(slot) = self.index.get(id) else {
            return false;
        };
        let Some(i) = self.ids(id).position(|x| x == item) else {
            return false;
        };

        let mut span = self.rows[slot as usize].span;
        let record = span.start + (i as u32);
        let end = span.start + span.len;
        // SAFETY: the records moved are within the span.
        unsafe { self.block.shift(self.record.size(), record + 1, record, end - record - 1) };

        span.len -= 1;
        if span.len == 0 {
            self.release(span.start, span.cap);
            self.remove_row(slot);
        } else {
            self.rows[slot as usize].span = span;
        }
        true
    }

    /// Removes `id`'s list.
    fn clear(&mut self, id: Id) {
        if let Some(slot) = self.index.get(id) {
            let span = self.rows[slot as usize].span;
            self.release(span.start, span.cap);
            self.remove_row(slot);
        }
    }
}

/// One registered relation.
pub(crate) struct RelationRecord {
    pub(crate) def: RelationDef,
    /// The relation's component on each source with edges.
    pub(crate) component: ComponentId,
    /// The edges of each source, with many targets per source.
    forward: Lists,
    /// The sources of each target.
    reverse: Lists,
    /// The tick of the last edge added or removed, or payload written.
    written: AtomicU64,
    /// The logs of the trackers of the relation's edges.
    pub(crate) trackers: EdgeTrackers,
}

impl RelationRecord {
    /// The record of a relation defined by `def`, whose component is
    /// `component`.
    pub(crate) fn new(def: RelationDef, component: ComponentId) -> Self {
        Self {
            def,
            component,
            forward: Lists::new(def.edge),
            reverse: Lists::new(Layout::new::<Id>()),
            written: AtomicU64::new(0),
            trackers: EdgeTrackers::new(),
        }
    }

    /// Records a write to the relation at `tick`.
    #[inline(always)]
    pub(crate) fn stamp(&self, tick: u64) {
        self.written.store(tick, Ordering::Relaxed);
    }

    /// The tick of the last write to the relation.
    #[inline(always)]
    pub(crate) fn written(&self) -> u64 {
        self.written.load(Ordering::Relaxed)
    }
}

/// The edge component of a source, written whole.
struct EdgeValue<P>(Edge<P>);

// SAFETY: a relation with one target per source has one component in its
// set, the edge, which has a column, and is written whole.
unsafe impl<P: Copy> RowSource for EdgeValue<P> {
    #[inline(always)]
    unsafe fn write(self, data: &mut TableData, writes: &[u32], row: u32) {
        // SAFETY: the column stores the relation's edges, which are
        // `Edge<P>`s, and `row` is within capacity.
        unsafe { data.column(writes[0]).row(row).cast::<Edge<P>>().write(self.0) };
    }
}

impl Database {
    /// Relates `src` to `tgt` in `R`, with `payload`. With one target per
    /// source, `src`'s edge is replaced; with one source per target, `tgt`'s
    /// edge is replaced. Relating an existing edge replaces its payload.
    #[inline]
    pub fn relate_with<R: Relation>(&mut self, src: Id, tgt: Id, payload: R::Payload) -> Result<(), RelateError> {
        let rel = R::RELATION.id();
        let def = const { R::RELATION.def() };
        self.ids.row(src)?;
        self.ids.row(tgt)?;

        if def.desc.symmetric {
            self.relate_symmetric::<R>(src, tgt, payload);
            return Ok(());
        }

        if (def.desc.cycles == Cycles::Forbidden) && ((src == tgt) || self.reaches(rel, def, tgt, src)) {
            return Err(RelateError::FormsCycle);
        }

        self.relations[rel].stamp(self.tick);

        if self.replace_payload::<R>(src, tgt, payload) {
            return Ok(());
        }

        if def.desc.targets == Arity::One
            && let Some(old) = self.target_of(rel, src)
        {
            self.log_removal(rel, def, src, old);
            self.relations[rel].reverse.remove(old, src);
        }
        if def.desc.sources == Arity::One
            && let Some(&old) = self.sources(rel, tgt).first()
        {
            self.unrelate_def(rel, def, old, tgt);
        }

        if def.desc.hierarchy {
            self.add_hierarchy_edge::<R>(src, tgt, payload);
        } else {
            self.add_edge::<R>(src, tgt, payload);
        }
        // SAFETY: the reverse lists hold ids.
        unsafe { self.relations[rel].reverse.push(tgt).cast::<Id>().write(src) };

        self.ids.mark(tgt, EntryFlags::TARGET)?;
        self.log_addition(rel, src, tgt);
        Ok(())
    }

    /// Relates `a` and `b` in the symmetric relation `R`, with `payload`:
    /// both ends hold the edge, with the same payload. With one edge per
    /// record, each end's other edge is removed from both of its ends. A
    /// record related to itself holds the edge once. `a` and `b` are live.
    #[inline(always)]
    fn relate_symmetric<R: Relation>(&mut self, a: Id, b: Id, payload: R::Payload) {
        let rel = R::RELATION.id();
        let def = const { R::RELATION.def() };
        self.relations[rel].stamp(self.tick);

        if self.replace_payload::<R>(a, b, payload) {
            return;
        }

        if def.desc.targets == Arity::One {
            for end in [a, b] {
                let Some(old) = self.target_of(rel, end) else {
                    continue;
                };
                self.log_removal(rel, def, old, end);
                if old != end {
                    self.remove_edge(rel, def, old, end);
                }
            }
        }

        self.add_edge::<R>(a, b, payload);
        if a != b {
            self.add_edge::<R>(b, a, payload);
        }
        self.log_addition(rel, a, b);
    }

    /// Replaces the payload of the edge from `src` to `tgt` in `R` with
    /// `payload`, on both ends when `R` is symmetric. Returns whether there
    /// was one. With one target per source, the edge column is stamped.
    #[inline(always)]
    pub(crate) fn replace_payload<R: Relation>(&mut self, src: Id, tgt: Id, payload: R::Payload) -> bool {
        let rel = R::RELATION.id();
        let def = const { R::RELATION.def() };
        let Some(e) = self.find_edge_mut(rel, def, src, tgt) else {
            return false;
        };
        // SAFETY: the edges of `R` are `Edge<R::Payload>`s, and `self` is
        // borrowed uniquely.
        unsafe { e.cast::<Edge<R::Payload>>().as_mut().payload = payload };
        if def.desc.symmetric && (src != tgt) {
            let mirror = self.find_edge_mut(rel, def, tgt, src).expect("both ends hold a symmetric edge");
            // SAFETY: as above.
            unsafe { mirror.cast::<Edge<R::Payload>>().as_mut().payload = payload };
        }
        true
    }

    /// Removes the edge between `a` and `b` in the symmetric relation `rel`
    /// from both ends. Returns whether there was one.
    ///
    /// `def` is `rel`'s definition, which is symmetric.
    fn unrelate_symmetric(&mut self, rel: RelationId, def: RelationDef, a: Id, b: Id) -> bool {
        if self.find_edge(rel, def, a, b).is_none() {
            return false;
        }
        self.log_removal(rel, def, a, b);
        self.remove_edge(rel, def, a, b);
        if a != b {
            self.remove_edge(rel, def, b, a);
        }
        self.relations[rel].stamp(self.tick);
        true
    }

    /// Removes the edge from `src` to `tgt` in `rel`. Returns whether there
    /// was one. In a symmetric relation, both ends lose it.
    ///
    /// `def` is `rel`'s definition.
    #[inline(always)]
    pub(crate) fn unrelate_def(&mut self, rel: RelationId, def: RelationDef, src: Id, tgt: Id) -> bool {
        if def.desc.symmetric {
            return self.unrelate_symmetric(rel, def, src, tgt);
        }

        if self.find_edge(rel, def, src, tgt).is_none() {
            return false;
        }

        self.log_removal(rel, def, src, tgt);
        self.remove_edge(rel, def, src, tgt);
        let record = &mut self.relations[rel];
        record.reverse.remove(tgt, src);
        record.stamp(self.tick);
        true
    }

    /// Whether any tracker tracks the edges of `rel`. Known when compiling to
    /// be false without the `trackers` feature.
    #[inline(always)]
    fn is_tracked(&self, rel: RelationId) -> bool {
        EdgeTrackers::ENABLED && self.relations[rel].trackers.any()
    }

    /// Logs the edge from `src` to `tgt` in `rel` as added.
    #[inline(always)]
    fn log_addition(&mut self, rel: RelationId, src: Id, tgt: Id) {
        if self.is_tracked(rel) {
            self.relations[rel].trackers.added(src, tgt);
        }
    }

    /// Logs the edge from `src` to `tgt` in `rel` as removed, if there is one.
    /// Called before it is, while its payload is in place.
    ///
    /// `def` is `rel`'s definition.
    #[inline(always)]
    fn log_removal(&mut self, rel: RelationId, def: RelationDef, src: Id, tgt: Id) {
        if self.is_tracked(rel)
            && let Some(edge) = self.find_edge(rel, def, src, tgt)
        {
            // SAFETY: `edge` is an edge of `rel`, in place until this returns.
            unsafe { self.relations[rel].trackers.removed(src, edge) };
        }
    }

    /// Calls `f` with the source of every edge of `rel` and the edge. In a
    /// symmetric relation, each edge is reached from both ends.
    #[cfg(feature = "trackers")]
    pub(crate) fn each_edge(&self, rel: RelationId, mut f: impl FnMut(Id, NonNull<u8>)) {
        let record = &self.relations[rel];
        if record.def.desc.targets == Arity::Many {
            for row in &record.forward.rows {
                let (first, len) = record.forward.records(row.span);
                for i in 0..len {
                    // SAFETY: the span holds `len` records from `first`.
                    f(row.id, unsafe { first.add(i * record.def.edge.size()) });
                }
            }
            return;
        }
        for a in self.archetypes.ids_from(0) {
            let archetype = &self.archetypes[a];
            if let Some(col) = archetype.column_index(record.component) {
                for (row, &id) in (0..).zip(archetype.ids()) {
                    // SAFETY: `row` is a row of the archetype.
                    f(id, unsafe { archetype.column(col).row(row) });
                }
            }
        }
    }

    /// `id`'s edges in `rel`, in the order they were added: the first, and
    /// how many. Dangling when there are none.
    ///
    /// `def` is `rel`'s definition.
    #[inline(always)]
    pub(crate) fn edges_def(&self, rel: RelationId, def: RelationDef, id: Id) -> (NonNull<u8>, usize) {
        let record = &self.relations[rel];
        match def.desc.targets {
            Arity::One => match self.component_ptr(record.component, id) {
                Some(e) => (e, 1),
                None => (def.edge.dangling_ptr(), 0),
            },
            Arity::Many => record.forward.get(id),
        }
    }

    /// The sources of `id`'s incoming edges in `rel`, in the order they
    /// were added.
    #[inline]
    pub(crate) fn sources(&self, rel: RelationId, id: Id) -> &[Id] {
        let (first, len) = self.relations[rel].reverse.get(id);
        // SAFETY: the reverse lists hold `len` ids from `first`, unchanged
        // while `self` is borrowed.
        unsafe { std::slice::from_raw_parts(first.cast().as_ptr(), len) }
    }

    /// The edge from `src` to `tgt` in `rel`.
    ///
    /// `def` is `rel`'s definition.
    #[inline(always)]
    pub(crate) fn find_edge(&self, rel: RelationId, def: RelationDef, src: Id, tgt: Id) -> Option<NonNull<u8>> {
        let record = &self.relations[rel];
        match def.desc.targets {
            Arity::One => self
                .component_ptr(record.component, src)
                // SAFETY: an edge starts with its target.
                .filter(|e| unsafe { e.cast::<Id>().read() } == tgt),
            Arity::Many => record.forward.find(src, tgt),
        }
    }

    /// The edge from `src` to `tgt` in `rel`, for writing its payload. With
    /// one target per source, the edge column is stamped.
    ///
    /// `def` is `rel`'s definition.
    #[inline(always)]
    pub(crate) fn find_edge_mut(&self, rel: RelationId, def: RelationDef, src: Id, tgt: Id) -> Option<NonNull<u8>> {
        let record = &self.relations[rel];
        match def.desc.targets {
            Arity::One => {
                let r = self.ids.row(src).ok()?;
                let archetype = &self.archetypes[r.archetype];
                let column = archetype.column(archetype.column_index(record.component)?);
                // SAFETY: `r.row` is a live row of the archetype.
                let e = unsafe { column.row(r.row) };
                // SAFETY: an edge starts with its target.
                if unsafe { e.cast::<Id>().read() } != tgt {
                    return None;
                }
                column.stamp(self.tick);
                Some(e)
            }
            Arity::Many => record.forward.find(src, tgt),
        }
    }

    /// The target of `id`'s edge in `rel`, which has one target per source.
    #[inline]
    fn target_of(&self, rel: RelationId, id: Id) -> Option<Id> {
        let e = self.component_ptr(self.relations[rel].component, id)?;
        // SAFETY: an edge starts with its target.
        Some(unsafe { e.cast::<Id>().read() })
    }

    /// Whether following `rel`'s edges from `from` reaches `to`.
    ///
    /// `def` is `rel`'s definition.
    #[inline(always)]
    fn reaches(&mut self, rel: RelationId, def: RelationDef, from: Id, to: Id) -> bool {
        match def.desc.targets {
            Arity::One => self.reaches_one(rel, from, to),
            Arity::Many => self.reaches_many(rel, from, to),
        }
    }

    /// Whether the chain of `rel`'s edges from `from` reaches `to`. `rel` has
    /// one target per source and no cycles.
    fn reaches_one(&self, rel: RelationId, from: Id, to: Id) -> bool {
        let mut at = from;
        while let Some(next) = self.target_of(rel, at) {
            if next == to {
                return true;
            }
            at = next;
        }
        false
    }

    /// Whether following `rel`'s edges from `from` reaches `to`. `rel` has
    /// many targets per source.
    fn reaches_many(&mut self, rel: RelationId, from: Id, to: Id) -> bool {
        let mut stack = mem::take(&mut self.scratch.stack);
        let mut seen = mem::take(&mut self.scratch.seen);
        stack.push(from);

        let forward = &self.relations[rel].forward;
        let mut found = false;
        'search: while let Some(at) = stack.pop() {
            for next in forward.ids(at) {
                if next == to {
                    found = true;
                    break 'search;
                }
                if seen.insert(next) {
                    stack.push(next);
                }
            }
        }

        stack.clear();
        seen.clear();
        self.scratch.stack = stack;
        self.scratch.seen = seen;
        found
    }

    /// Adds the edge from `src` to `tgt` in `R`, which `src` lacks, carrying
    /// `payload`. With one target per source, it replaces `src`'s edge. `src`
    /// is live.
    #[inline(always)]
    fn add_edge<R: Relation>(&mut self, src: Id, tgt: Id, payload: R::Payload) {
        let def = const { R::RELATION.def() };
        let edge = Edge { target: tgt, payload };
        let record = &mut self.relations[R::RELATION.id()];
        let set = self.components[record.component].single;

        if def.desc.targets == Arity::Many {
            let first = record.forward.len(src) == 0;
            // SAFETY: the forward lists of `R` hold `Edge<R::Payload>`s, and
            // the record pushed is one of `src`'s, written here.
            unsafe { record.forward.push(src).cast::<Edge<R::Payload>>().write(edge) };
            if first {
                let r = self.ids.row(src).expect("`src` is live");
                // SAFETY: `r` is live, and the set holds only the relation's
                // tag.
                unsafe { self.write_at(r, set, ()) };
            }
            return;
        }

        let r = self.ids.row(src).expect("`src` is live");
        // SAFETY: `r` is live, and the set holds only the relation's edge,
        // which `EdgeValue` writes.
        unsafe { self.write_at(r, set, EdgeValue(edge)) };
    }

    /// Removes the edge from `src` to `tgt`, which exists, from `src`'s side
    /// only.
    ///
    /// `def` is `rel`'s definition.
    fn remove_edge(&mut self, rel: RelationId, def: RelationDef, src: Id, tgt: Id) {
        let Ok(r) = self.ids.row(src) else { return };
        let record = &mut self.relations[rel];
        let component = record.component;
        let set = self.components[component].single;

        let last = match def.desc.targets {
            Arity::One => true,
            Arity::Many => {
                record.forward.remove(src, tgt);
                record.forward.len(src) == 0
            }
        };
        if last {
            // A record leaving a hierarchy becomes a root, at depth 0, and
            // its descendants rise by its old depth.
            let depth = self.archetypes[r.archetype].depth(component);
            self.remove_at(r, set);
            if def.desc.hierarchy {
                self.shift_descendants(rel, src, -i64::from(depth));
            }
        }
    }

    /// Adds the edge from `src` to `tgt` in the hierarchy `R`, replacing
    /// `src`'s edge, and moves `src` to its parent's depth plus one, and its
    /// descendants with it. `src` is live.
    fn add_hierarchy_edge<R: Relation>(&mut self, src: Id, tgt: Id, payload: R::Payload) {
        let rel = R::RELATION.id();
        let component = self.relations[rel].component;
        let r = self.ids.row(src).expect("`src` is live");
        let old = self.archetypes[r.archetype].depth(component);
        let depth = self.depth_of(component, tgt) + 1;
        let member = self.archetypes[r.archetype].has_component(component);
        let value = EdgeValue(Edge { target: tgt, payload });

        let Self { ids, components, sets, archetypes, transitions, tick, .. } = self;
        let set = components[component].single;
        if member {
            // A member moves whole to its new depth, then takes its new edge
            // in place.
            let mut r = r;
            if depth != old {
                let t = transitions.depth(r.archetype, set, depth, archetypes, sets, components);
                // SAFETY: `r` is live, and `t` was built for its archetype and
                // writes nothing.
                unsafe { archetypes.insert_row(ids, r, t, (), *tick) };
                r = ids.row(src).expect("`src` is live");
            }
            let t = transitions.insert(r.archetype, set, archetypes, sets, components);
            // SAFETY: `r` is live, `t` was built for its archetype and the
            // set holding only the edge, which `value` writes.
            unsafe { archetypes.insert_row(ids, r, t, value, *tick) };
        } else {
            let t = transitions.depth(r.archetype, set, depth, archetypes, sets, components);
            // SAFETY: `r` is live, and `t` was built for its archetype and
            // writes the edge, which `value` holds.
            unsafe { archetypes.insert_row(ids, r, t, value, *tick) };
        }

        if depth != old {
            self.shift_descendants(rel, src, i64::from(depth) - i64::from(old));
        }
    }

    /// Moves every descendant of `id` in the hierarchy `rel` by `delta`
    /// levels, parents first, keeping their edges.
    fn shift_descendants(&mut self, rel: RelationId, id: Id, delta: i64) {
        let component = self.relations[rel].component;
        let mut queue = mem::take(&mut self.scratch.stack);
        queue.extend_from_slice(self.sources(rel, id));

        let mut next = 0;
        while next < queue.len() {
            let x = queue[next];
            next += 1;
            let (first, len) = self.relations[rel].reverse.get(x);
            // SAFETY: the reverse lists hold `len` ids from `first`.
            queue.extend_from_slice(unsafe { std::slice::from_raw_parts(first.cast().as_ptr(), len) });

            let r = self.ids.row(x).expect("a descendant is live");
            let depth = i64::from(self.archetypes[r.archetype].depth(component)) + delta;
            let depth = u32::try_from(depth).expect("a descendant's depth stays at least 1");
            let Self { ids, components, sets, archetypes, transitions, tick, .. } = self;
            let set = components[component].single;
            let t = transitions.depth(r.archetype, set, depth, archetypes, sets, components);
            // SAFETY: `r` is live, and `t` was built for its archetype and
            // writes nothing.
            unsafe { archetypes.insert_row(ids, r, t, (), *tick) };
        }

        queue.clear();
        self.scratch.stack = queue;
    }

    /// `id`'s depth in the hierarchy whose edge component is `edge`: 0 when
    /// it is a root or not live.
    #[inline]
    pub(crate) fn depth_of(&self, edge: ComponentId, id: Id) -> u32 {
        match self.ids.row(id) {
            Ok(r) => self.archetypes[r.archetype].depth(edge),
            Err(_) => 0,
        }
    }

    /// Removes every edge from and to `id`, which is live and about to be
    /// deleted. Sources deleted with their target are pushed to `doomed`; in a
    /// symmetric relation, those are the other ends of `id`'s edges.
    ///
    /// Edges from `id` are in the relations its archetype lists, which its
    /// row keeps until it is destroyed. Edges to `id` can be in any relation
    /// that is not symmetric, and only when `target`, the id's `TARGET` flag.
    pub(crate) fn clear_edges(&mut self, id: Id, target: bool, doomed: &mut Vec<Id>) {
        let mut ids = mem::take(&mut self.scratch.ids);

        if target {
            for rel in self.relations.ids_from(0) {
                self.clear_relation(rel, id, true, &mut ids, doomed);
            }
        } else {
            let archetype = self.ids.row(id).expect("`id` is live").archetype;
            for k in 0..self.archetypes[archetype].relations.len() {
                let rel = self.archetypes[archetype].relations[k];
                self.clear_relation(rel, id, false, &mut ids, doomed);
            }
        }

        self.scratch.ids = ids;
    }

    /// Removes every edge from and, when `target`, to `id` in `rel`, as
    /// `clear_edges` does; `ids` is scratch space.
    fn clear_relation(&mut self, rel: RelationId, id: Id, target: bool, ids: &mut Vec<Id>, doomed: &mut Vec<Id>) {
        let def = self.relations[rel].def;
        let (first, len) = self.edges_def(rel, def, id);
        let size = def.edge.size();

        ids.clear();
        // SAFETY: each of the `len` edges starts with its target.
        ids.extend((0..len).map(|i| unsafe { first.add(i * size).cast::<Id>().read() }));
        if self.is_tracked(rel) {
            for (i, &t) in ids.iter().enumerate() {
                // In a symmetric relation, an edge whose other end is gone was
                // logged when that end was cleared.
                if !def.desc.symmetric || self.ids.is_alive(t) {
                    // SAFETY: edge `i` of the `len` from `first`, all in place
                    // until they are cleared below.
                    unsafe { self.relations[rel].trackers.removed(id, first.add(i * size)) };
                }
            }
        }
        let record = &mut self.relations[rel];
        record.forward.clear(id);

        if def.desc.symmetric {
            ids.retain(|&t| t != id);
            if len > 0 {
                record.stamp(self.tick);
            }
        } else {
            for &t in ids.iter() {
                record.reverse.remove(t, id);
            }
            ids.clear();
            if target {
                ids.extend_from_slice(self.sources(rel, id));
                self.relations[rel].reverse.clear(id);
            }
            if (len > 0) || !ids.is_empty() {
                self.relations[rel].stamp(self.tick);
            }
        }

        match def.desc.on_target_delete {
            OnDelete::Remove => {
                for &s in ids.iter() {
                    if !def.desc.symmetric {
                        self.log_removal(rel, def, s, id);
                    }
                    self.remove_edge(rel, def, s, id);
                }
            }
            OnDelete::Delete => doomed.extend_from_slice(ids),
        }
    }

    /// Relation `R`.
    #[inline]
    pub fn relation<R: Relation>(&self) -> RelRef<'_, R> {
        // SAFETY: `self` is borrowed for as long as the result, so nothing
        // writes `R`.
        unsafe { RelRef::new(self) }
    }

    /// Relation `R`, with writable payloads.
    #[inline]
    pub fn relation_mut<R: Relation>(&mut self) -> RelMut<'_, R> {
        const { assert_not_symmetric::<R>() };
        // SAFETY: `self` is borrowed uniquely for as long as the result.
        unsafe { RelMut::new(self) }
    }
}

/// Fails compilation where `R` is symmetric, whose payloads are written only
/// whole, to both ends, by `relate` and `set_payload`.
pub(crate) const fn assert_not_symmetric<R: Relation>() {
    assert!(!R::RELATION.def().desc.symmetric, "a symmetric relation's payloads are written with `set_payload`");
}

/// Fails compilation where `R` gives a record more than one parent: with
/// many targets per source, or symmetric.
const fn assert_parented<R: Relation>() {
    assert!(
        matches!(R::RELATION.def().desc.targets, Arity::One) && !R::RELATION.def().desc.symmetric,
        "parents and children take a relation with one target per source that is not symmetric"
    );
}

/// Fails compilation where following `R`'s parents may never end: with more
/// than one parent per record, or with cycles allowed.
const fn assert_acyclic<R: Relation>() {
    assert_parented::<R>();
    assert!(
        matches!(R::RELATION.def().desc.cycles, Cycles::Forbidden),
        "ancestors and descendants take a relation that forbids cycles"
    );
}

/// Fails compilation where `R` is not a hierarchy.
const fn assert_hierarchy<R: Relation>() {
    assert!(R::RELATION.def().desc.hierarchy, "depth takes a hierarchy");
}

/// Fails compilation where `R` is symmetric, whose sources are its edges'
/// targets.
const fn assert_has_sources<R: Relation>() {
    assert!(!R::RELATION.def().desc.symmetric, "a symmetric relation's sources are its edges' targets; use `edges`");
}

/// Relation `R`, read-only.
pub struct RelRef<'a, R> {
    db: &'a Database,
    rel: RelationId,
    marker: PhantomData<fn() -> R>,
}

impl<R> Clone for RelRef<'_, R> {
    #[inline(always)]
    fn clone(&self) -> Self {
        *self
    }
}

impl<R> Copy for RelRef<'_, R> {}

impl<'a, R: Relation> RelRef<'a, R> {
    /// # Safety
    /// Nothing writes `R`'s edges while the result lives.
    #[inline(always)]
    pub(crate) unsafe fn new(db: &'a Database) -> Self {
        Self { db, rel: R::RELATION.id(), marker: PhantomData }
    }

    /// `id`'s edges, in the order they were added.
    #[inline]
    pub fn edges(&self, id: Id) -> &'a [Edge<R::Payload>] {
        let def = const { R::RELATION.def() };
        let (first, len) = self.db.edges_def(self.rel, def, id);
        // SAFETY: the edges are `Edge<R::Payload>`s, laid out as `R`'s edge
        // shape lays them out, and nothing writes them while `'a` lasts.
        unsafe { std::slice::from_raw_parts(first.cast().as_ptr(), len) }
    }

    /// The sources of `id`'s incoming edges, in the order they were added.
    #[inline]
    pub fn sources(&self, id: Id) -> &'a [Id] {
        const { assert_has_sources::<R>() };
        self.db.sources(self.rel, id)
    }

    /// The payload of the edge from `src` to `tgt`.
    #[inline]
    pub fn payload(&self, src: Id, tgt: Id) -> Option<&'a R::Payload> {
        let def = const { R::RELATION.def() };
        let e = self.db.find_edge(self.rel, def, src, tgt)?;
        // SAFETY: the edge is an `Edge<R::Payload>`, and nothing writes it
        // while `'a` lasts.
        Some(unsafe { &e.cast::<Edge<R::Payload>>().as_ref().payload })
    }

    /// `id`'s parent: the target of its edge. `R` has one target per source
    /// and is not symmetric.
    #[inline]
    pub fn parent(&self, id: Id) -> Option<Id> {
        const { assert_parented::<R>() };
        self.edges(id).first().map(Edge::target)
    }

    /// `id`'s children: the sources of its incoming edges, in the order they
    /// were added. `R` has one target per source and is not symmetric.
    #[inline]
    pub fn children(&self, id: Id) -> &'a [Id] {
        const { assert_parented::<R>() };
        self.db.sources(self.rel, id)
    }

    /// `id`'s parent, its parent's parent, and so on to its root. `R` has one
    /// target per source, is not symmetric, and forbids cycles.
    #[inline]
    pub fn ancestors(&self, id: Id) -> Ancestors<'a, R> {
        const { assert_acyclic::<R>() };
        Ancestors { rel: *self, at: self.parent(id) }
    }

    /// `id`'s descendants, breadth first, so each comes after its parent.
    /// `R` has one target per source, is not symmetric, and forbids cycles.
    #[inline]
    pub fn descendants(&self, id: Id) -> Descendants<'a, R> {
        const { assert_acyclic::<R>() };
        Descendants { rel: *self, queue: self.children(id).to_vec(), next: 0 }
    }

    /// `id`'s depth: how many edges lead from it to its root, 0 for a root.
    /// `None` when `id` is not live. `R` is a hierarchy.
    #[inline]
    pub fn depth(&self, id: Id) -> Option<u32> {
        const { assert_hierarchy::<R>() };
        let r = self.db.ids.row(id).ok()?;
        let edge = self.db.relations[self.rel].component;
        Some(self.db.archetypes[r.archetype].depth(edge))
    }
}

/// A record's ancestors in `R`, nearest first.
pub struct Ancestors<'a, R> {
    rel: RelRef<'a, R>,
    at: Option<Id>,
}

impl<R: Relation> Iterator for Ancestors<'_, R> {
    type Item = Id;

    #[inline]
    fn next(&mut self) -> Option<Id> {
        let at = self.at?;
        self.at = self.rel.parent(at);
        Some(at)
    }
}

/// A record's descendants in `R`, breadth first.
pub struct Descendants<'a, R> {
    rel: RelRef<'a, R>,
    /// Descendants found so far; those from `next` on are still to yield.
    queue: Vec<Id>,
    next: usize,
}

impl<R: Relation> Iterator for Descendants<'_, R> {
    type Item = Id;

    #[inline]
    fn next(&mut self) -> Option<Id> {
        let at = *self.queue.get(self.next)?;
        self.next += 1;
        self.queue.extend_from_slice(self.rel.children(at));
        Some(at)
    }
}

/// Relation `R`, with writable payloads.
pub struct RelMut<'a, R> {
    inner: RelRef<'a, R>,
}

impl<'a, R: Relation> RelMut<'a, R> {
    /// # Safety
    /// Nothing else accesses `R`'s edges while the result lives.
    #[inline(always)]
    pub(crate) unsafe fn new(db: &'a Database) -> Self {
        db.relations[R::RELATION.id()].stamp(db.tick);
        Self {
            // SAFETY: forwarded from the caller.
            inner: unsafe { RelRef::new(db) },
        }
    }

    /// `id`'s edges, in the order they were added.
    #[inline]
    pub fn edges(&self, id: Id) -> &[Edge<R::Payload>] {
        self.inner.edges(id)
    }

    /// The sources of `id`'s incoming edges, in the order they were added.
    /// `R` is not symmetric; a symmetric relation's sources are its edges'
    /// targets.
    #[inline]
    pub fn sources(&self, id: Id) -> &[Id] {
        self.inner.sources(id)
    }

    /// The payload of the edge from `src` to `tgt`.
    #[inline]
    pub fn payload(&self, src: Id, tgt: Id) -> Option<&R::Payload> {
        self.inner.payload(src, tgt)
    }

    /// `id`'s parent, as [`RelRef::parent`].
    #[inline]
    pub fn parent(&self, id: Id) -> Option<Id> {
        self.inner.parent(id)
    }

    /// `id`'s children, as [`RelRef::children`].
    #[inline]
    pub fn children(&self, id: Id) -> &[Id] {
        self.inner.children(id)
    }

    /// `id`'s ancestors, as [`RelRef::ancestors`].
    #[inline]
    pub fn ancestors(&self, id: Id) -> Ancestors<'_, R> {
        self.inner.ancestors(id)
    }

    /// `id`'s descendants, as [`RelRef::descendants`].
    #[inline]
    pub fn descendants(&self, id: Id) -> Descendants<'_, R> {
        self.inner.descendants(id)
    }

    /// `id`'s depth, as [`RelRef::depth`].
    #[inline]
    pub fn depth(&self, id: Id) -> Option<u32> {
        self.inner.depth(id)
    }

    /// The payload of the edge from `src` to `tgt`, writable.
    #[inline]
    pub fn payload_mut(&mut self, src: Id, tgt: Id) -> Option<&mut R::Payload> {
        let def = const { R::RELATION.def() };
        let e = self.inner.db.find_edge_mut(self.inner.rel, def, src, tgt)?;
        // SAFETY: the edge is an `Edge<R::Payload>`, nothing else accesses it,
        // and `self` is borrowed uniquely while the payload lives.
        Some(unsafe { &mut e.cast::<Edge<R::Payload>>().as_mut().payload })
    }
}

/// The edges of one source in a relation with many targets per source,
/// with writable payloads. Targets are read-only, since relating alone
/// writes them.
pub struct EdgesMut<'a, P> {
    edges: &'a mut [Edge<P>],
}

impl<'a, P> EdgesMut<'a, P> {
    /// The edges, in the order they were added.
    #[inline]
    pub fn edges(&self) -> &[Edge<P>] {
        self.edges
    }

    /// How many edges there are.
    #[inline]
    pub fn len(&self) -> usize {
        self.edges.len()
    }

    /// Whether there are no edges.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.edges.is_empty()
    }

    /// The payload of the edge to `tgt`, writable.
    #[inline]
    pub fn payload_mut(&mut self, tgt: Id) -> Option<&mut P> {
        self.edges.iter_mut().find(|e| e.target == tgt).map(|e| &mut e.payload)
    }

    /// Each edge's target and writable payload, in the order they were
    /// added.
    #[inline]
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (Id, &mut P)> {
        self.edges.iter_mut().map(|e| (e.target, &mut e.payload))
    }
}

/// The forward lists of a relation with many targets per source, held by
/// one query run. Each row is a source with edges.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct ListStore(NonNull<Lists>);

impl ListStore {
    /// The forward lists of `R`, which has many targets per source.
    #[inline(always)]
    pub fn of<R: Relation>(db: &Database) -> Self {
        const { assert!(matches!(R::RELATION.def().desc.targets, Arity::Many)) };
        Self(NonNull::from(&db.relations[R::RELATION.id()].forward))
    }

    /// The tick of the last write to `R`.
    #[inline(always)]
    pub fn written<R: Relation>(db: &Database) -> u64 {
        db.relations[R::RELATION.id()].written()
    }

    /// Records a write to `R` at the database's tick.
    #[inline(always)]
    pub fn stamp<R: Relation>(db: &Database) {
        db.relations[R::RELATION.id()].stamp(db.tick);
    }

    /// The row of `id`'s edges.
    ///
    /// # Safety
    /// The lists are valid.
    #[inline(always)]
    pub unsafe fn find(self, id: Id) -> Option<u32> {
        // SAFETY: the caller guarantees the lists are valid.
        unsafe { self.0.as_ref() }.slot(id)
    }

    /// The edges at row `slot`.
    ///
    /// # Safety
    /// The lists are valid for `'a` and unchanged while it lasts, `slot` is
    /// one of their rows, and their records are `Edge<P>`s.
    #[inline(always)]
    pub unsafe fn edges<'a, P>(self, slot: u32) -> &'a [Edge<P>] {
        // SAFETY: the caller guarantees the lists are valid and `slot` is a
        // row.
        let (first, len) = unsafe { self.0.as_ref().at(slot) };
        // SAFETY: the row's records are `len` contiguous `Edge<P>`s, valid
        // for `'a`.
        unsafe { std::slice::from_raw_parts(first.cast().as_ptr(), len) }
    }

    /// The edges at row `slot`, with writable payloads.
    ///
    /// # Safety
    /// As [`ListStore::edges`], and nothing else accesses the row's edges
    /// while the result lives.
    #[inline(always)]
    pub unsafe fn edges_mut<'a, P>(self, slot: u32) -> EdgesMut<'a, P> {
        // SAFETY: the caller guarantees the lists are valid and `slot` is a
        // row.
        let (first, len) = unsafe { self.0.as_ref().at(slot) };
        EdgesMut {
            // SAFETY: the row's records are `len` contiguous `Edge<P>`s,
            // valid for `'a`, and the caller guarantees exclusive access.
            edges: unsafe { std::slice::from_raw_parts_mut(first.cast().as_ptr(), len) },
        }
    }

    /// How many rows the lists hold, numbered from 0.
    ///
    /// # Safety
    /// The lists are valid.
    #[inline(always)]
    pub unsafe fn row_count(self) -> usize {
        // SAFETY: the caller guarantees the lists are valid.
        unsafe { self.0.as_ref() }.rows.len()
    }

    /// The source and row of row `index`.
    ///
    /// # Safety
    /// The lists are valid, and `index` is less than their `len`.
    #[inline(always)]
    pub unsafe fn row_at(self, index: usize) -> (Id, u32) {
        // SAFETY: the caller guarantees the lists are valid and `index` is a
        // row.
        let row = unsafe { self.0.as_ref().rows.get_unchecked(index) };
        (row.id, index as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "relation lists overflow")]
    fn a_span_past_u32_records_panics() {
        Lists::new(Layout::new::<Id>()).alloc(32);
    }

    /// The records of `lists` for `src`, as edges carrying a `u16`.
    fn records(lists: &Lists, src: Id) -> Vec<(Id, u16)> {
        let (first, len) = lists.get(src);
        // SAFETY: the lists hold `len` contiguous `Edge<u16>`s from `first`.
        let edges = unsafe { std::slice::from_raw_parts(first.cast::<Edge<u16>>().as_ptr(), len) };
        edges.iter().map(|e| (e.target, e.payload)).collect()
    }

    #[test]
    fn lists_match_a_model_through_pushes_removals_and_clears() {
        use std::collections::HashMap;

        let id = |index: u32| Id::new(index, std::num::NonZeroU32::MIN);
        let mut lists = Lists::new(Layout::new::<Edge<u16>>());
        let mut model: HashMap<Id, Vec<(Id, u16)>> = HashMap::new();
        let mut rng = 0x9E37_79B9_7F4A_7C15_u64;
        let mut longest = 0;

        for step in 0..3_000u32 {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            let src = id((rng % 8) as u32);
            let list = model.entry(src).or_default();

            match (rng >> 8) % 10 {
                0..=5 => {
                    let target = id(100 + (((rng >> 16) % 40) as u32));
                    let payload = step as u16;
                    // SAFETY: the record is `src`'s new, uninitialized edge.
                    unsafe {
                        lists.push(src).cast::<Edge<u16>>().write(Edge { target, payload });
                    }
                    list.push((target, payload));
                    longest = longest.max(list.len());
                }
                6..=8 => {
                    if !list.is_empty() {
                        let (target, _) = list[((rng >> 24) as usize) % list.len()];
                        let first = list.iter().position(|&(t, _)| t == target).unwrap();
                        let _ = list.remove(first);
                        assert!(lists.remove(src, target));
                    }
                }
                _ => {
                    list.clear();
                    lists.clear(src);
                }
            }

            let mut rows = 0;
            for (&src, list) in &model {
                assert_eq!(&records(&lists, src), list, "step {step}");
                assert_eq!(lists.slot(src).is_some(), !list.is_empty());
                rows += usize::from(!list.is_empty());
            }
            assert_eq!(lists.rows.len(), rows);
            for (slot, row) in lists.rows.iter().enumerate() {
                assert_eq!(lists.slot(row.id), Some(slot as u32));
                // SAFETY: `slot` is a row.
                let (first, len) = unsafe { lists.at(slot as u32) };
                assert_eq!((first, len), lists.get(row.id));
            }
        }
        assert!(longest > 8, "lists grow through several capacities");
    }
}
