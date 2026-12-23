//! Declared tables: putting, reading, and evicting rows by id, and table
//! queries, against the same work on plain `Vec`s.

use std::{num::NonZeroU32, time::Duration};

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use hex_db::{Database, Id, TableQuery, schema};

schema! {
    pub component Unit: f32;
    pub component Red;
    pub component Green;
    pub component Blue;

    pub table Score { points: f32, hits: u32 }

    #[rows]
    pub table Spot { x: f32, y: f32 }

    pub set RedUnit = (Unit, Red);
    pub set GreenUnit = (Unit, Green);
    pub set BlueUnit = (Unit, Blue);
}

/// Rows put or evicted by one run of each benchmark.
const N: usize = 10_000;

/// Rows a table query visits.
const ROWS: usize = 100_000;

/// Rows read by one run of each lookup benchmark.
const LOOKUPS: usize = 1_000;

/// A small deterministic generator.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// `n` slots for `insert_many` to fill.
fn slots(n: usize) -> Vec<Id> {
    vec![Id::new(0, NonZeroU32::MIN); n]
}

/// `n` records holding `Unit`, and their ids.
fn records(n: usize) -> (Database, Vec<Id>) {
    let mut db = Database::new();
    let mut ids = slots(n);
    db.insert_many::<Unit>(&mut ids, |i, _| i as f32).unwrap();
    (db, ids)
}

/// `records`, each with a row in `Score` and in `Spot`.
fn scored(n: usize) -> (Database, Vec<Id>) {
    let (mut db, ids) = records(n);
    for (i, &id) in ids.iter().enumerate() {
        db.put(id, Score { points: i as f32, hits: 0 }).unwrap();
        db.put(id, Spot { x: i as f32, y: 0.0 }).unwrap();
    }
    (db, ids)
}

/// Putting new rows, replacing rows, and evicting them, in a column table
/// and a row table.
fn put(c: &mut Criterion) {
    let mut group = c.benchmark_group("tables_put");
    group.throughput(Throughput::Elements(N as u64));

    group.bench_function("plain_new", |b| {
        b.iter_batched(
            || vec![None; N],
            |mut rows| {
                for (i, r) in rows.iter_mut().enumerate() {
                    *r = Some((i as f32, 0u32));
                }
                rows
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("columns_new", |b| {
        b.iter_batched(
            || records(N),
            |(mut db, ids)| {
                for (i, &id) in ids.iter().enumerate() {
                    db.put(id, Score { points: i as f32, hits: 0 }).unwrap();
                }
                (db, ids)
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("rows_new", |b| {
        b.iter_batched(
            || records(N),
            |(mut db, ids)| {
                for (i, &id) in ids.iter().enumerate() {
                    db.put(id, Spot { x: i as f32, y: 0.0 }).unwrap();
                }
                (db, ids)
            },
            BatchSize::LargeInput,
        )
    });

    let (mut db, ids) = scored(N);
    group.bench_function("columns_replace", |b| {
        b.iter(|| {
            for (i, &id) in ids.iter().enumerate() {
                db.put(id, Score { points: i as f32, hits: 1 }).unwrap();
            }
        })
    });

    group.bench_function("plain_evict", |b| {
        b.iter_batched(
            || vec![Some((0.0f32, 0u32)); N],
            |mut rows| {
                for r in rows.iter_mut() {
                    *r = None;
                }
                rows
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("columns_evict", |b| {
        b.iter_batched(
            || scored(N),
            |(mut db, ids)| {
                for &id in &ids {
                    db.evict::<Score>(id);
                }
                (db, ids)
            },
            BatchSize::LargeInput,
        )
    });
    group.finish();
}

/// Reading the rows of records picked at random.
fn row(c: &mut Criterion) {
    let mut group = c.benchmark_group("tables_row");
    group.throughput(Throughput::Elements(LOOKUPS as u64));
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let picks: Vec<usize> = (0..LOOKUPS).map(|_| (rng.next() as usize) % N).collect();

    let plain: Vec<Option<(f32, u32)>> = (0..N).map(|i| Some((i as f32, 0))).collect();
    group.bench_function("plain", |b| b.iter(|| picks.iter().map(|&i| plain[i].map_or(0.0, |(p, _)| p)).sum::<f32>()));

    let (db, ids) = scored(N);
    let picked: Vec<Id> = picks.iter().map(|&i| ids[i]).collect();
    group.bench_function("columns", |b| {
        b.iter(|| picked.iter().map(|&id| db.row::<Score>(id).map_or(0.0, |s| s.points)).sum::<f32>())
    });
    group.bench_function("rows", |b| {
        b.iter(|| picked.iter().map(|&id| db.row::<Spot>(id).map_or(0.0, |s| s.x)).sum::<f32>())
    });
    group.finish();
}

/// Visiting every row of a table, alone and joined with each id's
/// component.
fn query(c: &mut Criterion) {
    let mut group = c.benchmark_group("tables_query");
    group.throughput(Throughput::Elements(ROWS as u64));

    let mut points: Vec<f32> = (0..ROWS).map(|i| i as f32).collect();
    let units: Vec<f32> = (0..ROWS).map(|i| i as f32).collect();
    group.bench_function("plain", |b| {
        b.iter(|| {
            for p in points.iter_mut() {
                *p += 1.0;
            }
        })
    });
    group.bench_function("plain_join", |b| {
        b.iter(|| {
            for (p, u) in points.iter_mut().zip(&units) {
                *p += *u;
            }
        })
    });

    let (mut db, _) = scored(ROWS);
    let mut alone = TableQuery::<&mut Score>::new(&db);
    group.bench_function("each", |b| b.iter(|| alone.run(&mut db).unwrap().each(|(s, ())| *s.points += 1.0)));
    let mut joined = TableQuery::<&mut Score, &Unit>::new(&db);
    group.bench_function("each_join", |b| b.iter(|| joined.run(&mut db).unwrap().each(|(s, u)| *s.points += *u)));

    // The same join, with consecutive rows' ids in four archetypes, picked
    // at random, as rows put over a game's life end up.
    let mut mixed = Database::new();
    let mut rng = Rng(0x9e37);
    for i in 0..ROWS {
        let unit = i as f32;
        let id = match rng.next() % 4 {
            0 => mixed.insert::<Unit>(unit),
            1 => mixed.insert::<RedUnit>((unit, Red)),
            2 => mixed.insert::<GreenUnit>((unit, Green)),
            _ => mixed.insert::<BlueUnit>((unit, Blue)),
        }
        .unwrap();
        mixed.put(id, Score { points: unit, hits: 0 }).unwrap();
    }
    let mut joined = TableQuery::<&mut Score, &Unit>::new(&mixed);
    group.bench_function("each_join_mixed", |b| {
        b.iter(|| joined.run(&mut mixed).unwrap().each(|(s, u)| *s.points += *u))
    });
    group.finish();
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(3));
    targets = put, row, query
}
criterion_main!(benches);
