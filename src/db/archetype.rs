use std::ptr::NonNull;

use ahash::RandomState;
use hashbrown::HashTable;

use crate::{
    db::{
        component::{ComponentId, ComponentRecord},
        notes::{Note, Trackers},
        relation::RelationId,
        set::{RowSource, SetId, Sets},
        signature::Signature,
    },
    id::{
        Id,
        allocator::{IdAllocator, IdRecord},
    },
    macros::declare_id,
    memory::{Column, RowLayout, TableData},
    utils::{IdVec, NonMaxU32},
};

declare_id!(ArchetypeId, "A");

/// The depth of an archetype's rows in each hierarchy they belong to, keyed
/// by the hierarchy's edge component and sorted by it. A row in a hierarchy
/// whose edge component is in the archetype has the entry's depth; a row
/// without the edge component is a root, at depth 0, and has no entry.
pub(crate) type Depths = Box<[(ComponentId, u32)]>;

/// The rows of every id holding exactly one set of components, at one depth
/// in each hierarchy they belong to.
pub struct Archetype {
    /// Every component the rows hold, tags included. With `depths`, the
    /// archetype's identity.
    pub(crate) sig: Signature,
    /// The rows' depth in each hierarchy whose edge component is in `sig`.
    pub(crate) depths: Depths,
    /// The components with a column, sorted. Column `i` stores `cols[i]`.
    pub(crate) cols: Box<[ComponentId]>,
    /// The relations whose edge or tag is in `sig`, sorted: those every row
    /// has edges from.
    pub(crate) relations: Box<[RelationId]>,
    pub(crate) data: TableData,
    /// The logs that deleting one of the rows' ids writes to.
    #[cfg_attr(not(feature = "trackers"), expect(dead_code))]
    pub(crate) deleted: Note,
}

impl Archetype {
    fn new(sig: Signature, depths: Depths, components: &IdVec<ComponentId, ComponentRecord>) -> Self {
        let (cols, columns): (Vec<_>, Vec<_>) =
            sig.iter().filter_map(|&c| Some((c, Column::new(RowLayout::new(components[c].def.layout())?)))).unzip();
        let mut relations: Vec<RelationId> = sig.iter().filter_map(|&c| components[c].relation).collect();
        relations.sort_unstable();

        Self {
            sig,
            depths,
            cols: cols.into(),
            relations: relations.into(),
            data: TableData::new(columns.into()),
            deleted: Note::unknown(),
        }
    }

    /// The rows' depth in the hierarchy whose edge component is `edge`: 0
    /// when they are not in it.
    #[inline]
    pub(crate) fn depth(&self, edge: ComponentId) -> u32 {
        self.depths.binary_search_by_key(&edge, |&(c, _)| c).map_or(0, |i| self.depths[i].1)
    }

    #[inline(always)]
    pub(crate) fn num_rows(&self) -> u32 {
        self.data.len()
    }

    #[inline(always)]
    pub(crate) fn ids(&self) -> &[Id] {
        self.data.ids()
    }

    #[inline]
    pub(crate) fn has_component(&self, c: ComponentId) -> bool {
        self.sig.has_id(&c)
    }

    /// The column storing `c`, if the archetype has one.
    #[inline]
    pub(crate) fn column_index(&self, c: ComponentId) -> Option<u32> {
        self.cols.binary_search(&c).ok().map(|i| i as u32)
    }

    #[inline(always)]
    pub(crate) fn column(&self, col: u32) -> &Column {
        self.data.column(col)
    }

    #[inline(always)]
    pub(crate) fn column_ptr(&self, col: u32) -> NonNull<u8> {
        self.data.column(col).data.ptr()
    }
}

/// The archetypes of one database. Archetypes are never removed.
pub(crate) struct Archetypes {
    list: IdVec<ArchetypeId, Archetype>,
    /// Every archetype, found by its signature and depths. Each entry is
    /// hashed from both with `hasher`.
    by_sig: HashTable<ArchetypeId>,
    hasher: RandomState,
    /// The logs that creating an id with no components writes to.
    empty: Note,
    pub(crate) trackers: Trackers,
}

