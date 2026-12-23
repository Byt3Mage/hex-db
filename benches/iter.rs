//! Sequential query runs against hand-written loops over plain `Vec`s.

use std::{hint::black_box, num::NonZeroU32, time::Duration};

use criterion::{BenchmarkId, Criterion, Throughput, criterion_group, criterion_main};
use hex_db::{Cascade, Database, Id, Query, Row, Tick, Up, schema};

schema! {
    pub component Pos: [f32; 3];
    pub component Vel: [f32; 3];
    pub component Mass: f32;
    pub set Body = (Pos, Vel);
    pub set Heavy = (Pos, Vel, Mass);

    pub component W0: f32;
    pub component W1: f32;
    pub component W2: f32;
    pub component W3: f32;
    pub component W4: f32;
    pub component W5: f32;
    pub component Out: f32;
    pub set Wide = (W0, W1, W2, W3, W4, W5, Out);

    pub component Data: f32;

    pub table Boost { factor: f32 }

    pub component Local: f32;
    pub component World: f32;
    pub relation ChildOf { hierarchy }
    pub set Node = (Local, World);
}

/// Declares one tag per name, and `fragmented`, which spreads records
/// holding `Data` over one archetype per tag.
macro_rules! fragments {
    ($($tag:ident),+) => {
        schema! { $(pub component $tag;)+ }

        /// `per` records holding `Data` in each of the tags' archetypes, and
        /// the same values as one `Vec` per archetype.
        fn fragmented(per: usize) -> (Database, Vec<Vec<f32>>) {
            let mut db = Database::new();
            let mut plain = vec![];
            $(
                let mut values = Vec::with_capacity(per);
                for i in 0..per {
                    let id = db.insert::<Data>(i as f32).unwrap();
                    db.write::<$tag>(id, $tag).unwrap();
                    values.push(i as f32);
                }
                plain.push(values);
            )+
            (db, plain)
        }
    };
}

fragments!(
    F00, F01, F02, F03, F04, F05, F06, F07, F08, F09, F10, F11, F12, F13, F14, F15, F16, F17, F18, F19, F20, F21, F22,
    F23, F24, F25
);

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

/// `Pos += Vel * dt` over one archetype.
fn simple(c: &mut Criterion) {
    let mut group = c.benchmark_group("iter_simple");
    for n in [10_000, 1_000_000] {
        group.throughput(Throughput::Elements(n as u64));

        let (mut pos, vel): (Vec<_>, Vec<_>) = (0..n).map(body).unzip();
        group.bench_with_input(BenchmarkId::new("plain", n), &n, |b, _| {
            b.iter(|| {
                let dt = black_box(0.016);
                for (p, v) in pos.iter_mut().zip(&vel) {
                    step(p, v, dt);
                }
            })
        });

        let mut db = Database::new();
        let mut ids = slots(n);
        db.insert_many::<Body>(&mut ids, |i, _| body(i)).unwrap();
        let mut q = Query::<(&mut Pos, &Vel)>::new(&db);

        group.bench_with_input(BenchmarkId::new("each", n), &n, |b, _| {
            b.iter(|| {
                let dt = black_box(0.016);
                q.run(&mut db).unwrap().each(|(p, v)| step(p, v, dt));
            })
        });
        group.bench_with_input(BenchmarkId::new("iter_mut", n), &n, |b, _| {
            b.iter(|| {
                let dt = black_box(0.016);
                let mut run = q.run(&mut db).unwrap();
                for (p, v) in run.iter_mut() {
                    step(p, v, dt);
                }
            })
        });
        group.bench_with_input(BenchmarkId::new("each_archetype", n), &n, |b, _| {
            b.iter(|| {
                let dt = black_box(0.016);
                q.run(&mut db).unwrap().each_archetype(Tick::ZERO, |(ps, vs)| {
                    for (p, v) in ps.iter_mut().zip(vs) {
                        step(p, v, dt);
                    }
                });
            })
        });
    }
    group.finish();
}

/// `Data *= 2` over 26 archetypes: per-archetype cost with small
/// archetypes, streaming with large ones.
fn fragmented_runs(c: &mut Criterion) {
    let mut group = c.benchmark_group("iter_fragmented");
    for per in [20, 4000] {
        group.throughput(Throughput::Elements((per * 26) as u64));
        let (mut db, mut plain) = fragmented(per);

        group.bench_with_input(BenchmarkId::new("plain", per), &per, |b, _| {
            b.iter(|| {
                let k = black_box(2.0);
                for values in &mut plain {
                    for d in values.iter_mut() {
                        *d *= k;
                    }
                }
            })
        });

        group.bench_with_input(BenchmarkId::new("plain_flatten", per), &per, |b, _| {
            b.iter(|| {
                let k = black_box(2.0);
                for d in plain.iter_mut().flatten() {
                    *d *= k;
                }
            })
        });

        let mut q = Query::<&mut Data>::new(&db);
        group.bench_with_input(BenchmarkId::new("each", per), &per, |b, _| {
            b.iter(|| {
                let k = black_box(2.0);
                q.run(&mut db).unwrap().each(|d| *d *= k);
            })
        });
        group.bench_with_input(BenchmarkId::new("iter_mut", per), &per, |b, _| {
            b.iter(|| {
                let k = black_box(2.0);
                let mut run = q.run(&mut db).unwrap();
                for d in run.iter_mut() {
                    *d *= k;
                }
            })
        });
        group.bench_with_input(BenchmarkId::new("for_each", per), &per, |b, _| {
            b.iter(|| {
                let k = black_box(2.0);
                q.run(&mut db).unwrap().iter_mut().for_each(|d| *d *= k);
            })
        });
    }
    group.finish();
}

