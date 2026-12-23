//! Trackers: sets of ids defined by a query, and how they change.

use std::{
    any::Any,
    hash::{BuildHasherDefault, Hash},
    marker::PhantomData,
    mem,
    ptr::NonNull,
};

use ahash::AHasher;
use hashbrown::HashMap;

use crate::{
    db::{Archetype, ArchetypeId, Component, Database, Edge, Relation},
    id::Id,
    query::{
        DatabaseMismatch, access,
        data::{QueryData, ReadOnlyData},
        filter::QueryFilter,
    },
};

/// Data a tracker can copy out of a row: `Id`, `&C`, `Option` of them, and
/// tuples of up to twelve.
///
/// # Safety
/// `copy` reads only the row it is given, of the archetype it is given.
#[diagnostic::on_unimplemented(
    message = "a tracker can't copy `{Self}` out of a row",
    note = "trackers take `Id`, `&C`, `Option` of them, and tuples of up to twelve"
)]
pub unsafe trait TrackData: ReadOnlyData<State: Send + Sync + 'static> {
    /// The row's values, copied.
    type Copied: Copy + Send + Sync + 'static;

    /// Copies the values of `row`.
    ///
    /// # Safety
    /// `state` was resolved for `archetype`, and `row` is one of its rows.
    #[doc(hidden)]
    unsafe fn copy(state: Self::State, archetype: &Archetype, row: u32) -> Self::Copied;
}

// SAFETY: reads the row's id.
unsafe impl TrackData for Id {
    type Copied = Id;

    #[inline(always)]
    unsafe fn copy(_: Self::State, archetype: &Archetype, row: u32) -> Id {
        archetype.data.id(row)
    }
}

// SAFETY: reads the row's value of `K`.
unsafe impl<K: Component> TrackData for &K {
    type Copied = K::Data;

    #[inline(always)]
    unsafe fn copy(col: Self::State, archetype: &Archetype, row: u32) -> K::Data {
        // SAFETY: `col` is the archetype's column of `K`, which holds
        // `K::Data`, and `row` is one of its rows.
        unsafe { archetype.column(col).row(row).cast::<K::Data>().read() }
    }
}

// SAFETY: reads what `T` reads, if the archetype has it.
unsafe impl<T: TrackData> TrackData for Option<T> {
    type Copied = Option<T::Copied>;

    #[inline(always)]
    unsafe fn copy(state: Self::State, archetype: &Archetype, row: u32) -> Self::Copied {
        // SAFETY: an inner state was resolved for `archetype`, and the rest is
        // forwarded from the caller.
        state.map(|s| unsafe { T::copy(s, archetype, row) })
    }
}

// SAFETY: reads nothing.
unsafe impl TrackData for () {
    type Copied = ();

    #[inline(always)]
    unsafe fn copy(_: Self::State, _: &Archetype, _: u32) {}
}

macro_rules! track_tuple {
    ($($T:ident $i:tt),+) => {
        // SAFETY: reads what each term reads.
        unsafe impl<$($T: TrackData),+> TrackData for ($($T,)+) {
            type Copied = ($($T::Copied,)+);

            #[inline(always)]
            unsafe fn copy(state: Self::State, archetype: &Archetype, row: u32) -> Self::Copied {
                // SAFETY: each term's state was resolved for `archetype`, and
                // the rest is forwarded from the caller.
                unsafe { ($($T::copy(state.$i, archetype, row),)+) }
            }
        }
    };
}

track_tuple!(A 0);
track_tuple!(A 0, B 1);
track_tuple!(A 0, B 1, C 2);
track_tuple!(A 0, B 1, C 2, D 3);
track_tuple!(A 0, B 1, C 2, D 3, E 4);
track_tuple!(A 0, B 1, C 2, D 3, E 4, F 5);
track_tuple!(A 0, B 1, C 2, D 3, E 4, F 5, G 6);
track_tuple!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7);
track_tuple!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8);
track_tuple!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9);
track_tuple!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10);
track_tuple!(A 0, B 1, C 2, D 3, E 4, F 5, G 6, H 7, I 8, J 9, K 10, L 11);