impl Archetypes {
    /// The archetype with no components, holding every id without one. It is
    /// the first archetype.
    pub(crate) const ROOT: ArchetypeId = ArchetypeId::from_raw(0).unwrap();

    pub(crate) fn new() -> Self {
        let mut archetypes = Self {
            list: IdVec::default(),
            by_sig: HashTable::new(),
            hasher: RandomState::new(),
            empty: Note::unknown(),
            trackers: Trackers::new(),
        };
        archetypes.insert(Archetype {
            sig: Signature::from([]),
            depths: Box::new([]),
            cols: Box::new([]),
            relations: Box::new([]),
            data: TableData::new(Box::new([])),
            deleted: Note::unknown(),
        });
        archetypes
    }

    /// Every archetype id from `start` on, ascending.
    #[inline]
    pub(crate) fn ids_from(&self, start: usize) -> impl Iterator<Item = ArchetypeId> + use<> {
        self.list.ids_from(start)
    }

    /// The archetype with signature `sig` and depths `depths`, created if it
    /// doesn't exist.
    fn get_or_create(
        &mut self,
        sig: Signature,
        depths: Depths,
        components: &IdVec<ComponentId, ComponentRecord>,
    ) -> ArchetypeId {
        let hash = self.hasher.hash_one((&*sig, &*depths));
        let list = &self.list;
        match self.by_sig.find(hash, |&a| (list[a].sig == sig) && (list[a].depths == depths)) {
            Some(&id) => id,
            None => self.insert(Archetype::new(sig, depths, components)),
        }
    }

    /// Adds `archetype`, whose signature and depths are not yet an
    /// archetype's.
    fn insert(&mut self, archetype: Archetype) -> ArchetypeId {
        let hash = self.hasher.hash_one((&*archetype.sig, &*archetype.depths));
        let id = self.list.push(archetype).expect("too many archetypes");
        let (list, hasher) = (&self.list, &self.hasher);
        self.by_sig.insert_unique(hash, id, |&a| hasher.hash_one((&*list[a].sig, &*list[a].depths)));
        id
    }

    /// Writes `values` into the row at `r` through `t`, moving the row to
    /// `t.dst` when that is another archetype.
    ///
    /// # Safety
    /// - `r` is live.
    /// - `t` was built for `r.archetype` and the set `values` writes.
    #[inline]
    pub(crate) unsafe fn insert_row(
        &mut self,
        ids: &mut IdAllocator,
        r: IdRecord,
        t: &InsertTransition,
        values: impl RowSource,
        tick: u64,
    ) {
        if t.dst == r.archetype {
            let data = &mut self.list[r.archetype].data;
            // SAFETY: `r.row` is live, and `t.writes` holds the column of
            // each field of the set with a column, in field order.
            unsafe { values.write(data, &t.writes, r.row) };
            data.stamp(&t.writes, tick);
            return;
        }

        self.trackers.moved(&t.note, &self.list, r.archetype, t.dst, r.row);
        let (src, dst) = self.list.get_2_mut(r.archetype, t.dst);
        // SAFETY: `t.moves` pairs columns holding the same component, and
        // with `t.writes` covers every column of `dst`.
        let row = unsafe { move_row(ids, r, src, dst, t.dst, &t.moves, tick) };
        // SAFETY: `row` is within capacity, and `t.writes` is as above.
        unsafe { values.write(&mut dst.data, &t.writes, row) };
        dst.data.stamp(&t.writes, tick);
    }

    /// Moves the row at `r` through `t`, carrying the components it keeps.
    ///
    /// # Safety
    /// - `r` is live.
    /// - `t` was built for `r.archetype`.
    #[inline]
    pub(crate) unsafe fn remove_row(&mut self, ids: &mut IdAllocator, r: IdRecord, t: &RemoveTransition, tick: u64) {
        if t.dst == r.archetype {
            return;
        }
        self.trackers.moved(&t.note, &self.list, r.archetype, t.dst, r.row);
        let (src, dst) = self.list.get_2_mut(r.archetype, t.dst);
        // SAFETY: `t.moves` pairs columns holding the same component, and
        // covers every column of `dst`.
        unsafe { move_row(ids, r, src, dst, t.dst, &t.moves, tick) };
    }

