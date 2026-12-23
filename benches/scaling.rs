//! Parallel runs on 1 to N threads, each thread count on its own rayon
//! pool, against the same work in one thread and against hand-written
//! rayon loops over plain `Vec`s. N is the machine's available parallelism.

use std::{hint::black_box, num::NonZeroU32, ops::Range, time::Duration};

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use hex_db::{Cascade, Database, Id, Query, TableQuery, Up, schema};
use rayon::{ThreadPool, ThreadPoolBuilder, prelude::*};

schema! {
    pub component Pos: [f32; 3];
    pub component Vel: [f32; 3];
    pub set Body = (Pos, Vel);

    pub component Work: f32;

    pub component Step: f32;
    pub table Score { points: f32 }

    pub component Local: f32;
    pub component World: f32;
    pub relation ChildOf { hierarchy }
    pub set Node = (Local, World);
}

/// The rows of one piece of a hand-written parallel loop, matching the
/// chunks parallel query runs cut.
const CHUNK: usize = 1024;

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

/// A pool for each thread count measured: powers of two up to the
/// machine's available parallelism, and that count itself.
fn pools() -> Vec<(usize, ThreadPool)> {
    let max = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut counts: Vec<usize> = std::iter::successors(Some(1), |&t| Some(t * 2)).take_while(|&t| t <= max).collect();
    if counts.last() != Some(&max) {
        counts.push(max);
    }
    counts
        .into_iter()
        .map(|t| {
            let pool = ThreadPoolBuilder::new().num_threads(t).build().unwrap();
            (t, pool)
        })
        .collect()
}

/// `n` slots for `insert_many` to fill.
fn slots(n: usize) -> Vec<Id> {
    vec![Id::new(0, NonZeroU32::MIN); n]
}

#[inline(always)]
fn step(p: &mut [f32; 3], v: &[f32; 3], dt: f32) {
    p[0] += v[0] * dt;
    p[1] += v[1] * dt;
    p[2] += v[2] * dt;
}

fn body(i: usize) -> ([f32; 3], [f32; 3]) {
    let f = i as f32;
    ([f, f + 1.0, f + 2.0], [1.0, 0.5, 0.25])
}

/// About 16 dependent square roots: compute-bound per row.
#[inline(always)]
fn work(x: f32) -> f32 {
    let mut v = x;
    for _ in 0..16 {
        v = ((v * 1.0001) + 0.5).sqrt();
    }
    v
}

/// `Pos += Vel * dt`: memory-bound, at sizes from where a parallel run
/// costs more than it saves to where memory bandwidth limits it. Each
/// thread count runs through `ThreadPool::install`, which costs a round trip
/// to the pool on its own; `plain_par_global` and `par_each_global` run on
/// rayon's global pool from the calling thread, as a game's systems would.
fn stream(c: &mut Criterion, pools: &[(usize, ThreadPool)]) {
    for n in [256, 4096, 1_000_000] {
        let mut group = c.benchmark_group(format!("scale_stream_{n}"));
        group.throughput(Throughput::Elements(n as u64));

        let (mut pos, vel): (Vec<_>, Vec<_>) = (0..n).map(body).unzip();
        group.bench_function("plain", |b| {
            b.iter(|| {
                let dt = black_box(0.016);
                for (p, v) in pos.iter_mut().zip(&vel) {
                    step(p, v, dt);
                }
            })
        });
        for (t, pool) in pools {
            group.bench_with_input(BenchmarkId::new("plain_par", t), t, |b, _| {
                b.iter(|| {
                    let dt = black_box(0.016);
                    pool.install(|| {
                        pos.par_iter_mut().zip(vel.par_iter()).with_min_len(CHUNK).for_each(|(p, v)| step(p, v, dt));
                    });
                })
            });
        }
        group.bench_function("plain_par_global", |b| {
            b.iter(|| {
                let dt = black_box(0.016);
                pos.par_iter_mut().zip(vel.par_iter()).with_min_len(CHUNK).for_each(|(p, v)| step(p, v, dt));
            })
        });

        let mut db = Database::new();
        db.insert_many::<Body>(&mut slots(n), |i, _| body(i)).unwrap();
        let mut q = Query::<(&mut Pos, &Vel)>::new(&db);
        group.bench_function("each", |b| {
            b.iter(|| {
                let dt = black_box(0.016);
                q.run(&mut db).unwrap().each(|(p, v)| step(p, v, dt));
            })
        });
        for (t, pool) in pools {
            group.bench_with_input(BenchmarkId::new("par_each", t), t, |b, _| {
                b.iter(|| {
                    let dt = black_box(0.016);
                    pool.install(|| q.run(&mut db).unwrap().par_each(|(p, v)| step(p, v, dt)));
                })
            });
        }
        group.bench_function("par_each_global", |b| {
            b.iter(|| {
                let dt = black_box(0.016);
                q.run(&mut db).unwrap().par_each(|(p, v)| step(p, v, dt));
            })
        });
        group.finish();
    }
}

