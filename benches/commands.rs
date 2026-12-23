//! Recording commands and flushing them, against the same changes made
//! directly and against plain `Vec` writes.

use std::{hint::black_box, num::NonZeroU32, time::Duration};

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use hex_db::{Commands, Database, Id, Query, schema};

schema! {
    pub component Hp: f32;
}

/// Records written or created by one run of each direct benchmark.
const N: usize = 10_000;

/// Rows a recording query visits.
const ROWS: usize = 100_000;

/// `n` slots for `insert_many` to fill.
fn slots(n: usize) -> Vec<Id> {
    vec![Id::new(0, NonZeroU32::MIN); n]
}

/// `n` records holding `Hp`, and their ids.
fn records(n: usize) -> (Database, Vec<Id>) {
    let mut db = Database::new();
    let mut ids = slots(n);
    db.insert_many::<Hp>(&mut ids, |i, _| i as f32).unwrap();
    (db, ids)
}

/// Writing a component every record holds: directly, and recorded then
/// flushed.
fn write(c: &mut Criterion) {
    let mut group = c.benchmark_group("commands_write");
    group.throughput(Throughput::Elements(N as u64));

    let mut hp: Vec<f32> = (0..N).map(|i| i as f32).collect();
    group.bench_function("plain", |b| {
        b.iter(|| {
            let x = black_box(1.0);
            for h in hp.iter_mut() {
                *h = x;
            }
        })
    });

    let (mut db, ids) = records(N);
    group.bench_function("direct", |b| {
        b.iter(|| {
            let x = black_box(1.0);
            for &id in &ids {
                db.write::<Hp>(id, x).unwrap();
            }
        })
    });
    group.bench_function("record_flush", |b| {
        b.iter(|| {
            let x = black_box(1.0);
            let mut cmd = db.commands();
            for &id in &ids {
                cmd.write::<Hp>(id, x);
            }
            db.flush_commands()
        })
    });
    group.finish();
}

/// Creating records: directly, and recorded (reserving their ids) then
/// flushed.
fn insert(c: &mut Criterion) {
    let mut group = c.benchmark_group("commands_insert");
    group.throughput(Throughput::Elements(N as u64));

    group.bench_function("plain", |b| {
        b.iter_batched(
            Vec::new,
            |mut hp| {
                for i in 0..N {
                    hp.push(i as f32);
                }
                hp
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("direct", |b| {
        b.iter_batched(
            Database::new,
            |mut db| {
                for i in 0..N {
                    let _ = db.insert::<Hp>(i as f32).unwrap();
                }
                db
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("record_flush", |b| {
        b.iter_batched(
            Database::new,
            |mut db| {
                let mut cmd = db.commands();
                for i in 0..N {
                    let _ = cmd.insert::<Hp>(i as f32).unwrap();
                }
                db.flush_commands();
                db
            },
            BatchSize::LargeInput,
        )
    });
    group.finish();
}

/// A query recording a write for every row it visits, then the flush.
fn query(c: &mut Criterion) {
    let mut group = c.benchmark_group("commands_query");
    group.throughput(Throughput::Elements(ROWS as u64));

    let mut hp: Vec<f32> = (0..ROWS).map(|i| i as f32).collect();
    group.bench_function("plain", |b| {
        b.iter(|| {
            for h in hp.iter_mut() {
                *h -= 1.0;
            }
        })
    });

    let (mut db, _) = records(ROWS);
    let mut q = Query::<(Id, &Hp, Commands)>::new(&db);
    group.bench_function("each_flush", |b| {
        b.iter(|| {
            q.run(&mut db).unwrap().each(|(id, hp, mut cmd)| cmd.write::<Hp>(id, *hp - 1.0));
            db.flush_commands()
        })
    });

    #[cfg(feature = "parallel")]
    group.bench_function("par_each_flush", |b| {
        b.iter(|| {
            q.run(&mut db).unwrap().par_each(|(id, hp, mut cmd)| cmd.write::<Hp>(id, *hp - 1.0));
            db.flush_commands()
        })
    });
    group.finish();
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(3));
    targets = write, insert, query
}
criterion_main!(benches);