/// How an id's move between archetypes changes whether it is in a tracked
/// set.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Crossing {
    Enter,
    Leave,
}

/// How moving from `before` to `after` changes whether an id matches `D` and
/// `F`: `None` when it doesn't. `before` is `None` for an id being created,
/// and `after` is `None` for one being deleted.
pub(crate) fn crossing<D: QueryData, F: QueryFilter>(
    before: Option<&Archetype>,
    after: Option<&Archetype>,
) -> Option<Crossing> {
    let matches = |archetype: Option<&Archetype>| archetype.is_some_and(|a| F::matches(a) && D::resolve(a).is_some());
    match (matches(before), matches(after)) {
        (false, true) => Some(Crossing::Enter),
        (true, false) => Some(Crossing::Leave),
        (false, false) | (true, true) => None,
    }
}

/// What the database keeps for one tracker, whatever it tracks.
pub(crate) trait TrackLog: Any + Send + Sync {
    /// How moving from `before` to `after` crosses the tracked set. Asked
    /// once for each move the database caches, before the first `leave` that
    /// takes it.
    fn crossing(&mut self, before: Option<(ArchetypeId, &Archetype)>, after: Option<&Archetype>) -> Option<Crossing>;

    /// Logs that `ids` entered the set, in order.
    fn enter(&mut self, ids: &[Id]);

    /// Logs that the id at `row` of `archetype`, the archetype `from`, is
    /// leaving the set, with its values.
    ///
    /// # Safety
    /// `archetype` is the one whose id is `from`, both here and wherever
    /// `crossing` was given `from`.
    ///
    /// # Panics
    /// Panics if `row` is out of bounds, or if `crossing` never returned
    /// `Leave` for a move from `from`.
    unsafe fn leave(&mut self, from: ArchetypeId, archetype: &Archetype, row: u32);
}

/// What the database keeps for one tracker of a relation's edges, whatever
/// the relation.
pub(crate) trait EdgeLog: Any + Send + Sync {
    /// Logs that the edge from `source` to `target` was added.
    fn enter(&mut self, source: Id, target: Id);

    /// Logs that `edge`, one of `source`'s, is about to be removed, with its
    /// payload.
    ///
    /// # Safety
    /// `edge` is an edge of the relation this logs, in place until this
    /// returns.
    unsafe fn leave(&mut self, source: Id, edge: NonNull<u8>);
}

/// Where the crossings of one key begin and end.
#[derive(Clone, Copy)]
struct Span {
    first: u32,
    last: u32,
}

/// The keys that crossed a tracked set since the last drain, ids or edges,
/// and the values of those that left. A key enters and leaves in turn.
struct Crossings<K, V> {
    /// Every crossing, in order.
    list: Vec<(K, Crossing)>,
    /// The values of each `Leave` of `list`, in the same order.
    left: Vec<V>,
    /// Scratch space of `net`, empty between calls.
    spans: HashMap<K, Span, BuildHasherDefault<AHasher>>,
}

impl<K: Copy + Eq + Hash, V: Copy> Crossings<K, V> {
    fn new() -> Self {
        Self { list: vec![], left: vec![], spans: HashMap::default() }
    }

    fn enter(&mut self, keys: impl ExactSizeIterator<Item = K>) {
        self.make_room(keys.len());
        self.list.extend(keys.map(|key| (key, Crossing::Enter)));
    }

    fn leave(&mut self, key: K, values: V) {
        self.make_room(1);
        self.list.push((key, Crossing::Leave));
        self.left.push(values);
    }

    /// Moves the crossings, netted, into `list` and `left`, whose own
    /// contents are dropped and whose space is kept for the next ones.
    fn drain_into(&mut self, list: &mut Vec<(K, Crossing)>, left: &mut Vec<V>) {
        self.net();
        list.clear();
        left.clear();
        mem::swap(list, &mut self.list);
        mem::swap(left, &mut self.left);
    }