    /// Removes the row at `r`, moving the archetype's last row into its
    /// place.
    pub(crate) fn delete_row(&mut self, ids: &mut IdAllocator, r: IdRecord, tick: u64) {
        self.trackers.deleted(&self.list, r.archetype, r.row);
        if let Some(moved) = self.list[r.archetype].data.swap_remove_row(r.row, tick) {
            ids.set_location(moved, r);
        }
    }

    /// The destination of `t`, a transition out of the root archetype, for
    /// rows of ids created there, which are logged when the result is dropped.
    #[inline(always)]
    pub(crate) fn create_in<'a>(&'a mut self, t: &'a InsertTransition) -> Created<'a> {
        let dst = &mut self.list[t.dst];
        Created { first: dst.num_rows(), dst, note: &t.note, trackers: &mut self.trackers }
    }

    /// Has the note of every deletion, and of creating an empty id, worked
    /// out again.
    #[cfg(feature = "trackers")]
    pub(crate) fn forget_notes(&mut self) {
        self.empty.forget();
        for id in self.list.ids_from(0) {
            self.list[id].deleted.forget();
        }
    }

    /// Appends a row for `id` to the root archetype.
    #[inline]
    pub(crate) fn push_root(&mut self, id: Id, tick: u64) -> IdRecord {
        let root = &mut self.list[Self::ROOT];
        root.data.reserve(1);
        // SAFETY: one row is reserved, and the root archetype has no columns.
        let row = unsafe { root.data.push_row(id, tick) };
        self.trackers.created(&self.empty, root, row);
        IdRecord { archetype: Self::ROOT, row }
    }
}

/// An archetype ids are being created in, from [`Archetypes::create_in`]. The
/// rows added through it are logged when it is dropped, so they are logged
/// even if creating the rest panics.
pub(crate) struct Created<'a> {
    pub(crate) dst: &'a mut Archetype,
    /// The first row added through it.
    first: u32,
    note: &'a Note,
    trackers: &'a mut Trackers,
}

impl Drop for Created<'_> {
    #[inline(always)]
    fn drop(&mut self) {
        self.trackers.created(self.note, self.dst, self.first);
    }
}

impl std::ops::Index<ArchetypeId> for Archetypes {
    type Output = Archetype;

    #[inline(always)]
    fn index(&self, id: ArchetypeId) -> &Archetype {
        &self.list[id]
    }
}

impl std::ops::IndexMut<ArchetypeId> for Archetypes {
    #[inline(always)]
    fn index_mut(&mut self, id: ArchetypeId) -> &mut Archetype {
        &mut self.list[id]
    }
}

/// Moves the row at `r` from `src` to `dst`, archetype `dst_id`, at `tick`,
/// copying the `[source, destination]` column pairs of `moves`. Returns the
/// new row, whose other columns are uninitialized.
///
/// # Safety
/// - `r` is live, and `src` is its archetype.
/// - Each pair of `moves` names columns holding the same component.
/// - Every column of `dst` outside `moves` is written before it is read.
#[inline]
unsafe fn move_row(
    ids: &mut IdAllocator,
    r: IdRecord,
    src: &mut Archetype,
    dst: &mut Archetype,
    dst_id: ArchetypeId,
    moves: &[[u32; 2]],
    tick: u64,
) -> u32 {
    let id = src.data.id(r.row);
    dst.data.reserve(1);
    // SAFETY: one row is reserved, and the caller writes every column not
    // moved below.
    let row = unsafe { dst.data.push_row(id, tick) };

    for &[s, d] in moves {
        let (s, d) = (src.column(s), dst.column(d));
        // SAFETY: both columns hold the same component, `r.row` is live in
        // `s`, and `row` is within `d`'s capacity.
        unsafe { s.data.copy_rows(s.layout.size(), r.row, &d.data, row, 1) };
    }

    if let Some(moved) = src.data.swap_remove_row(r.row, tick) {
        ids.set_location(moved, r);
    }
    ids.set_location(id, IdRecord { archetype: dst_id, row });
    row
}

