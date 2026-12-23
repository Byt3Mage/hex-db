use std::{collections::HashMap, error::Error};

use hex_db::{Database, EdgeTracker, Id, Query, Relation, Tracker, With, Without, query, schema};

schema! {
    pub component Shape: u32;
    pub component Mass: u64;
    pub component Fixed;
    pub set Body = (Shape, Mass);
    pub relation ChildOf { hierarchy }
    pub relation Owns { targets: many, on_target_delete: delete }

    pub relation Parent { hierarchy, payload: u32 }
    pub relation Rides { targets: one, payload: u32 }
    pub relation Slot { targets: many, sources: one, payload: u32 }
    pub relation Knows { targets: many, payload: u32 }
    pub relation Needs { targets: many, on_target_delete: delete, payload: u32 }
    pub relation Spouse { symmetric: one, payload: u32 }
    pub relation Pals { symmetric: many, payload: u32 }
    pub relation Bond { symmetric: many, on_target_delete: delete, payload: u32 }
}

/// Ids and their shapes.
type Rows = Vec<(Id, u32)>;

/// A small deterministic generator.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

/// The set a tracker should be reporting on, kept by comparing what each id
/// holds after every step.
#[derive(Default)]
struct Model {
    /// The ids in the set now, and their values.
    now: HashMap<Id, u32>,
    /// The ids in the set at the last drain that left since, and their values
    /// when they first did.
    left: HashMap<Id, u32>,
    /// The ids in the set at the last drain.
    known: HashMap<Id, u32>,
}

impl Model {
    fn step(&mut self, now: HashMap<Id, u32>) {
        for (&id, &value) in &self.now {
            if !now.contains_key(&id) && self.known.contains_key(&id) {
                self.left.entry(id).or_insert(value);
            }
        }
        self.now = now;
    }

    /// The ids that left and entered since the last drain, sorted.
    fn drain(&mut self) -> (Rows, Rows) {
        let entered = self.now.iter().filter(|(id, _)| !self.known.contains_key(id) || self.left.contains_key(id));
        let mut entered: Vec<_> = entered.map(|(&id, &value)| (id, value)).collect();
        let mut left: Vec<_> = self.left.drain().collect();
        entered.sort_unstable();
        left.sort_unstable();
        self.known = self.now.clone();
        (left, entered)
    }
}

fn sorted(changes: impl Iterator<Item = (Id, u32)>) -> Rows {
    let mut changes: Vec<_> = changes.collect();
    changes.sort_unstable();
    changes
}

/// One random change of some id, by one of the ways ids change.
fn change(db: &mut Database, ids: &mut Vec<Id>, rng: &mut Rng, step: u32) -> Result<(), Box<dyn Error>> {
    let kind = rng.below(14);
    let id = if ids.is_empty() { None } else { Some(ids[rng.below(ids.len())]) };
    match (kind, id) {
        (0, _) => ids.push(db.insert::<Shape>(step)?),
        (1, _) => ids.extend(db.insert_n::<3, Body>(|i, _| (step + i as u32, 0))?),
        (2, _) => ids.push(db.insert_empty()?),
        (3, _) => {
            let mut reserved = db.reserve::<4>()?;
            reserved.insert::<Shape>(0, step);
            reserved.insert_many::<Body, 2>([1, 2], [(step, 0); 2]);
            ids.extend(*reserved.ids());
        }
        (4, _) => {
            ids.push(db.commands().insert::<Shape>(step)?);
            db.flush_commands();
        }
        (5, Some(id)) => db.write::<Shape>(id, step)?,
        (6, Some(id)) => db.write::<Mass>(id, 1)?,
        (7, Some(id)) => db.remove::<Body>(id)?,
        (8, Some(id)) => db.write::<Fixed>(id, Fixed)?,
        (9, Some(id)) => db.remove::<Fixed>(id)?,
        (10, Some(id)) => {
            let to = ids[rng.below(ids.len())];
            let _ = db.relate::<ChildOf>(id, to);
        }
        (11, Some(id)) => db.relate::<Owns>(id, ids[rng.below(ids.len())])?,
        (_, Some(id)) => {
            db.delete(id)?;
            ids.retain(|&id| db.is_alive(id));
        }
        (_, None) => {}
    }
    Ok(())
}