    /// Drops the crossings that cancel out. What remains of a key's is its
    /// first if that is a `Leave`, being one of a key in the set at the last
    /// drain, and its last if that is an `Enter`, being one of a key in the
    /// set now.
    fn net(&mut self) {
        // With crossings of one kind only, each key crossed once.
        if self.left.is_empty() || (self.left.len() == self.list.len()) {
            return;
        }

        for (i, &(key, _)) in (0u32..).zip(&self.list) {
            self.spans.entry(key).and_modify(|s| s.last = i).or_insert(Span { first: i, last: i });
        }

        let (mut i, mut leave, mut kept) = (0u32, 0, 0);
        let (left, spans) = (&mut self.left, &self.spans);
        self.list.retain(|(key, crossing)| {
            let span = spans[key];
            let keep = match crossing {
                Crossing::Enter => span.last == i,
                Crossing::Leave => {
                    let keep = span.first == i;
                    if keep {
                        left[kept] = left[leave];
                        kept += 1;
                    }
                    leave += 1;
                    keep
                }
            };
            i += 1;
            keep
        });
        self.left.truncate(kept);
        self.spans.clear();
    }

    /// Makes room for `n` more crossings: first by dropping those that cancel
    /// out, then, if that freed less than half of the list, by growing it. So
    /// the list is bounded by the keys in the set at the last drain and now,
    /// and crossings are netted a constant number of times each on average.
    #[inline]
    fn make_room(&mut self, n: usize) {
        if self.list.capacity() - self.list.len() < n {
            self.net();
            if (self.list.len() + n) > (self.list.capacity() / 2) {
                self.list.reserve(self.list.capacity().max(n));
            }
        }
    }
}

/// The log of a tracker of the ids matching `D` and `F`.
pub(crate) struct Log<D: TrackData, F> {
    crossings: Crossings<Id, D::Copied>,
    /// The state of `D` in each archetype ids leave the set from, by
    /// archetype.
    states: Vec<Option<D::State>>,
    filter: PhantomData<fn() -> F>,
}

impl<D: TrackData, F> Log<D, F> {
    fn new() -> Self {
        Self { crossings: Crossings::new(), states: vec![], filter: PhantomData }
    }
}

impl<D: TrackData + 'static, F: QueryFilter> TrackLog for Log<D, F> {
    fn crossing(&mut self, before: Option<(ArchetypeId, &Archetype)>, after: Option<&Archetype>) -> Option<Crossing> {
        let crossing = crossing::<D, F>(before.map(|(_, a)| a), after);
        if let (Some(Crossing::Leave), Some((from, archetype))) = (crossing, before) {
            let i = from.index();
            if self.states.len() <= i {
                self.states.resize(i + 1, None);
            }
            self.states[i] = D::resolve(archetype);
        }
        crossing
    }

    fn enter(&mut self, ids: &[Id]) {
        self.crossings.enter(ids.iter().copied());
    }

    unsafe fn leave(&mut self, from: ArchetypeId, archetype: &Archetype, row: u32) {
        let id = archetype.data.id(row);
        let state = self.states[from.index()].expect("ids leave the set from this archetype");
        // SAFETY: `state` was resolved for `archetype`, as the caller states,
        // and reading its id checked that `row` is one of its rows.
        let values = unsafe { D::copy(state, archetype, row) };
        self.crossings.leave(id, values);
    }
}

