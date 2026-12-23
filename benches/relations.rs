//! Relating, unrelating, reparenting, reading edges, and deleting related
//! records, against the same work on plain adjacency lists.

use std::{num::NonZeroU32, time::Duration};

use criterion::{BatchSize, Criterion, Throughput, criterion_group, criterion_main};
use hex_db::{Database, Id, Query, Row, schema};

schema! {
    pub component Unit: f32;

    pub relation Parent { targets: one }
    pub relation Likes { payload: f32 }
    pub relation ChildOf { hierarchy }
}

/// Declares relations no record uses, so that deleting a related record
/// walks as many relations as a game with a fuller schema would.
macro_rules! unused_relations {
    ($($rel:ident),+) => {
        schema! { $(pub relation $rel {})+ }
    };
}

unused_relations!(R00, R01, R02, R03, R04, R05, R06, R07, R08, R09, R10, R11, R12, R13, R14, R15);

/// Sources related by one run of each benchmark.
const N: usize = 10_000;

/// Targets the sources relate to.
const TARGETS: usize = 1_000;

/// Edges per source in a relation with many targets.
const FAN: usize = 4;

/// `n` slots for `insert_many` to fill.
fn slots(n: usize) -> Vec<Id> {
    vec![Id::new(0, NonZeroU32::MIN); n]
}

/// The target of source `i`'s `k`th edge; the `FAN` targets of a source
/// are distinct.
fn target(i: usize, k: usize) -> usize {
    ((i * 7) + (k * 13)) % TARGETS
}

/// `N` sources and `TARGETS` targets, all holding `Unit`.
fn records() -> (Database, Vec<Id>, Vec<Id>) {
    let mut db = Database::new();
    let mut sources = slots(N);
    let mut targets = slots(TARGETS);
    db.insert_many::<Unit>(&mut sources, |i, _| i as f32).unwrap();
    db.insert_many::<Unit>(&mut targets, |i, _| i as f32).unwrap();
    (db, sources, targets)
}

/// `records`, each source related to one target in `Parent`.
fn parented() -> (Database, Vec<Id>, Vec<Id>) {
    let (mut db, sources, targets) = records();
    for (i, &s) in sources.iter().enumerate() {
        db.relate::<Parent>(s, targets[target(i, 0)]).unwrap();
    }
    (db, sources, targets)
}

/// `records`, each source related to `FAN` targets in `Likes`.
fn liking() -> (Database, Vec<Id>, Vec<Id>) {
    let (mut db, sources, targets) = records();
    for (i, &s) in sources.iter().enumerate() {
        for k in 0..FAN {
            db.relate_with::<Likes>(s, targets[target(i, k)], k as f32).unwrap();
        }
    }
    (db, sources, targets)
}

/// Plain adjacency: each source's targets and each target's sources.
struct Adjacency {
    forward: Vec<Vec<(u32, f32)>>,
    reverse: Vec<Vec<u32>>,
}

impl Adjacency {
    fn empty() -> Self {
        Self { forward: vec![vec![]; N], reverse: vec![vec![]; TARGETS] }
    }

    fn relate(&mut self, s: usize, t: usize, payload: f32) {
        self.forward[s].push((t as u32, payload));
        self.reverse[t].push(s as u32);
    }

    fn unrelate(&mut self, s: usize, t: usize) {
        let forward = &mut self.forward[s];
        if let Some(at) = forward.iter().position(|&(x, _)| x as usize == t) {
            forward.remove(at);
        }
        let reverse = &mut self.reverse[t];
        if let Some(at) = reverse.iter().position(|&x| x as usize == s) {
            reverse.swap_remove(at);
        }
    }

    /// Each source related to `fan` targets.
    fn filled(fan: usize) -> Self {
        let mut adjacency = Self::empty();
        for s in 0..N {
            for k in 0..fan {
                adjacency.relate(s, target(s, k), k as f32);
            }
        }
        adjacency
    }
}