#[test]
fn drains_match_a_model_whatever_happens_between_them() -> Result<(), Box<dyn Error>> {
    let mut rng = Rng(7);
    let mut db = Database::new();
    let mut ids = vec![];
    for step in 0..500 {
        change(&mut db, &mut ids, &mut rng, step)?;
    }

    let mut free = Tracker::<(Id, &Shape), Without<Fixed>>::new(&mut db);
    let mut heavy = Tracker::<(Id, &Shape), With<Mass>>::new(&mut db);
    let (mut free_model, mut heavy_model) = (Model::default(), Model::default());
    let mut free_now = Query::<(Id, &Shape), Without<Fixed>>::new(&db);
    let mut heavy_now = Query::<(Id, &Shape), With<Mass>>::new(&db);

    for step in 0..12_000 {
        free_model.step(free_now.view(&db)?.iter().map(|(id, &s)| (id, s)).collect());
        heavy_model.step(heavy_now.view(&db)?.iter().map(|(id, &s)| (id, s)).collect());

        // Drained at different, uneven times.
        if rng.below(40) == 0 {
            let changes = free.drain(&mut db)?;
            assert_eq!((sorted(changes.left()), sorted(changes.entered())), free_model.drain(), "step {step}");
        }
        if rng.below(300) == 0 {
            let changes = heavy.drain(&mut db)?;
            assert_eq!((sorted(changes.left()), sorted(changes.entered())), heavy_model.drain(), "step {step}");
        }
        change(&mut db, &mut ids, &mut rng, step)?;
        if ids.len() > 300 {
            for id in ids.drain(..200) {
                let _ = db.delete(id);
            }
            ids.retain(|&id| db.is_alive(id));
        }
    }
    Ok(())
}

#[test]
fn changes_keep_their_order_and_values() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let [a, b] = db.insert_n::<2, Shape>(|i, _| i as u32)?;
    let mut tracker = Tracker::<(Id, &Shape, Option<&Mass>), Without<Fixed>>::new(&mut db);

    let changes = tracker.drain(&mut db)?;
    assert!(changes.entered().eq([(a, 0, None), (b, 1, None)]), "ids that already match enter first");

    // Neither optional values nor new values cross the set.
    db.write::<Mass>(a, 9)?;
    db.write::<Shape>(a, 10)?;
    let changes = tracker.drain(&mut db)?;
    assert_eq!((changes.left().len(), changes.entered().len()), (0, 0));

    db.write::<Fixed>(b, Fixed)?;
    db.remove::<Shape>(a)?;
    db.write::<Shape>(a, 11)?;
    let c = db.insert::<Shape>(2)?;
    db.write::<Shape>(c, 3)?;
    let changes = tracker.drain(&mut db)?;
    assert!(changes.left().eq([(b, 1, None), (a, 10, Some(9))]), "the values each left with");
    assert!(changes.entered().eq([(a, 11, Some(9)), (c, 3, None)]), "the values each has now");
    Ok(())
}

#[test]
fn a_tracker_without_required_components_tracks_every_id() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let mut tracker = Tracker::<Id>::new(&mut db);
    let a = db.insert_empty()?;
    let b = db.insert::<Shape>(1)?;
    db.write::<Shape>(a, 1)?;
    assert!(tracker.drain(&mut db)?.entered().eq([a, b]));

    db.remove::<Shape>(b)?;
    db.delete(a)?;
    assert!(tracker.drain(&mut db)?.left().eq([a]));
    Ok(())
}

#[test]
fn a_panic_while_creating_keeps_the_ids_created_before_it() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let mut tracker = Tracker::<&Shape>::new(&mut db);
    let created = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        db.insert_n::<5, Shape>(|i, _| if i == 3 { panic!("stopped") } else { i as u32 })
    }));
    assert!(created.is_err());
    assert!(tracker.drain(&mut db)?.entered().eq([0, 1, 2]));
    Ok(())
}