/// Tracks the ids matching `D` and `F`, those a [`Query`](crate::Query) of
/// the same types visits, and tells which entered and left that set since it
/// was last asked. For keeping something outside the database in step with
/// it, such as the bodies of a physics engine.
///
/// The terms of `D` that aren't optional, and `F`, define the set. `D` also
/// says which values to hand out: `Id`, `&C`, `Option` of them, and tuples.
///
/// The database logs crossings until the next [`drain`](Self::drain), so a
/// tracker no longer drained should be [untracked](Self::untrack).
///
/// ```
/// use hex_db::{Database, Id, Tracker, Without, schema};
///
/// schema! {
///     pub component Collider: f32;
///     pub component Fixed;
/// }
///
/// let mut db = Database::new();
/// let mut bodies = Tracker::<(Id, &Collider), Without<Fixed>>::new(&mut db);
///
/// let ball = db.insert::<Collider>(1.0).unwrap();
/// let brief = db.insert::<Collider>(2.0).unwrap();
/// db.delete(brief).unwrap();
/// let changes = bodies.drain(&mut db).unwrap();
/// assert!(changes.entered().eq([(ball, 1.0)]));
/// assert_eq!(changes.left().len(), 0);
///
/// db.write::<Fixed>(ball, Fixed).unwrap();
/// let changes = bodies.drain(&mut db).unwrap();
/// assert!(changes.left().eq([(ball, 1.0)]));
/// ```
///
/// Values are copied while the database is changing, so a tracker takes only
/// what an id's own row holds:
///
/// ```compile_fail
/// # use hex_db::{Database, Id, Row, Tracker, schema};
/// # schema! { pub table Score { points: u32 } }
/// # let mut db = Database::new();
/// let scores = Tracker::<(Id, Row<&Score>)>::new(&mut db);
/// ```
///
/// A tracker visits no archetypes, so it can't cascade:
///
/// ```compile_fail
/// # use hex_db::{Cascade, Database, Id, Tracker, schema};
/// # schema! { pub relation ChildOf { hierarchy } }
/// # let mut db = Database::new();
/// let nodes = Tracker::<Id, Cascade<ChildOf>>::new(&mut db);
/// ```
#[must_use = "a tracker's changes are logged until it is untracked"]
pub struct Tracker<D: TrackData + 'static, F: QueryFilter = ()> {
    /// The database it was made for.
    db_id: u64,
    /// The index of its log among the database's.
    log: u32,
    /// The crossings of the last drain.
    crossings: Vec<(Id, Crossing)>,
    /// The values of the ids that left, as of the last drain.
    left: Vec<D::Copied>,
    /// The values of the ids that entered, as of the last drain.
    entered: Vec<D::Copied>,
    filter: PhantomData<fn() -> F>,
}

impl<D: TrackData + 'static, F: QueryFilter> Tracker<D, F> {
    /// A tracker of the ids of `db` matching `D` and `F`. Those that already
    /// match are the first to have entered.
    pub fn new(db: &mut Database) -> Self {
        const {
            access::check(&D::ACCESS);
            assert!(!F::ORDERED, "a tracker visits no archetypes, so it can't cascade");
        }

        let mut log = Log::<D, F>::new();
        for id in db.archetypes.ids_from(0) {
            let archetype = &db.archetypes[id];
            if crossing::<D, F>(None, Some(archetype)).is_some() {
                log.enter(archetype.ids());
            }
        }
        let log = db.archetypes.trackers.add(Box::new(log));
        db.forget_notes();

        Self { db_id: db.db_id(), log, crossings: vec![], left: vec![], entered: vec![], filter: PhantomData }
    }

    /// How the set changed since the last drain, or since the tracker was
    /// made. An id that entered and left again in between is in neither list;
    /// one that left and entered again is in both. `db` is free to change
    /// while the result is read.
    pub fn drain(&mut self, db: &mut Database) -> Result<Changes<'_, D::Copied>, DatabaseMismatch> {
        check(self.db_id, db)?;

        let log: &mut dyn Any = db.archetypes.trackers.log_mut(self.log);
        let log = log.downcast_mut::<Log<D, F>>().expect("the log was made by this tracker");
        log.crossings.drain_into(&mut self.crossings, &mut self.left);

        self.entered.clear();
        let mut last = None;
        for &(id, crossing) in &self.crossings {
            if crossing == Crossing::Leave {
                continue;
            }
            let r = db.ids.row(id).expect("an id that last entered is live");
            let archetype = &db.archetypes[r.archetype];
            let state = match last {
                Some((at, state)) if at == r.archetype => state,
                _ => D::resolve(archetype).expect("an id that last entered matches"),
            };
            last = Some((r.archetype, state));
            // SAFETY: `state` was resolved for `archetype`, and `r.row` is one
            // of its rows.
            self.entered.push(unsafe { D::copy(state, archetype, r.row) });
        }

        Ok(Changes { left: &self.left, entered: &self.entered })
    }

    /// Stops tracking, and has `db` drop the log.
    pub fn untrack(self, db: &mut Database) -> Result<(), DatabaseMismatch> {
        check(self.db_id, db)?;
        db.archetypes.trackers.remove(self.log);
        db.forget_notes();
        Ok(())
    }
}