/// Relating each source to one target, and to `FAN` targets.
fn relate(c: &mut Criterion) {
    let mut group = c.benchmark_group("relations_relate");
    group.throughput(Throughput::Elements(N as u64));

    group.bench_function("plain_one", |b| {
        b.iter_batched(
            Adjacency::empty,
            |mut adjacency| {
                for s in 0..N {
                    adjacency.relate(s, target(s, 0), 0.0);
                }
                adjacency
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("one", |b| {
        b.iter_batched(
            records,
            |(mut db, sources, targets)| {
                for (i, &s) in sources.iter().enumerate() {
                    db.relate::<Parent>(s, targets[target(i, 0)]).unwrap();
                }
                (db, sources, targets)
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("plain_many", |b| {
        b.iter_batched(
            Adjacency::empty,
            |mut adjacency| {
                for s in 0..N {
                    for k in 0..FAN {
                        adjacency.relate(s, target(s, k), k as f32);
                    }
                }
                adjacency
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("many", |b| {
        b.iter_batched(
            records,
            |(mut db, sources, targets)| {
                for (i, &s) in sources.iter().enumerate() {
                    for k in 0..FAN {
                        db.relate_with::<Likes>(s, targets[target(i, k)], k as f32).unwrap();
                    }
                }
                (db, sources, targets)
            },
            BatchSize::LargeInput,
        )
    });
    group.finish();
}

/// Removing every edge `relate` added.
fn unrelate(c: &mut Criterion) {
    let mut group = c.benchmark_group("relations_unrelate");
    group.throughput(Throughput::Elements(N as u64));

    group.bench_function("plain_one", |b| {
        b.iter_batched(
            || Adjacency::filled(1),
            |mut adjacency| {
                for s in 0..N {
                    adjacency.unrelate(s, target(s, 0));
                }
                adjacency
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("one", |b| {
        b.iter_batched(
            parented,
            |(mut db, sources, targets)| {
                for (i, &s) in sources.iter().enumerate() {
                    db.unrelate::<Parent>(s, targets[target(i, 0)]).unwrap();
                }
                (db, sources, targets)
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("plain_many", |b| {
        b.iter_batched(
            || Adjacency::filled(FAN),
            |mut adjacency| {
                for s in 0..N {
                    for k in 0..FAN {
                        adjacency.unrelate(s, target(s, k));
                    }
                }
                adjacency
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("many", |b| {
        b.iter_batched(
            liking,
            |(mut db, sources, targets)| {
                for (i, &s) in sources.iter().enumerate() {
                    for k in 0..FAN {
                        db.unrelate::<Likes>(s, targets[target(i, k)]).unwrap();
                    }
                }
                (db, sources, targets)
            },
            BatchSize::LargeInput,
        )
    });
    group.finish();
}

/// A hierarchy of `TARGETS` roots, each with one anchor and `N / TARGETS`
/// movers as children.
struct Tree {
    db: Database,
    roots: Vec<Id>,
    anchors: Vec<Id>,
    movers: Vec<Id>,
}

fn tree() -> Tree {
    let (mut db, movers, roots) = records();
    let mut anchors = slots(TARGETS);
    db.insert_many::<Unit>(&mut anchors, |i, _| i as f32).unwrap();
    for (r, &a) in anchors.iter().enumerate() {
        db.relate::<ChildOf>(a, roots[r]).unwrap();
    }
    for (i, &m) in movers.iter().enumerate() {
        db.relate::<ChildOf>(m, roots[i % TARGETS]).unwrap();
    }
    Tree { db, roots, anchors, movers }
}

/// Plain parent and child lists for `tree`'s movers, with no depths kept.
struct PlainTree {
    parent: Vec<u32>,
    children: Vec<Vec<u32>>,
}

impl PlainTree {
    fn new() -> Self {
        let mut children = vec![vec![]; TARGETS];
        let parent = (0..N)
            .map(|m| {
                let r = m % TARGETS;
                children[r].push(m as u32);
                r as u32
            })
            .collect();
        Self { parent, children }
    }

    fn reparent(&mut self, m: usize, to: usize) {
        let from = self.parent[m] as usize;
        let list = &mut self.children[from];
        if let Some(at) = list.iter().position(|&x| x as usize == m) {
            list.swap_remove(at);
        }
        self.children[to].push(m as u32);
        self.parent[m] = to as u32;
    }
}

/// Moving every mover to another root (its depth stays) and under another
/// root's anchor (its row moves to the next depth's archetype).
fn reparent(c: &mut Criterion) {
    let mut group = c.benchmark_group("relations_reparent");
    group.throughput(Throughput::Elements(N as u64));

    group.bench_function("plain", |b| {
        b.iter_batched(
            PlainTree::new,
            |mut tree| {
                for m in 0..N {
                    tree.reparent(m, ((m % TARGETS) + 1) % TARGETS);
                }
                tree
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("same_depth", |b| {
        b.iter_batched(
            tree,
            |mut t| {
                for (i, &m) in t.movers.iter().enumerate() {
                    let root = t.roots[((i % TARGETS) + 1) % TARGETS];
                    t.db.relate::<ChildOf>(m, root).unwrap();
                }
                t
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("deeper", |b| {
        b.iter_batched(
            tree,
            |mut t| {
                for (i, &m) in t.movers.iter().enumerate() {
                    let anchor = t.anchors[((i % TARGETS) + 1) % TARGETS];
                    t.db.relate::<ChildOf>(m, anchor).unwrap();
                }
                t
            },
            BatchSize::LargeInput,
        )
    });
    group.finish();
}

/// Summing the payloads of every source's edges.
fn read(c: &mut Criterion) {
    let mut group = c.benchmark_group("relations_read");
    group.throughput(Throughput::Elements((N * FAN) as u64));

    let adjacency = Adjacency::filled(FAN);
    group.bench_function("plain", |b| {
        b.iter(|| adjacency.forward.iter().map(|edges| edges.iter().map(|&(_, p)| p).sum::<f32>()).sum::<f32>())
    });

    let (db, _, _) = liking();
    let mut q = Query::<Row<&Likes>>::new(&db);
    group.bench_function("rows", |b| {
        b.iter(|| {
            let mut total = 0.0f32;
            q.view(&db).unwrap().each(|edges| total += edges.iter().map(|e| e.payload).sum::<f32>());
            total
        })
    });
    group.finish();
}

/// Deleting records with no edges, sources with one edge each, and
/// targets whose sources then lose their edge.
fn delete(c: &mut Criterion) {
    let mut group = c.benchmark_group("relations_delete");

    group.throughput(Throughput::Elements(N as u64));
    group.bench_function("plain_sources", |b| {
        b.iter_batched(
            || Adjacency::filled(1),
            |mut adjacency| {
                for s in 0..N {
                    adjacency.unrelate(s, target(s, 0));
                }
                adjacency
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("no_edges", |b| {
        b.iter_batched(
            records,
            |(mut db, sources, targets)| {
                for &s in &sources {
                    db.delete(s).unwrap();
                }
                (db, sources, targets)
            },
            BatchSize::LargeInput,
        )
    });
    group.bench_function("sources", |b| {
        b.iter_batched(
            parented,
            |(mut db, sources, targets)| {
                for &s in &sources {
                    db.delete(s).unwrap();
                }
                (db, sources, targets)
            },
            BatchSize::LargeInput,
        )
    });

    group.throughput(Throughput::Elements(TARGETS as u64));
    group.bench_function("targets", |b| {
        b.iter_batched(
            parented,
            |(mut db, sources, targets)| {
                for &t in &targets {
                    db.delete(t).unwrap();
                }
                (db, sources, targets)
            },
            BatchSize::LargeInput,
        )
    });
    group.finish();
}

criterion_group! {
    name = benches;
    config = Criterion::default()
        .warm_up_time(Duration::from_secs(1))
        .measurement_time(Duration::from_secs(3));
    targets = relate, unrelate, reparent, read, delete
}
criterion_main!(benches);