#[test]
fn the_database_changes_freely_while_changes_are_read() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let mut tracker = Tracker::<(Id, &Shape)>::new(&mut db);
    let first = db.insert_n::<3, Shape>(|i, _| i as u32)?;
    for (id, shape) in tracker.drain(&mut db)?.entered() {
        if shape == 1 {
            db.delete(id)?;
        } else {
            let _ = db.insert::<Shape>(shape + 10)?;
        }
    }
    let changes = tracker.drain(&mut db)?;
    assert!(changes.left().eq([(first[1], 1)]));
    assert!(changes.entered().map(|(_, shape)| shape).eq([10, 12]));
    Ok(())
}

#[test]
fn trackers_belong_to_one_database_until_untracked() -> Result<(), Box<dyn Error>> {
    let (mut db, mut other) = (Database::new(), Database::new());
    let mut first = Tracker::<(Id, &Shape)>::new(&mut db);
    let second = Tracker::<Id>::new(&mut db);
    assert!(first.drain(&mut other).is_err());
    assert!(Tracker::<Id>::new(&mut db).untrack(&mut other).is_err());

    let a = db.insert::<Shape>(1)?;
    second.untrack(&mut db)?;
    let b = db.insert::<Shape>(2)?;
    // Takes the place of the untracked one.
    let mut third = Tracker::<(Id, &Mass)>::new(&mut db);
    db.write::<Mass>(b, 5)?;
    assert!(first.drain(&mut db)?.entered().eq([(a, 1), (b, 2)]));
    assert!(third.drain(&mut db)?.entered().eq([(b, 5)]));
    Ok(())
}