/// An edge of `R`, with its source.
type Sourced<R> = (Id, Edge<<R as Relation>::Payload>);

/// The log of a tracker of the edges of `R`, each keyed by its source and
/// target.
struct Edges<R: Relation> {
    crossings: Crossings<(Id, Id), Sourced<R>>,
}

/// The key of the edge of `R` from `source` to `target`. In a symmetric
/// relation, the lower id is the source, so an edge has one key.
fn edge_key<R: Relation>(source: Id, target: Id) -> (Id, Id) {
    if R::RELATION.def().desc.symmetric && (target < source) { (target, source) } else { (source, target) }
}

impl<R: Relation> EdgeLog for Edges<R> {
    fn enter(&mut self, source: Id, target: Id) {
        self.crossings.enter([edge_key::<R>(source, target)].into_iter());
    }

    unsafe fn leave(&mut self, source: Id, edge: NonNull<u8>) {
        // SAFETY: the caller passes an edge of `R`.
        let edge = unsafe { edge.cast::<Edge<R::Payload>>().read() };
        let key = edge_key::<R>(source, edge.target());
        self.crossings.leave(key, (key.0, Edge::new(key.1, edge.payload)));
    }
}

/// Tracks the edges of `R`, and tells which were added and removed since it
/// was last asked, as [`Tracker`] does for ids: each with its source, and its
/// payload with it. A payload changing is not a change of the set.
///
/// An edge is its source and target, so relating a source with one target to
/// another removes one edge and adds one. In a symmetric relation, an edge is
/// one whichever end it is related from, and is given with the lower id as
/// its source.
///
/// ```
/// use hex_db::{Database, EdgeTracker, schema};
///
/// schema! {
///     pub component Name: u32;
///     pub relation ChildOf { hierarchy }
/// }
///
/// let mut db = Database::new();
/// let mut parents = EdgeTracker::<ChildOf>::new(&mut db);
/// let [child, cart, ship] = db.insert_n::<3, Name>(|i, _| i as u32).unwrap();
///
/// db.relate::<ChildOf>(child, cart).unwrap();
/// let _ = parents.drain(&mut db).unwrap();
///
/// db.relate::<ChildOf>(child, ship).unwrap();
/// let changes = parents.drain(&mut db).unwrap();
/// assert!(changes.left().map(|(source, edge)| (source, edge.target())).eq([(child, cart)]));
/// assert!(changes.entered().map(|(source, edge)| (source, edge.target())).eq([(child, ship)]));
/// ```
#[must_use = "a tracker's changes are logged until it is untracked"]
pub struct EdgeTracker<R: Relation> {
    /// The database it was made for.
    db_id: u64,
    /// The index of its log among the relation's.
    log: u32,
    /// The crossings of the last drain.
    crossings: Vec<((Id, Id), Crossing)>,
    /// The edges removed, as of the last drain.
    left: Vec<Sourced<R>>,
    /// The edges added, as of the last drain.
    entered: Vec<Sourced<R>>,
}

impl<R: Relation> EdgeTracker<R> {
    /// A tracker of the edges of `R` in `db`. Those there already are the
    /// first to have been added.
    pub fn new(db: &mut Database) -> Self {
        let rel = R::RELATION.id();
        let mut crossings = Crossings::new();
        db.each_edge(rel, |source, edge| {
            // SAFETY: an edge starts with its target.
            let target = unsafe { edge.cast::<Id>().read() };
            // A symmetric edge is reached from both ends.
            if edge_key::<R>(source, target) == (source, target) {
                crossings.enter([(source, target)].into_iter());
            }
        });
        let log = db.relations[rel].trackers.add(Box::new(Edges::<R> { crossings }));

        Self { db_id: db.db_id(), log, crossings: vec![], left: vec![], entered: vec![] }
    }