/// `Work = work(Work)`: compute-bound.
fn compute(c: &mut Criterion, pools: &[(usize, ThreadPool)]) {
    const N: usize = 100_000;
    let mut group = c.benchmark_group("scale_compute");
    group.throughput(Throughput::Elements(N as u64));

    let mut values: Vec<f32> = (0..N).map(|i| i as f32).collect();
    group.bench_function("plain", |b| {
        b.iter(|| {
            for v in values.iter_mut() {
                *v = work(*v);
            }
        })
    });
    for (t, pool) in pools {
        group.bench_with_input(BenchmarkId::new("plain_par", t), t, |b, _| {
            b.iter(|| {
                pool.install(|| {
                    values.par_iter_mut().with_min_len(CHUNK).for_each(|v| *v = work(*v));
                });
            })
        });
    }

    let mut db = Database::new();
    db.insert_many::<Work>(&mut slots(N), |i, _| i as f32).unwrap();
    let mut q = Query::<&mut Work>::new(&db);
    group.bench_function("each", |b| b.iter(|| q.run(&mut db).unwrap().each(|v| *v = work(*v))));
    for (t, pool) in pools {
        group.bench_with_input(BenchmarkId::new("par_each", t), t, |b, _| {
            b.iter(|| pool.install(|| q.run(&mut db).unwrap().par_each(|v| *v = work(*v))))
        });
    }
    group.finish();
}

/// Each node's parent: about one in ten nodes is a root, the rest pick an
/// earlier node at random.
fn forest(n: usize) -> Vec<Option<usize>> {
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    (0..n)
        .map(|i| if (i > 0) && !rng.next().is_multiple_of(10) { Some((rng.next() as usize) % i) } else { None })
        .collect()
}

/// A random forest ordered parents first, as hand-written code would keep
/// it.
struct Levels {
    /// Each node's local value, in order.
    local: Vec<f32>,
    /// Each node's parent's position in the order, `u32::MAX` for roots.
    parent: Vec<u32>,
    /// The positions of the nodes of each depth, shallowest first.
    levels: Vec<Range<usize>>,
}

fn forest_by_depth(parents: &[Option<usize>]) -> Levels {
    let mut depth = vec![0usize; parents.len()];
    for (i, p) in parents.iter().enumerate() {
        if let Some(p) = *p {
            depth[i] = depth[p] + 1;
        }
    }
    let mut order: Vec<usize> = (0..parents.len()).collect();
    order.sort_by_key(|&i| depth[i]);
    let mut at = vec![0u32; parents.len()];
    for (k, &i) in order.iter().enumerate() {
        at[i] = k as u32;
    }
    let mut levels: Vec<Range<usize>> = vec![];
    for (k, &i) in order.iter().enumerate() {
        match levels.last_mut() {
            Some(level) if depth[order[level.start]] == depth[i] => level.end = k + 1,
            _ => levels.push(k..(k + 1)),
        }
    }
    Levels {
        local: order.iter().map(|&i| ((i % 100) + 1) as f32).collect(),
        parent: order.iter().map(|&i| parents[i].map_or(u32::MAX, |p| at[p])).collect(),
        levels,
    }
}

/// A random forest in a database, each node holding `Local` and `World`.
fn forest_db(parents: &[Option<usize>]) -> Database {
    let mut db = Database::new();
    let mut ids = Vec::with_capacity(parents.len());
    for (i, p) in parents.iter().enumerate() {
        let id = db.insert::<Node>((((i % 100) + 1) as f32, 0.0)).unwrap();
        if let Some(p) = *p {
            db.relate::<ChildOf>(id, ids[p]).unwrap();
        }
        ids.push(id);
    }
    db
}

/// World values propagated down a random forest, one depth at a time.
fn cascade(c: &mut Criterion, pools: &[(usize, ThreadPool)]) {
    const N: usize = 200_000;
    let mut group = c.benchmark_group("scale_cascade");
    group.throughput(Throughput::Elements(N as u64));
    let parents = forest(N);

    let Levels { local, parent, levels } = forest_by_depth(&parents);
    let mut world = vec![0.0f32; N];
    group.bench_function("plain", |b| {
        b.iter(|| {
            for k in 0..N {
                world[k] = match parent[k] {
                    u32::MAX => local[k],
                    p => world[p as usize] + local[k],
                };
            }
        })
    });
    for (t, pool) in pools {
        group.bench_with_input(BenchmarkId::new("plain_par", t), t, |b, _| {
            b.iter(|| {
                pool.install(|| {
                    for level in &levels {
                        let (done, rest) = world.split_at_mut(level.start);
                        rest[..level.len()].par_iter_mut().enumerate().with_min_len(CHUNK).for_each(|(j, w)| {
                            let k = level.start + j;
                            *w = match parent[k] {
                                u32::MAX => local[k],
                                p => done[p as usize] + local[k],
                            };
                        });
                    }
                });
            })
        });
    }

    let mut db = forest_db(&parents);
    let mut q = Query::<(&Local, &mut World, Option<Up<ChildOf, &World>>), Cascade<ChildOf>>::new(&db);
    group.bench_function("each", |b| {
        b.iter(|| {
            q.run(&mut db).unwrap().each(|(local, world, parent)| *world = parent.map_or(*local, |p| *p + *local));
        })
    });
    for (t, pool) in pools {
        group.bench_with_input(BenchmarkId::new("par_each", t), t, |b, _| {
            b.iter(|| {
                pool.install(|| {
                    q.run(&mut db).unwrap().par_each(|(local, world, parent)| {
                        *world = parent.map_or(*local, |p| *p + *local);
                    });
                });
            })
        });
    }
    group.finish();
}