/// The transition taken by writing one set into one archetype.
pub(crate) struct InsertTransition {
    /// The archetype the row ends in. Equal to the source archetype when the
    /// row already holds every component of the set.
    pub(crate) dst: ArchetypeId,
    /// The column of `dst` of each component of the set with a column, in
    /// field order.
    pub(crate) writes: Box<[u32]>,
    /// The `[source, destination]` column pairs carried across. Empty when
    /// `dst` is the source archetype.
    pub(crate) moves: Box<[[u32; 2]]>,
    /// The logs the move writes to.
    note: Note,
}

/// The transition taken by removing one set from one archetype.
pub(crate) struct RemoveTransition {
    /// The archetype the row ends in. Equal to the source archetype when the
    /// row holds none of the set.
    pub(crate) dst: ArchetypeId,
    /// The `[source, destination]` column pairs the row keeps.
    pub(crate) moves: Box<[[u32; 2]]>,
    /// The logs the move writes to.
    note: Note,
}

/// The transition taken by moving a row to another depth in a hierarchy.
pub(crate) struct DepthTransition {
    src: ArchetypeId,
    /// The set holding only the hierarchy's edge component.
    set: SetId,
    depth: u32,
    /// Writes the edge when `src` lacks it, joining the hierarchy; otherwise
    /// its `writes` is empty and its `moves` carry every column.
    pub(crate) inner: InsertTransition,
}

/// Transitions of one kind, each built for an archetype and a set on first
/// use. Archetype and set ids are dense, so finding one is two indexings.
struct Edges<T> {
    /// Every transition built.
    built: Vec<T>,
    /// For each archetype, by set, the index in `built` of the transition
    /// built for the two, if one has been.
    index: Vec<Vec<Option<NonMaxU32>>>,
}

impl<T> Edges<T> {
    fn new() -> Self {
        Self { built: Vec::new(), index: Vec::new() }
    }

    /// The transition built for `src` and `set`, built by `build` first if
    /// none has been.
    #[inline(always)]
    fn get_or_build(&mut self, src: ArchetypeId, set: SetId, build: impl FnOnce() -> T) -> &T {
        let found = self.index.get(src.index()).and_then(|sets| sets.get(set.index())).copied().flatten();
        let i = match found {
            Some(i) => i.get() as usize,
            None => self.put(src, set, build()),
        };
        &self.built[i]
    }

    /// Adds `transition` as the one built for `src` and `set`, and returns
    /// its index.
    #[cold]
    fn put(&mut self, src: ArchetypeId, set: SetId, transition: T) -> usize {
        let (row, col) = (src.index(), set.index());
        if self.index.len() <= row {
            self.index.resize_with(row + 1, Vec::new);
        }
        let sets = &mut self.index[row];
        if sets.len() <= col {
            sets.resize(col + 1, None);
        }
        let i = self.built.len();
        let index = u32::try_from(i).ok().and_then(NonMaxU32::new);
        sets[col] = Some(index.expect("fewer than `u32::MAX` transitions"));
        self.built.push(transition);
        i
    }
}

/// Every transition of one database, built on first use.
pub(crate) struct Transitions {
    /// Insert transitions, by source archetype and set.
    inserts: Edges<InsertTransition>,
    /// Remove transitions, by source archetype and set.
    removes: Edges<RemoveTransition>,
    /// Depth transitions, found by source archetype, set, and depth.
    depths: HashTable<DepthTransition>,
    /// Insert transitions out of the root archetype, by set: the transition
    /// every creation takes, kept apart so that creating reaches it with one
    /// indexing.
    roots: Vec<Option<InsertTransition>>,
    hasher: RandomState,
}

impl Transitions {
    pub(crate) fn new() -> Self {
        Self {
            inserts: Edges::new(),
            removes: Edges::new(),
            depths: HashTable::new(),
            roots: Vec::new(),
            hasher: RandomState::new(),
        }
    }