    /// How the edges changed since the last drain, or since the tracker was
    /// made. An edge added and removed again in between is in neither list;
    /// one removed and added again is in both. `db` is free to change while
    /// the result is read.
    pub fn drain(&mut self, db: &mut Database) -> Result<Changes<'_, Sourced<R>>, DatabaseMismatch> {
        check(self.db_id, db)?;

        let rel = R::RELATION.id();
        let log: &mut dyn Any = db.relations[rel].trackers.log_mut(self.log);
        let log = log.downcast_mut::<Edges<R>>().expect("the log was made by this tracker");
        log.crossings.drain_into(&mut self.crossings, &mut self.left);

        let def = R::RELATION.def();
        self.entered.clear();
        for &((source, target), crossing) in &self.crossings {
            if crossing == Crossing::Enter {
                let edge = db.find_edge(rel, def, source, target).expect("an edge last added is there");
                // SAFETY: the edges of `R` are `Edge<R::Payload>`s.
                self.entered.push((source, unsafe { edge.cast::<Edge<R::Payload>>().read() }));
            }
        }

        Ok(Changes { left: &self.left, entered: &self.entered })
    }

    /// Stops tracking, and has `db` drop the log.
    pub fn untrack(self, db: &mut Database) -> Result<(), DatabaseMismatch> {
        check(self.db_id, db)?;
        db.relations[R::RELATION.id()].trackers.remove(self.log);
        Ok(())
    }
}

/// Whether `db` is the database whose id is `expected`.
fn check(expected: u64, db: &Database) -> Result<(), DatabaseMismatch> {
    let received = db.db_id();
    if expected == received { Ok(()) } else { Err(DatabaseMismatch { expected, received }) }
}

/// How a tracked set changed, from [`Tracker::drain`] or
/// [`EdgeTracker::drain`].
pub struct Changes<'t, T> {
    left: &'t [T],
    entered: &'t [T],
}

impl<'t, T: Copy> Changes<'t, T> {
    /// What was in the set at the last drain and left it since, in the order
    /// it left, with its values when it first did.
    pub fn left(&self) -> impl ExactSizeIterator<Item = T> + use<'t, T> {
        self.left.iter().copied()
    }

    /// What entered the set since the last drain and is in it now, in the
    /// order it last entered, with its values now.
    pub fn entered(&self) -> impl ExactSizeIterator<Item = T> + use<'t, T> {
        self.entered.iter().copied()
    }
}

impl Database {
    /// Has the logs each move between archetypes writes to worked out again.
    fn forget_notes(&mut self) {
        self.archetypes.forget_notes();
        self.transitions.forget_notes();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Without, schema};

    schema! {
        component Shape: f32;
        component Mass: f32;
        component Fixed;
    }

    #[test]
    fn ids_cross_only_when_what_they_must_hold_changes() {
        type D = (Id, &'static Shape, Option<&'static Mass>);
        type F = Without<Fixed>;

        let mut db = Database::new();
        let empty = db.insert_empty().unwrap();
        let shape = db.insert::<Shape>(1.0).unwrap();
        let heavy = db.insert::<Shape>(1.0).unwrap();
        db.write::<Mass>(heavy, 2.0).unwrap();
        let fixed = db.insert::<Shape>(1.0).unwrap();
        db.write::<Fixed>(fixed, Fixed).unwrap();

        let at = |id| Some(&db.archetypes[db.ids.row(id).unwrap().archetype]);
        let (empty, shape, heavy, fixed) = (at(empty), at(shape), at(heavy), at(fixed));

        assert_eq!(crossing::<D, F>(None, shape), Some(Crossing::Enter));
        assert_eq!(crossing::<D, F>(empty, shape), Some(Crossing::Enter));
        assert_eq!(crossing::<D, F>(fixed, shape), Some(Crossing::Enter));
        assert_eq!(crossing::<D, F>(shape, fixed), Some(Crossing::Leave));
        assert_eq!(crossing::<D, F>(shape, empty), Some(Crossing::Leave));
        assert_eq!(crossing::<D, F>(shape, None), Some(Crossing::Leave));
        assert_eq!(crossing::<D, F>(shape, heavy), None);
        assert_eq!(crossing::<D, F>(None, fixed), None);
        assert_eq!(crossing::<D, F>(None, empty), None);

        assert_eq!(crossing::<Id, ()>(None, empty), Some(Crossing::Enter));
        assert_eq!(crossing::<Id, ()>(empty, shape), None);
    }

