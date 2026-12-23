//! What tracking costs: each change with nothing tracked, then with one
//! tracker of what it changes, and draining. Every benchmark keeps one
//! database, undoing its changes and draining outside the timing, so logs
//! have the room they keep between the frames of an application. Components
//! and edges are removed last to first: each row removed is then the last of
//! its archetype, so rows stay in the same order from run to run.

use std::{
    hint::black_box,
    num::NonZeroU32,
    time::{Duration, Instant},
};

use criterion::{BenchmarkGroup, Criterion, Throughput, criterion_group, criterion_main, measurement::WallTime};
use hex_db::{Database, EdgeTracker, Id, Relation, Tracker, schema};

schema! {
    pub component Pos: [f32; 3];
    pub component Vel: [f32; 3];
    pub component Mass: f32;
    pub set Body = (Pos, Vel);

    pub relation ChildOf { hierarchy }
    pub relation Knows { targets: many }
}

/// Records or edges changed by one run of each benchmark.
const N: usize = 10_000;

type Bodies = Tracker<(Id, &'static Pos)>;
type Masses = Tracker<(Id, &'static Mass)>;

fn body(i: usize) -> ([f32; 3], [f32; 3]) {
    let f = i as f32;
    ([f, f + 1.0, f + 2.0], [1.0, 0.5, 0.25])
}

/// `N` slots for `insert_many` to fill.
fn slots() -> Vec<Id> {
    vec![Id::new(0, NonZeroU32::MIN); N]
}

fn create(db: &mut Database, ids: &mut [Id]) {
    db.insert_many::<Body>(ids, |i, _| body(i)).unwrap();
}

fn delete(db: &mut Database, ids: &[Id]) {
    for &id in ids {
        db.delete(id).unwrap();
    }
}

/// Benchmarks the time `run` returns, called once per iteration.
fn bench(group: &mut BenchmarkGroup<'_, WallTime>, name: &str, mut run: impl FnMut() -> Duration) {
    group.bench_function(name, |b| b.iter_custom(|iters| (0..iters).map(|_| run()).sum()));
}

/// The time `f` takes.
fn time(f: impl FnOnce()) -> Duration {
    let start = Instant::now();
    f();
    start.elapsed()
}

/// Creating, changing, and deleting records.
fn records(c: &mut Criterion) {
    let mut group = c.benchmark_group("trackers_records");
    group.throughput(Throughput::Elements(N as u64));

    for tracked in [false, true] {
        let name = |op: &str| format!("{op}/{}", if tracked { "tracked" } else { "untracked" });
        let mut db = Database::new();
        let mut trackers: Option<(Bodies, Masses)> = tracked.then(|| (Tracker::new(&mut db), Tracker::new(&mut db)));
        let mut drain = |db: &mut Database| {
            if let Some((bodies, masses)) = &mut trackers {
                black_box(bodies.drain(db).unwrap().left().len());
                black_box(masses.drain(db).unwrap().left().len());
            }
        };
        let mut ids = slots();

        bench(&mut group, &name("insert"), || {
            let elapsed = time(|| {
                for (i, id) in ids.iter_mut().enumerate() {
                    *id = db.insert::<Body>(body(i)).unwrap();
                }
            });
            drain(&mut db);
            delete(&mut db, &ids);
            drain(&mut db);
            elapsed
        });
        bench(&mut group, &name("insert_many"), || {
            let elapsed = time(|| create(&mut db, &mut ids));
            drain(&mut db);
            delete(&mut db, &ids);
            drain(&mut db);
            elapsed
        });
        bench(&mut group, &name("delete"), || {
            create(&mut db, &mut ids);
            drain(&mut db);
            let elapsed = time(|| delete(&mut db, &ids));
            drain(&mut db);
            elapsed
        });

        create(&mut db, &mut ids);
        let add = |db: &mut Database| {
            for &id in &ids {
                db.write::<Mass>(id, 1.0).unwrap();
            }
        };
        let remove = |db: &mut Database| {
            for &id in ids.iter().rev() {
                db.remove::<Mass>(id).unwrap();
            }
        };
        bench(&mut group, &name("add"), || {
            let elapsed = time(|| add(&mut db));
            drain(&mut db);
            remove(&mut db);
            drain(&mut db);
            elapsed
        });
        bench(&mut group, &name("remove"), || {
            add(&mut db);
            drain(&mut db);
            let elapsed = time(|| remove(&mut db));
            drain(&mut db);
            elapsed
        });
    }
    group.finish();
}

/// Draining a tracker of ids, by what happened since the last drain.
fn drains(c: &mut Criterion) {
    let mut group = c.benchmark_group("trackers_drain");
    group.throughput(Throughput::Elements(N as u64));

    let mut db = Database::new();
    let mut bodies = Bodies::new(&mut db);
    let mut ids = slots();
    let drain = |bodies: &mut Bodies, db: &mut Database| {
        let changes = bodies.drain(db).unwrap();
        black_box((changes.left().len(), changes.entered().len()));
    };

    bench(&mut group, "entered", || {
        create(&mut db, &mut ids);
        let elapsed = time(|| drain(&mut bodies, &mut db));
        delete(&mut db, &ids);
        drain(&mut bodies, &mut db);
        elapsed
    });
    bench(&mut group, "left", || {
        create(&mut db, &mut ids);
        drain(&mut bodies, &mut db);
        delete(&mut db, &ids);
        time(|| drain(&mut bodies, &mut db))
    });
    // Half of the ids replaced by new ones, one after another.
    bench(&mut group, "mixed", || {
        create(&mut db, &mut ids);
        drain(&mut bodies, &mut db);
        for (i, id) in ids[..N / 2].iter_mut().enumerate() {
            db.delete(*id).unwrap();
            *id = db.insert::<Body>(body(i)).unwrap();
        }
        let elapsed = time(|| drain(&mut bodies, &mut db));
        delete(&mut db, &ids);
        drain(&mut bodies, &mut db);
        elapsed
    });
    group.finish();

    let mut group = c.benchmark_group("trackers_drain_unchanged");
    create(&mut db, &mut ids);
    drain(&mut bodies, &mut db);
    group.bench_function("tracking 10,000 ids", |b| b.iter(|| drain(&mut bodies, &mut db)));
    group.finish();
}

/// Adding and removing the edges of `R`, and draining a tracker of them.
fn edges<R: Relation<Payload: Default>>(c: &mut Criterion, relation: &str) {
    let mut group = c.benchmark_group(format!("trackers_edges_{relation}"));
    group.throughput(Throughput::Elements(N as u64));

    for tracked in [false, true] {
        let name = |op: &str| format!("{op}/{}", if tracked { "tracked" } else { "untracked" });
        let mut db = Database::new();
        let [mut sources, mut targets, mut others] = [slots(), slots(), slots()];
        for ids in [&mut sources, &mut targets, &mut others] {
            create(&mut db, ids);
        }
        let mut tracker = tracked.then(|| EdgeTracker::<R>::new(&mut db));
        let mut drain = |db: &mut Database| {
            if let Some(tracker) = &mut tracker {
                black_box(tracker.drain(db).unwrap().left().len());
            }
        };
        let relate = |db: &mut Database, targets: &[Id]| {
            for (&source, &target) in sources.iter().zip(targets) {
                db.relate::<R>(source, target).unwrap();
            }
        };
        let unrelate = |db: &mut Database, targets: &[Id]| {
            for (&source, &target) in sources.iter().zip(targets).rev() {
                db.unrelate::<R>(source, target).unwrap();
            }
        };

        bench(&mut group, &name("relate"), || {
            let elapsed = time(|| relate(&mut db, &targets));
            drain(&mut db);
            unrelate(&mut db, &targets);
            drain(&mut db);
            elapsed
        });
        bench(&mut group, &name("unrelate"), || {
            relate(&mut db, &targets);
            drain(&mut db);
            let elapsed = time(|| unrelate(&mut db, &targets));
            drain(&mut db);
            elapsed
        });
        if !tracked {
            continue;
        }

        bench(&mut group, "drain_entered", || {
            relate(&mut db, &targets);
            let elapsed = time(|| drain(&mut db));
            unrelate(&mut db, &targets);
            drain(&mut db);
            elapsed
        });
        // Every source moved to another target.
        bench(&mut group, "drain_moved", || {
            relate(&mut db, &targets);
            drain(&mut db);
            unrelate(&mut db, &targets);
            relate(&mut db, &others);
            let elapsed = time(|| drain(&mut db));
            unrelate(&mut db, &others);
            drain(&mut db);
            elapsed
        });
    }
    group.finish();
}

fn relations(c: &mut Criterion) {
    edges::<ChildOf>(c, "one");
    edges::<Knows>(c, "many");
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(3));
    targets = records, drains, relations
}
criterion_main!(benches);