    /// Has the note of every transition worked out again.
    #[cfg(feature = "trackers")]
    pub(crate) fn forget_notes(&self) {
        let inserts = self.inserts.built.iter();
        let depths = self.depths.iter().map(|t| &t.inner);
        let roots = self.roots.iter().flatten();
        for t in inserts.chain(depths).chain(roots) {
            t.note.forget();
        }
        for t in &self.removes.built {
            t.note.forget();
        }
    }

    /// The transition taken by writing `set` into `src`.
    #[inline]
    pub(crate) fn insert(
        &mut self,
        src: ArchetypeId,
        set: SetId,
        archetypes: &mut Archetypes,
        sets: &Sets,
        components: &IdVec<ComponentId, ComponentRecord>,
    ) -> &InsertTransition {
        self.inserts.get_or_build(src, set, || build_insert(src, set, archetypes, sets, components))
    }

    /// The transition taken by removing `set` from `src`.
    #[inline]
    pub(crate) fn remove(
        &mut self,
        src: ArchetypeId,
        set: SetId,
        archetypes: &mut Archetypes,
        sets: &Sets,
        components: &IdVec<ComponentId, ComponentRecord>,
    ) -> &RemoveTransition {
        self.removes.get_or_build(src, set, || build_remove(src, set, archetypes, sets, components))
    }

    /// The transition taken by moving a row of `src` to `depth`, at which
    /// `src` is not, in the hierarchy whose edge component `set` holds
    /// alone. When `src` lacks the edge component, it adds it, writing the
    /// edge; otherwise the row moves whole, keeping its edge.
    #[inline]
    pub(crate) fn depth(
        &mut self,
        src: ArchetypeId,
        set: SetId,
        depth: u32,
        archetypes: &mut Archetypes,
        sets: &Sets,
        components: &IdVec<ComponentId, ComponentRecord>,
    ) -> &InsertTransition {
        let Self { depths, hasher, .. } = self;
        let key = (src, set, depth);
        &depths
            .entry(
                hasher.hash_one(key),
                |t| (t.src, t.set, t.depth) == key,
                |t| hasher.hash_one((t.src, t.set, t.depth)),
            )
            .or_insert_with(|| DepthTransition {
                src,
                set,
                depth,
                inner: build_depth(src, set, depth, archetypes, sets, components),
            })
            .into_mut()
            .inner
    }

    /// The transition taken by creating a row holding `set`.
    #[inline]
    pub(crate) fn root(
        &mut self,
        set: SetId,
        archetypes: &mut Archetypes,
        sets: &Sets,
        components: &IdVec<ComponentId, ComponentRecord>,
    ) -> &InsertTransition {
        let i = set.index();
        if self.roots.len() <= i {
            self.roots.resize_with(i + 1, || None);
        }
        self.roots[i].get_or_insert_with(|| build_insert(Archetypes::ROOT, set, archetypes, sets, components))
    }
}

/// Builds the transition taken by writing `set` into `src`, creating the
/// destination archetype if needed.
#[cold]
#[inline(never)]
fn build_insert(
    src: ArchetypeId,
    set: SetId,
    archetypes: &mut Archetypes,
    sets: &Sets,
    components: &IdVec<ComponentId, ComponentRecord>,
) -> InsertTransition {
    let record = &sets[set];

    let Some(sig) = archetypes[src].sig.try_union(&record.sig) else {
        return InsertTransition {
            dst: src,
            writes: plan_in_place(&archetypes[src].cols, &record.sized),
            moves: Box::new([]),
            note: Note::unknown(),
        };
    };

    let depths = archetypes[src].depths.clone();
    let dst = archetypes.get_or_create(sig, depths, components);
    let (writes, moves) = plan_moved(&archetypes[src].cols, &archetypes[dst].cols, &record.sized);
    InsertTransition { dst, writes, moves, note: Note::unknown() }
}