/// Six components read, one written.
fn wide(c: &mut Criterion) {
    const N: usize = 100_000;
    let mut group = c.benchmark_group("iter_wide");
    group.throughput(Throughput::Elements(N as u64));

    let ws: [Vec<f32>; 6] = std::array::from_fn(|k| (0..N).map(|i| (i + k) as f32).collect());
    let mut out = vec![0.0f32; N];
    group.bench_function("plain", |b| {
        b.iter(|| {
            for (i, o) in out.iter_mut().enumerate() {
                *o = ws[0][i] + ws[1][i] + ws[2][i] + ws[3][i] + ws[4][i] + ws[5][i];
            }
        })
    });

    let mut db = Database::new();
    let mut ids = slots(N);
    db.insert_many::<Wide>(&mut ids, |i, _| {
        let f = i as f32;
        (f, f + 1.0, f + 2.0, f + 3.0, f + 4.0, f + 5.0, 0.0)
    })
    .unwrap();
    let mut q = Query::<(&W0, &W1, &W2, &W3, &W4, &W5, &mut Out)>::new(&db);
    group.bench_function("each", |b| {
        b.iter(|| {
            q.run(&mut db).unwrap().each(|(a, b, c, d, e, f, o)| *o = a + b + c + d + e + f);
        })
    });
    group.finish();
}

/// An optional term, present on half the rows.
fn optional(c: &mut Criterion) {
    const N: usize = 100_000;
    let mut group = c.benchmark_group("iter_option");
    group.throughput(Throughput::Elements(N as u64));

    let mut with: Vec<[f32; 3]> = (0..N / 2).map(|i| body(i).0).collect();
    let masses: Vec<f32> = (0..N / 2).map(|i| (i % 10) as f32).collect();
    let mut without: Vec<[f32; 3]> = (0..N / 2).map(|i| body(i).0).collect();
    group.bench_function("plain", |b| {
        b.iter(|| {
            for (p, m) in with.iter_mut().zip(&masses) {
                p[0] += *m;
            }
            for p in without.iter_mut() {
                p[0] += 1.0;
            }
        })
    });

    let mut db = Database::new();
    for i in 0..N {
        let (p, v) = body(i);
        if (i % 2) == 0 {
            let _ = db.insert::<Heavy>((p, v, (i % 10) as f32)).unwrap();
        } else {
            let _ = db.insert::<Body>((p, v)).unwrap();
        }
    }
    let mut q = Query::<(&mut Pos, Option<&Mass>)>::new(&db);
    group.bench_function("each", |b| {
        b.iter(|| {
            q.run(&mut db).unwrap().each(|(p, m)| p[0] += m.map_or(1.0, |m| *m));
        })
    });
    group.finish();
}

/// A table row joined to half the rows.
fn row_join(c: &mut Criterion) {
    const N: usize = 100_000;
    let mut group = c.benchmark_group("iter_row_join");
    group.throughput(Throughput::Elements(N as u64));

    let mut pos: Vec<[f32; 3]> = (0..N).map(|i| body(i).0).collect();
    let boost: Vec<Option<f32>> = (0..N).map(|i| ((i % 2) == 0).then_some(1.5)).collect();
    group.bench_function("plain", |b| {
        b.iter(|| {
            for (p, f) in pos.iter_mut().zip(&boost) {
                if let Some(f) = f {
                    p[0] *= *f;
                }
            }
        })
    });

    let mut db = Database::new();
    for i in 0..N {
        let id = db.insert::<Pos>(body(i).0).unwrap();
        if (i % 2) == 0 {
            db.put(id, Boost { factor: 1.5 }).unwrap();
        }
    }
    let mut q = Query::<(&mut Pos, Row<&Boost>)>::new(&db);
    group.bench_function("each", |b| {
        b.iter(|| {
            q.run(&mut db).unwrap().each(|(p, boost)| p[0] *= *boost.factor);
        })
    });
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

/// A random forest's nodes ordered parents first: each node's local value
/// and the position of its parent in that order (`u32::MAX` for roots).
fn forest_by_depth(parents: &[Option<usize>]) -> (Vec<f32>, Vec<u32>) {
    let mut depth = vec![0u32; parents.len()];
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
    let local = order.iter().map(|&i| ((i % 100) + 1) as f32).collect();
    let parent = order.iter().map(|&i| parents[i].map_or(u32::MAX, |p| at[p])).collect();
    (local, parent)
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

/// World values propagated down a random forest, parents first.
fn cascade(c: &mut Criterion) {
    const N: usize = 100_000;
    let mut group = c.benchmark_group("iter_cascade");
    group.throughput(Throughput::Elements(N as u64));
    let parents = forest(N);

    let (local, parent) = forest_by_depth(&parents);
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

    let mut db = forest_db(&parents);
    let mut q = Query::<(&Local, &mut World, Option<Up<ChildOf, &World>>), Cascade<ChildOf>>::new(&db);
    group.bench_function("each", |b| {
        b.iter(|| {
            q.run(&mut db).unwrap().each(|(local, world, parent)| *world = parent.map_or(*local, |p| *p + *local));
        })
    });
    group.finish();
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(3));
    targets = simple, fragmented_runs, wide, optional, row_join, cascade
}
criterion_main!(benches);