/// `Score += Step` over a table's rows, each joined with its id's row.
fn table(c: &mut Criterion, pools: &[(usize, ThreadPool)]) {
    const N: usize = 500_000;
    let mut group = c.benchmark_group("scale_table");
    group.throughput(Throughput::Elements(N as u64));

    let mut scores: Vec<f32> = vec![0.0; N];
    let steps: Vec<f32> = (0..N).map(|i| (i % 7) as f32).collect();
    group.bench_function("plain", |b| {
        b.iter(|| {
            for (s, d) in scores.iter_mut().zip(&steps) {
                *s += *d;
            }
        })
    });
    for (t, pool) in pools {
        group.bench_with_input(BenchmarkId::new("plain_par", t), t, |b, _| {
            b.iter(|| {
                pool.install(|| {
                    scores.par_iter_mut().zip(steps.par_iter()).with_min_len(CHUNK).for_each(|(s, d)| *s += *d);
                });
            })
        });
    }

    let mut db = Database::new();
    let mut ids = slots(N);
    db.insert_many::<Step>(&mut ids, |i, _| (i % 7) as f32).unwrap();
    for &id in &ids {
        db.put(id, Score { points: 0.0 }).unwrap();
    }
    let mut q = TableQuery::<&mut Score, &Step>::new(&db);
    group.bench_function("each", |b| b.iter(|| q.run(&mut db).unwrap().each(|(s, d)| *s.points += *d)));
    for (t, pool) in pools {
        group.bench_with_input(BenchmarkId::new("par_each", t), t, |b, _| {
            b.iter(|| {
                pool.install(|| q.run(&mut db).unwrap().par_each(|(s, d)| *s.points += *d));
            })
        });
    }
    group.finish();
}

/// Collects the ids of about one row in seven after compute-bound work, in
/// row order.
fn collect(c: &mut Criterion, pools: &[(usize, ThreadPool)]) {
    const N: usize = 100_000;
    let mut group = c.benchmark_group("scale_collect");
    group.throughput(Throughput::Elements(N as u64));

    let keep = |i: usize, v: f32| (black_box(work(v)) != 0.0) && i.is_multiple_of(7);
    let mut db = Database::new();
    let mut ids = slots(N);
    db.insert_many::<Work>(&mut ids, |i, _| i as f32).unwrap();
    let values: Vec<f32> = (0..N).map(|i| i as f32).collect();
    let mut out: Vec<Id> = Vec::with_capacity(N);

    group.bench_function("plain", |b| {
        b.iter(|| {
            out.clear();
            for (&id, &v) in ids.iter().zip(&values) {
                if keep(v as usize, v) {
                    out.push(id);
                }
            }
        })
    });
    for (t, pool) in pools {
        group.bench_with_input(BenchmarkId::new("plain_par", t), t, |b, _| {
            b.iter(|| {
                out.clear();
                let pieces: Vec<Vec<Id>> = pool.install(|| {
                    ids.par_chunks(CHUNK)
                        .zip(values.par_chunks(CHUNK))
                        .fold(Vec::new, |mut found, (ids, values)| {
                            for (&id, &v) in ids.iter().zip(values) {
                                if keep(v as usize, v) {
                                    found.push(id);
                                }
                            }
                            found
                        })
                        .collect()
                });
                for mut piece in pieces {
                    out.append(&mut piece);
                }
            })
        });
    }

    let mut q = Query::<(Id, &Work)>::new(&db);
    group.bench_function("each", |b| {
        b.iter(|| {
            out.clear();
            q.view(&db).unwrap().each(|(id, &v)| {
                if keep(v as usize, v) {
                    out.push(id);
                }
            });
        })
    });
    for (t, pool) in pools {
        group.bench_with_input(BenchmarkId::new("par_fold", t), t, |b, _| {
            b.iter(|| {
                out.clear();
                pool.install(|| {
                    q.view(&db).unwrap().par_fold(
                        Vec::new,
                        |found, (id, &v)| {
                            if keep(v as usize, v) {
                                found.push(id);
                            }
                        },
                        |mut found| out.append(&mut found),
                    );
                });
            })
        });
    }
    group.finish();
}

fn scaling(c: &mut Criterion) {
    let pools = pools();
    stream(c, &pools);
    compute(c, &pools);
    cascade(c, &pools);
    table(c, &pools);
    collect(c, &pools);
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(3));
    targets = scaling
}
criterion_main!(benches);