/// Builds the transition taken by removing `set` from `src`, creating the
/// destination archetype if needed.
#[cold]
#[inline(never)]
fn build_remove(
    src: ArchetypeId,
    set: SetId,
    archetypes: &mut Archetypes,
    sets: &Sets,
    components: &IdVec<ComponentId, ComponentRecord>,
) -> RemoveTransition {
    let Some(sig) = archetypes[src].sig.try_difference(&sets[set].sig) else {
        return RemoveTransition { dst: src, moves: Box::new([]), note: Note::unknown() };
    };

    let depths = archetypes[src].depths.iter().copied().filter(|&(c, _)| sig.has_id(&c)).collect();
    let dst = archetypes.get_or_create(sig, depths, components);
    RemoveTransition { dst, moves: plan_kept(&archetypes[src].cols, &archetypes[dst].cols), note: Note::unknown() }
}

/// Builds the transition taken by moving a row of `src` to `depth` in the
/// hierarchy whose edge component `set` holds alone, creating the
/// destination archetype if needed. It writes the edge when `src` lacks the
/// edge component; otherwise every column moves.
#[cold]
#[inline(never)]
fn build_depth(
    src: ArchetypeId,
    set: SetId,
    depth: u32,
    archetypes: &mut Archetypes,
    sets: &Sets,
    components: &IdVec<ComponentId, ComponentRecord>,
) -> InsertTransition {
    let record = &sets[set];
    let edge = record.sig[0];
    let source = &archetypes[src];
    let write = !source.has_component(edge);
    let sig = source.sig.try_union(&record.sig).unwrap_or_else(|| source.sig.clone());

    let mut depths: Vec<_> = source.depths.to_vec();
    match depths.binary_search_by_key(&edge, |&(c, _)| c) {
        Ok(i) => depths[i].1 = depth,
        Err(i) => depths.insert(i, (edge, depth)),
    }

    let dst = archetypes.get_or_create(sig, depths.into(), components);
    let (src_cols, dst_cols) = (&archetypes[src].cols, &archetypes[dst].cols);
    let (writes, moves) = if write {
        plan_moved(src_cols, dst_cols, &record.sized)
    } else {
        (Box::default(), plan_kept(src_cols, dst_cols))
    };
    InsertTransition { dst, writes, moves, note: Note::unknown() }
}

/// The column of each of `fields`, in field order. `cols` holds every field.
fn plan_in_place(cols: &[ComponentId], fields: &[(ComponentId, u32)]) -> Box<[u32]> {
    let mut writes = vec![0; fields.len()].into_boxed_slice();
    let mut fields = fields.iter().peekable();

    for (col, &c) in cols.iter().enumerate() {
        if let Some(&(_, field)) = fields.next_if(|&&(f, _)| f == c) {
            writes[field as usize] = col as u32;
        }
    }
    writes
}

/// Fills each column of `dst_cols`, which is `src_cols` joined with
/// `fields`: from its field when the set has that component, otherwise
/// from the source.
fn plan_moved(
    src_cols: &[ComponentId],
    dst_cols: &[ComponentId],
    fields: &[(ComponentId, u32)],
) -> (Box<[u32]>, Box<[[u32; 2]]>) {
    let mut writes = vec![0; fields.len()].into_boxed_slice();
    let mut moves = Vec::with_capacity(src_cols.len());
    let mut fields = fields.iter().peekable();
    let mut source = src_cols.iter().enumerate().peekable();

    for (col, &c) in dst_cols.iter().enumerate() {
        let col = col as u32;
        let from_source = source.next_if(|&(_, &s)| s == c);

        match fields.next_if(|&&(f, _)| f == c) {
            Some(&(_, field)) => writes[field as usize] = col,
            None => {
                if let Some((src, _)) = from_source {
                    moves.push([src as u32, col]);
                }
            }
        }
    }
    (writes, moves.into_boxed_slice())
}

/// The `[source, destination]` pair of every column `dst_cols` keeps from
/// `src_cols`. `dst_cols` is a subset of `src_cols`.
fn plan_kept(src_cols: &[ComponentId], dst_cols: &[ComponentId]) -> Box<[[u32; 2]]> {
    let mut kept = dst_cols.iter().enumerate().peekable();
    src_cols
        .iter()
        .enumerate()
        .filter_map(|(src, &c)| kept.next_if(|&(_, &d)| d == c).map(|(dst, _)| [src as u32, dst as u32]))
        .collect()
}