    #[test]
    fn logs_hold_ids_in_order_and_the_values_of_those_leaving() {
        type D = (Id, &'static Shape, Option<&'static Mass>);
        type F = Without<Fixed>;

        let mut db = Database::new();
        let [a, b] = db.insert_n::<2, Shape>(|i, _| i as f32).unwrap();
        let heavy = db.insert::<Shape>(5.0).unwrap();
        db.write::<Mass>(heavy, 9.0).unwrap();

        let mut log = Log::<D, F>::new();
        let row = |id| {
            let r = db.ids.row(id).unwrap();
            (r.archetype, &db.archetypes[r.archetype], r.row)
        };
        let (light_id, light, row_b) = row(b);
        let (heavy_id, dense, row_heavy) = row(heavy);

        assert_eq!(log.crossing(None, Some(light)), Some(Crossing::Enter));
        log.enter(light.ids());
        assert_eq!(log.crossing(Some((light_id, light)), None), Some(Crossing::Leave));
        assert_eq!(log.crossing(Some((heavy_id, dense)), None), Some(Crossing::Leave));
        // SAFETY: each archetype is passed with its own id throughout.
        unsafe {
            log.leave(light_id, light, row_b);
            log.leave(heavy_id, dense, row_heavy);
        }

        assert_eq!(
            log.crossings.list,
            [(a, Crossing::Enter), (b, Crossing::Enter), (b, Crossing::Leave), (heavy, Crossing::Leave),]
        );
        assert_eq!(log.crossings.left, [(b, 1.0, None), (heavy, 5.0, Some(9.0))]);
    }

    #[test]
    fn logs_stay_bounded_without_a_drain() {
        let mut db = Database::new();
        let kept = db.insert_n::<100, Shape>(|i, _| i as f32).unwrap();
        let mut tracker = Tracker::<(Id, &Shape)>::new(&mut db);
        let _ = tracker.drain(&mut db).unwrap();

        for i in 0..50_000 {
            let id = db.insert::<Shape>(i as f32).unwrap();
            let id = if i % 500 == 0 { kept[i / 500] } else { id };
            db.delete(id).unwrap();
        }
        let log: &mut dyn Any = db.archetypes.trackers.log_mut(tracker.log);
        let log = log.downcast_mut::<Log<(Id, &Shape), ()>>().unwrap();
        // 100 ids left, 100 entered, and at most as many again before the log
        // is netted, in a log at most twice that.
        assert!(log.crossings.list.capacity() <= 1024, "{}", log.crossings.list.capacity());

        let changes = tracker.drain(&mut db).unwrap();
        assert!(changes.left().eq(kept.iter().enumerate().map(|(i, &id)| (id, i as f32))));
        assert_eq!(changes.entered().len(), 100);
    }

    #[test]
    fn a_relation_no_longer_tracked_holds_no_logs() {
        schema! { relation Likes {} }

        let mut db = Database::new();
        let [first, second, third] = [(); 3].map(|_| EdgeTracker::<Likes>::new(&mut db));
        let any = |db: &Database| db.relations[Likes::RELATION.id()].trackers.any();
        second.untrack(&mut db).unwrap();
        third.untrack(&mut db).unwrap();
        assert!(any(&db));
        first.untrack(&mut db).unwrap();
        assert!(!any(&db));
    }
}
