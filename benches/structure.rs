//! Creating, changing, deleting, and looking up records, against the same
//! work on plain `Vec`s.

use std::{hint::black_box, num::NonZeroU32, time::Duration};

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use hex_db::{Database, Id, schema};

schema! {
    pub component Pos: [f32; 3];
    pub component Vel: [f32; 3];
    pub component Mass: f32;
    pub set Body = (Pos, Vel);
    pub set Heavy = (Pos, Vel, Mass);
}

/// Records created, changed, or deleted by one run of each benchmark.
const N: usize = 10_000;

/// Records looked up by one run of each lookup benchmark.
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

fn body(i: usize) -> ([f32; 3], [f32; 3]) {
    let f = i as f32;
    ([f, f + 1.0, f + 2.0], [1.0, 0.5, 0.25])
}

/// `N` records holding `Body`, and their ids.
fn bodies() -> (Database, Vec<Id>) {
    let mut db = Database::new();
    let mut ids = slots(N);
    db.insert_many::<Body>(&mut ids, |i, _| body(i)).unwrap();
    (db, ids)
}

/// `N` records holding `Heavy`, and their ids.
fn heavies() -> (Database, Vec<Id>) {
    let mut db = Database::new();
    let mut ids = slots(N);
    db.insert_many::<Heavy>(&mut ids, |i, _| {
        let (p, v) = body(i);
        (p, v, 1.0)
    })
    .unwrap();
    (db, ids)
}

/// `count` indices below `n`, in random order, repeats allowed.
fn random_indices(n: usize, count: usize) -> Vec<usize> {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    (0..count).map(|_| (rng.next() as usize) % n).collect()
}

/// Creating records one at a time and all at once.
fn insert(c: &mut Criterion) {
    let mut group = c.benchmark_group("structure_insert");
    group.throughput(Throughput::Elements(N as u64));

    group.bench_function("plain", |b| {
        b.iter_batched(
            || (Vec::new(), Vec::new()),
            |(mut pos, mut vel)| {
                for i in 0..N {
                    let (p, v) = body(i);
                    pos.push(p);
                    vel.push(v);
                }
                (pos, vel)
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("insert", |b| {
        b.iter_batched(
            Database::new,
            |mut db| {
                for i in 0..N {
                    let _ = db.insert::<Body>(body(i)).unwrap();
                }
                db
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("insert_many", |b| {
        b.iter_batched(
            || (Database::new(), slots(N)),
            |(mut db, mut ids)| {
                db.insert_many::<Body>(&mut ids, |i, _| body(i)).unwrap();
                (db, ids)
            },
            BatchSize::LargeInput,
        )
    });
    group.finish();
}

/// Adding a component (each row moves archetype), removing it (each row
/// moves back), and writing components rows already hold (nothing moves).
fn change(c: &mut Criterion) {
    let mut group = c.benchmark_group("structure_change");
    group.throughput(Throughput::Elements(N as u64));

    group.bench_function("plain_add", |b| {
        b.iter_batched(
            || vec![None::<f32>; N],
            |mut mass| {
                for m in mass.iter_mut() {
                    *m = Some(1.0);
                }
                mass
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("add", |b| {
        b.iter_batched(
            bodies,
            |(mut db, ids)| {
                for &id in &ids {
                    db.write::<Mass>(id, 1.0).unwrap();
                }
                (db, ids)
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("remove", |b| {
        b.iter_batched(
            heavies,
            |(mut db, ids)| {
                for &id in &ids {
                    db.remove::<Mass>(id).unwrap();
                }
                (db, ids)
            },
            BatchSize::LargeInput,
        )
    });

    let mut pos: Vec<[f32; 3]> = (0..N).map(|i| body(i).0).collect();
    group.bench_function("plain_write", |b| {
        b.iter(|| {
            let x = black_box(1.0);
            for p in pos.iter_mut() {
                *p = [x, x, x];
            }
        })
    });
    let (mut db, ids) = bodies();
    group.bench_function("write_in_place", |b| {
        b.iter(|| {
            let x = black_box(1.0);
            for &id in &ids {
                db.write::<Pos>(id, [x, x, x]).unwrap();
            }
        })
    });
    group.bench_function("get_mut_in_place", |b| {
        b.iter(|| {
            let x = black_box(1.0);
            for &id in &ids {
                *db.get_mut::<&mut Pos>(id).unwrap() = [x, x, x];
            }
        })
    });
    group.finish();
}

/// Deleting every record, in creation order.
fn delete(c: &mut Criterion) {
    let mut group = c.benchmark_group("structure_delete");
    group.throughput(Throughput::Elements(N as u64));

    group.bench_function("plain", |b| {
        b.iter_batched(
            || (0..N).map(body).unzip::<_, _, Vec<_>, Vec<_>>(),
            |(mut pos, mut vel)| {
                for _ in 0..N {
                    pos.swap_remove(0);
                    vel.swap_remove(0);
                }
                (pos, vel)
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("delete", |b| {
        b.iter_batched(
            bodies,
            |(mut db, ids)| {
                for &id in &ids {
                    db.delete(id).unwrap();
                }
                (db, ids)
            },
            BatchSize::LargeInput,
        )
    });
    group.finish();
}

/// Reading and writing one component of records picked at random.
fn lookup(c: &mut Criterion) {
    let mut group = c.benchmark_group("structure_lookup");
    group.throughput(Throughput::Elements(LOOKUPS as u64));
    let picks = random_indices(N, LOOKUPS);

    let mut pos: Vec<[f32; 3]> = (0..N).map(|i| body(i).0).collect();
    group.bench_function("plain_get", |b| b.iter(|| picks.iter().map(|&i| pos[i][0]).sum::<f32>()));
    group.bench_function("plain_get_mut", |b| {
        b.iter(|| {
            for &i in &picks {
                pos[i][0] += 1.0;
            }
        })
    });

    let (mut db, ids) = bodies();
    let picked: Vec<Id> = picks.iter().map(|&i| ids[i]).collect();
    group.bench_function("get", |b| b.iter(|| picked.iter().map(|&id| db.get::<&Pos>(id).unwrap()[0]).sum::<f32>()));
    group.bench_function("get_mut", |b| {
        b.iter(|| {
            for &id in &picked {
                db.get_mut::<&mut Pos>(id).unwrap()[0] += 1.0;
            }
        })
    });
    group.finish();
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(3));
    targets = insert, change, delete, lookup
}
criterion_main!(benches);