#[test]
fn trackers_can_be_kept_in_structs() -> Result<(), Box<dyn Error>> {
    struct Bodies {
        tracker: Tracker<(Id, &'static Shape), Without<Fixed>>,
        query: query! { select id, Shape, filter !Fixed },
    }
    const fn send<T: Send + Sync>() {}
    const { send::<Bodies>() };

    let mut db = Database::new();
    let mut bodies = Bodies { tracker: Tracker::new(&mut db), query: Query::new(&db) };
    let _ = db.insert::<Shape>(1)?;
    let entered = bodies.tracker.drain(&mut db)?.entered().len();
    assert_eq!(entered, bodies.query.view(&db)?.iter().count());
    Ok(())
}

/// The edges of one relation, by source and target, and their payloads.
type EdgeSet = HashMap<(Id, Id), u32>;

/// A tracker of the edges of `R`, and the set it should be reporting on.
struct Watched<R: Relation> {
    tracker: EdgeTracker<R>,
    now: EdgeSet,
    left: EdgeSet,
    known: EdgeSet,
}

impl<R: Relation<Payload = u32>> Watched<R> {
    fn new(db: &mut Database) -> Self {
        Self { tracker: EdgeTracker::new(db), now: EdgeSet::new(), left: EdgeSet::new(), known: EdgeSet::new() }
    }

    /// Reads every edge again. A symmetric edge is held by both its ends.
    fn look(&mut self, db: &Database, ids: &[Id]) {
        let symmetric = R::RELATION.def().desc.symmetric;
        let relation = db.relation::<R>();
        let mut now = EdgeSet::new();
        for &id in ids {
            for edge in relation.edges(id) {
                let (a, b) = (id, edge.target());
                let key = if symmetric { (a.min(b), a.max(b)) } else { (a, b) };
                now.insert(key, edge.payload);
            }
        }
        for (key, &payload) in &self.now {
            if !now.contains_key(key) && self.known.contains_key(key) {
                self.left.entry(*key).or_insert(payload);
            }
        }
        self.now = now;
    }

    fn check(&mut self, db: &mut Database) -> Result<(), Box<dyn Error>> {
        let sorted = |edges: Vec<(Id, Id, u32)>| {
            let mut edges = edges;
            edges.sort_unstable();
            edges
        };
        let changes = self.tracker.drain(db)?;
        let left = changes.left().map(|(id, e)| (id, e.target(), e.payload)).collect();
        let entered = changes.entered().map(|(id, e)| (id, e.target(), e.payload)).collect();

        let new = |key: &(Id, Id)| !self.known.contains_key(key) || self.left.contains_key(key);
        let expected = self.now.iter().filter(|(key, _)| new(key)).map(|(&(a, b), &p)| (a, b, p)).collect();
        assert_eq!(sorted(entered), sorted(expected), "added");
        let expected = self.left.drain().map(|((a, b), p)| (a, b, p)).collect();
        assert_eq!(sorted(left), sorted(expected), "removed");
        self.known = self.now.clone();
        Ok(())
    }
}

/// One random change to the edges of `R`.
fn relate<R: Relation<Payload = u32>>(db: &mut Database, ids: &[Id], rng: &mut Rng, step: u32) {
    let (a, b) = (ids[rng.below(ids.len())], ids[rng.below(ids.len())]);
    match rng.below(8) {
        0 => {
            db.unrelate_all::<R>(a).unwrap();
        }
        1 => {
            let target = db.relation::<R>().edges(a).first().map(|e| e.target());
            if let Some(target) = target {
                db.unrelate::<R>(target, a).unwrap();
                db.unrelate::<R>(a, target).unwrap();
            }
        }
        2 => {
            db.set_payload::<R>(a, b, step).unwrap();
        }
        // Refused when it would close a cycle.
        _ => drop(db.relate_with::<R>(a, b, step)),
    }
}

#[test]
fn edge_drains_match_a_model_for_every_kind_of_relation() -> Result<(), Box<dyn Error>> {
    macro_rules! run {
        ($($R:ident)+) => {
            $({
                let mut rng = Rng(11);
                let mut db = Database::new();
                let mut ids = db.insert_n::<12, Shape>(|i, _| i as u32)?.to_vec();
                for step in 0..60 {
                    relate::<$R>(&mut db, &ids, &mut rng, step);
                }
                let mut watched = Watched::<$R>::new(&mut db);
                let mut late = None;
                for step in 0..6000 {
                    watched.look(&db, &ids);
                    if step == 3000 {
                        late = Some(Watched::<$R>::new(&mut db));
                    }
                    if let Some(late) = &mut late {
                        late.look(&db, &ids);
                        if rng.below(90) == 0 {
                            late.check(&mut db)?;
                        }
                    }
                    if rng.below(12) == 0 {
                        watched.check(&mut db)?;
                    }
                    if rng.below(9) == 0 {
                        db.delete(ids[rng.below(ids.len())])?;
                        ids.retain(|&id| db.is_alive(id));
                        while ids.len() < 12 {
                            ids.push(db.insert::<Shape>(step)?);
                        }
                    } else {
                        relate::<$R>(&mut db, &ids, &mut rng, step);
                    }
                }
            })+
        };
    }
    run!(Parent Rides Slot Knows Needs Spouse Pals Bond);
    Ok(())
}

#[test]
fn edge_trackers_end_with_untrack() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let [a, b, c] = db.insert_n::<3, Shape>(|i, _| i as u32)?;
    let first = EdgeTracker::<Rides>::new(&mut db);
    let mut second = EdgeTracker::<Rides>::new(&mut db);
    assert!(second.drain(&mut Database::new()).is_err());

    db.relate_with::<Rides>(a, b, 1)?;
    first.untrack(&mut db)?;
    db.relate_with::<Rides>(c, b, 2)?;
    // Takes the place of the untracked one, starting with the edges there are.
    let mut third = EdgeTracker::<Rides>::new(&mut db);
    db.unrelate::<Rides>(a, b)?;
    let sources = |edges: &mut dyn Iterator<Item = Id>| edges.collect::<Vec<_>>();
    assert_eq!(sources(&mut second.drain(&mut db)?.entered().map(|(id, _)| id)), [c]);
    assert_eq!(sources(&mut third.drain(&mut db)?.entered().map(|(id, _)| id)), [c]);
    Ok(())
}
