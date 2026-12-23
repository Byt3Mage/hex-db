use std::{
    error::Error,
    sync::atomic::{AtomicU64, Ordering},
};

use hex_db::{Cascade, Commands, Database, Id, Query, QuerySet, Row, TableQuery, Up, With, Without, schema};

schema! {
    pub component Value: u64;
    pub component Step: u64;
    pub component Odd;
    pub component Last: u64;

    pub component Local: u64;
    pub component World: u64;
    pub relation ChildOf { hierarchy }

    pub table Score { points: u64 }
    pub set Counted = (Value, Step);
    pub set CountedOdd = (Value, Step, Odd);
    pub set Node = (Local, World);
}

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

/// `n` records split across two archetypes.
fn counted(n: u64) -> Result<(Database, Vec<Id>), Box<dyn Error>> {
    let mut db = Database::new();
    let mut ids = vec![];
    for i in 0..n {
        let id =
            if (i % 3) == 0 { db.insert::<CountedOdd>((i, i % 7, Odd))? } else { db.insert::<Counted>((i, i % 7))? };
        ids.push(id);
    }
    Ok((db, ids))
}

/// Holds a thread back on the lowest values, so the pieces a parallel run
/// reaches first finish last.
fn finish_late(value: u64) {
    if value < 1024 {
        let start = std::time::Instant::now();
        while start.elapsed() < std::time::Duration::from_micros(20) {
            std::hint::spin_loop();
        }
    }
}

#[test]
fn par_each_matches_each_around_chunk_sizes() -> Result<(), Box<dyn Error>> {
    for n in [0, 1, 1023, 1024, 1025, 2049, 5000] {
        let (mut par, _) = counted(n)?;
        let (mut seq, _) = counted(n)?;
        Query::<(&mut Value, &Step)>::new(&par).run(&mut par)?.par_each(|(v, s)| *v = (*v * 3) + *s);
        Query::<(&mut Value, &Step)>::new(&seq).run(&mut seq)?.each(|(v, s)| *v = (*v * 3) + *s);
        let a: Vec<u64> = Query::<&Value>::new(&par).view(&par)?.iter().copied().collect();
        let b: Vec<u64> = Query::<&Value>::new(&seq).view(&seq)?.iter().copied().collect();
        assert_eq!(a, b, "{n} records");
    }
    Ok(())
}

#[test]
fn par_read_sees_every_row_once() -> Result<(), Box<dyn Error>> {
    let (db, _) = counted(4000)?;
    let sum = AtomicU64::new(0);
    let rows = AtomicU64::new(0);
    Query::<&Value, Without<Odd>>::new(&db).view(&db)?.par_each(|v| {
        sum.fetch_add(*v, Ordering::Relaxed);
        rows.fetch_add(1, Ordering::Relaxed);
    });
    let expected: u64 = (0..4000).filter(|i| (i % 3) != 0).sum();
    assert_eq!(sum.into_inner(), expected);
    assert_eq!(rows.into_inner(), 4000 - 1334);
    Ok(())
}

/// A random forest of `n` nodes, with each node's parent picked among the
/// earlier ones.
fn forest(n: usize, seed: u64) -> Result<(Database, Vec<Id>), Box<dyn Error>> {
    let mut rng = Rng(seed);
    let mut db = Database::new();
    let mut ids: Vec<Id> = vec![];
    for i in 0..n {
        let id = db.insert::<Node>(((rng.next() % 100) + 1, 0))?;
        if (i > 0) && !rng.next().is_multiple_of(10) {
            let parent = ids[(rng.next() as usize) % ids.len()];
            db.relate::<ChildOf>(id, parent)?;
        }
        ids.push(id);
    }
    Ok((db, ids))
}

type Pass = Query<(&'static Local, &'static mut World, Option<Up<ChildOf, &'static World>>), Cascade<ChildOf>>;

#[test]
fn cascades_run_in_parallel_one_depth_at_a_time() -> Result<(), Box<dyn Error>> {
    for seed in [7, 99, 12345] {
        let (mut par, ids) = forest(20_000, seed)?;
        let (mut seq, _) = forest(20_000, seed)?;
        Pass::new(&par).run(&mut par)?.par_each(|(local, world, parent)| {
            *world = parent.map_or(*local, |p| *p + *local);
        });
        Pass::new(&seq).run(&mut seq)?.each(|(local, world, parent)| {
            *world = parent.map_or(*local, |p| *p + *local);
        });
        for &id in &ids {
            assert_eq!(*par.get::<&World>(id)?, *seq.get::<&World>(id)?);
        }
    }
    Ok(())
}

#[test]
fn par_each_records_commands_in_row_order() -> Result<(), Box<dyn Error>> {
    let (mut db, _) = counted(5000)?;
    let sink = db.insert::<Last>(0)?;
    let mut last_in_order = 0;
    Query::<&Value>::new(&db).view(&db)?.iter().for_each(|v| last_in_order = *v);

    Query::<(&Value, Commands)>::new(&db).run(&mut db)?.par_each(|(v, mut c)| c.write::<Last>(sink, *v));
    assert_eq!(db.flush_commands(), 0);
    assert_eq!(*db.get::<&Last>(sink)?, last_in_order);

    Query::<(Id, &Step, Commands), With<Odd>>::new(&db)
        .run(&mut db)?
        .par_each(|(id, s, mut c)| c.put(id, Score { points: *s }));
    db.flush_commands();
    let scored = Query::<Row<&Score>>::new(&db).view(&db)?.iter().count();
    assert_eq!(scored, 1667);

    let made = AtomicU64::new(0);
    Query::<(&Step, Commands), With<Odd>>::new(&db).run(&mut db)?.par_each(|(s, mut c)| {
        let _ = c.insert::<Value>(*s).unwrap();
        made.fetch_add(1, Ordering::Relaxed);
    });
    let before = db.live_count();
    assert_eq!(db.flush_commands(), 0);
    assert_eq!(db.live_count(), before + (made.into_inner() as u32));
    Ok(())
}

/// A cascading pass recording a command per row records them in the order
/// the sequential pass does, depth by depth.
#[test]
fn par_each_records_cascades_in_order() -> Result<(), Box<dyn Error>> {
    let mut seed = Rng(0x2545_f491_4f6c_dd1d);
    let mut db = Database::new();
    let mut nodes: Vec<Id> = vec![];
    for i in 0..4000u64 {
        let id = db.insert::<Node>((i, 0))?;
        if !nodes.is_empty() && !seed.next().is_multiple_of(5) {
            let parent = nodes[(seed.next() as usize) % nodes.len()];
            db.relate::<ChildOf>(id, parent)?;
        }
        nodes.push(id);
    }
    let sink = db.insert::<Last>(0)?;

    let mut seq = vec![];
    Query::<&Local, Cascade<ChildOf>>::new(&db).view(&db)?.iter().for_each(|local| seq.push(*local));

    type Pass = Query<(&'static Local, Commands), Cascade<ChildOf>>;
    Pass::new(&db).run(&mut db)?.par_each(|(local, mut c)| c.write::<Last>(sink, *local));
    assert_eq!(db.flush_commands(), 0);
    assert_eq!(*db.get::<&Last>(sink)?, *seq.last().unwrap());
    Ok(())
}

#[test]
fn table_queries_run_in_parallel() -> Result<(), Box<dyn Error>> {
    let (mut db, ids) = counted(3000)?;
    for (i, &id) in ids.iter().enumerate() {
        if (i % 2) == 0 {
            db.put(id, Score { points: i as u64 })?;
        }
    }
    let mut q = TableQuery::<&mut Score, &Step, Without<Odd>>::new(&db);
    q.run(&mut db)?.par_each(|(score, step)| *score.points += *step * 1000);

    let total = AtomicU64::new(0);
    TableQuery::<&Score>::new(&db).view(&db)?.par_each(|(score, ())| {
        total.fetch_add(*score.points, Ordering::Relaxed);
    });
    let expected: u64 =
        (0..3000u64).filter(|i| (i % 2) == 0).map(|i| i + if (i % 3) != 0 { (i % 7) * 1000 } else { 0 }).sum();
    assert_eq!(total.into_inner(), expected);

    let sink = db.insert::<Last>(0)?;
    let mut last = 0;
    TableQuery::<&Score>::new(&db).view(&db)?.iter().for_each(|(s, ())| last = *s.points);
    TableQuery::<&Score, Commands>::new(&db).run(&mut db)?.par_each(|(s, mut c)| c.write::<Last>(sink, *s.points));
    db.flush_commands();
    assert_eq!(*db.get::<&Last>(sink)?, last);
    Ok(())
}

#[test]
fn combined_handles_run_in_parallel() -> Result<(), Box<dyn Error>> {
    let (mut db, ids) = counted(2500)?;
    db.put(ids[1], Score { points: 1 })?;
    let mut odd = Query::<&mut Value, With<Odd>>::new(&db);
    let mut even = Query::<&mut Value, Without<Odd>>::new(&db);
    let mut scores = TableQuery::<&mut Score>::new(&db);
    let seen = AtomicU64::new(0);
    {
        let (mut odd, mut even, mut scores) = (&mut odd, &mut even, &mut scores).run(&mut db)?;
        odd.par_each(|v| *v = 1);
        even.par_each(|v| *v = 2);
        scores.par_each(|(s, ())| *s.points = 9);
        even.par_each(|_| {
            seen.fetch_add(1, Ordering::Relaxed);
        });
    }
    assert_eq!(seen.into_inner(), 2500 - 834);
    assert_eq!(*db.get::<&Value>(ids[0])?, 1);
    assert_eq!(*db.get::<&Value>(ids[1])?, 2);

    let mut values = Query::<&Value>::new(&db);
    let mut steps = Query::<&Step>::new(&db);
    let (mut values, _) = (&mut values, &mut steps).run(&mut db)?;
    let sum = AtomicU64::new(0);
    values.par_each(|v| {
        sum.fetch_add(*v, Ordering::Relaxed);
    });
    assert_eq!(sum.into_inner(), 834 + (2 * (2500 - 834)));
    Ok(())
}

/// Table queries with nothing to join run in parallel over every row, and
/// record in the store's order.
#[test]
fn direct_table_queries_run_in_parallel() -> Result<(), Box<dyn Error>> {
    let (mut db, ids) = counted(5000)?;
    for (i, &id) in ids.iter().enumerate() {
        db.put(id, Score { points: i as u64 })?;
    }
    TableQuery::<&mut Score>::new(&db).run(&mut db)?.par_each(|(score, ())| *score.points += 1);
    let total = AtomicU64::new(0);
    TableQuery::<&Score>::new(&db).view(&db)?.par_each(|(score, ())| {
        total.fetch_add(*score.points, Ordering::Relaxed);
    });
    assert_eq!(total.into_inner(), (1..=5000).sum::<u64>());

    let sink = db.insert::<Last>(0)?;
    TableQuery::<&Score, Commands>::new(&db)
        .run(&mut db)?
        .par_each(|(score, mut c)| c.write::<Last>(sink, *score.points));
    assert_eq!(db.flush_commands(), 0);
    assert_eq!(*db.get::<&Last>(sink)?, 5000);
    Ok(())
}

/// Runs of at most one chunk run on the calling thread, in the order `each`
/// visits rows, and record in that order.
#[test]
fn one_chunk_runs_on_the_calling_thread() -> Result<(), Box<dyn Error>> {
    let caller = std::thread::current().id();
    for n in [0, 1, 1024] {
        let (mut db, ids) = counted(n)?;
        let elsewhere = AtomicU64::new(0);
        let here = |count: &AtomicU64| {
            if std::thread::current().id() != caller {
                count.fetch_add(1, Ordering::Relaxed);
            }
        };

        Query::<(&mut Value, &Step)>::new(&db).run(&mut db)?.par_each(|(v, s)| {
            here(&elsewhere);
            *v += *s;
        });
        for &id in &ids {
            db.put(id, Score { points: 0 })?;
        }
        TableQuery::<&mut Score, &Value>::new(&db).run(&mut db)?.par_each(|(score, v)| {
            here(&elsewhere);
            *score.points = *v;
        });
        assert_eq!(elsewhere.into_inner(), 0, "{n} rows");

        let sink = db.insert::<Last>(u64::MAX)?;
        let mut seq = vec![];
        Query::<&Value>::new(&db).view(&db)?.each(|v| seq.push(*v));
        Query::<(&Value, Commands)>::new(&db).run(&mut db)?.par_each(|(v, mut c)| c.write::<Last>(sink, *v));
        assert_eq!(db.flush_commands(), 0);
        assert_eq!(*db.get::<&Last>(sink)?, seq.last().copied().unwrap_or(u64::MAX));
    }
    Ok(())
}

/// One step of the parent-joining table query below.
fn join_step(points: &mut u64, local: u64, parent: Option<u64>) -> u64 {
    *points = (*points * 31) + local + parent.unwrap_or(1_000_000);
    *points
}

/// A parallel table query joining each row's parent through `Up`, over rows
/// whose ids alternate between archetypes, matches the same query run
/// through `each`, and records in the store's order.
#[test]
fn table_queries_join_parents_in_parallel() -> Result<(), Box<dyn Error>> {
    type Join = TableQuery<&'static mut Score, (&'static Local, Option<Up<ChildOf, &'static World>>, Commands)>;

    for seed in [3, 41] {
        let mut runs = vec![];
        for _ in 0..2 {
            let (mut db, ids) = forest(6000, seed)?;
            Query::<(&Local, &mut World)>::new(&db).run(&mut db)?.each(|(l, w)| *w = *l * 3);
            let mut order = ids.clone();
            let mut rng = Rng(seed ^ 0xabc);
            for i in (1..order.len()).rev() {
                order.swap(i, (rng.next() as usize) % (i + 1));
            }
            for (i, &id) in order.iter().enumerate() {
                db.put(id, Score { points: i as u64 })?;
            }
            let sink = db.insert::<Last>(0)?;
            runs.push((db, ids, sink));
        }

        let (each_db, ids, each_sink) = &mut runs[0];
        let sink = *each_sink;
        Join::new(each_db).run(each_db)?.each(|(s, (l, w, mut c))| {
            let points = join_step(s.points, *l, w.copied());
            c.write::<Last>(sink, points);
        });
        each_db.flush_commands();
        let expected: Vec<u64> = ids.iter().map(|&id| each_db.row::<Score>(id).unwrap().points).collect();
        let expected_last = *each_db.get::<&Last>(sink)?;

        let (par_db, ids, par_sink) = &mut runs[1];
        let sink = *par_sink;
        Join::new(par_db).run(par_db)?.par_each(|(s, (l, w, mut c))| {
            let points = join_step(s.points, *l, w.copied());
            c.write::<Last>(sink, points);
        });
        par_db.flush_commands();
        let got: Vec<u64> = ids.iter().map(|&id| par_db.row::<Score>(id).unwrap().points).collect();
        assert_eq!(got, expected);
        assert_eq!(*par_db.get::<&Last>(sink)?, expected_last);
    }
    Ok(())
}

/// A parallel table query writing a component stamps only the archetypes its
/// rows reach, as a sequential run does.
#[test]
fn parallel_table_queries_stamp_only_visited_archetypes() -> Result<(), Box<dyn Error>> {
    let (mut db, ids) = counted(4000)?;
    for (i, &id) in ids.iter().enumerate() {
        if (i % 3) != 0 {
            db.put(id, Score { points: i as u64 })?;
        }
    }
    let since = db.advance_tick();
    TableQuery::<&Score, &mut Value>::new(&db).run(&mut db)?.par_each(|(score, value)| *value += *score.points);

    let mut visited = 0;
    Query::<&Value>::new(&db).view(&db)?.each_archetype(since, |_| visited += 1);
    assert_eq!(visited, 1);
    for (i, &id) in ids.iter().enumerate() {
        let expected = if (i % 3) != 0 { 2 * i as u64 } else { i as u64 };
        assert_eq!(*db.get::<&Value>(id)?, expected);
    }
    Ok(())
}

/// Commands recorded by a parallel run join the database's commands in row
/// order even when the first chunk finishes last: each piece records into
/// its own buffer, never straight into the database's commands.
#[test]
fn parallel_runs_record_in_row_order_whatever_finishes_first() -> Result<(), Box<dyn Error>> {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build()?;
    let (mut db, ids) = counted(4096)?;
    for (i, &id) in ids.iter().enumerate() {
        db.put(id, Score { points: i as u64 })?;
    }
    let sink = db.insert::<Last>(0)?;

    pool.install(|| {
        TableQuery::<&Score, Commands>::new(&db).run(&mut db).unwrap().par_each(|(score, mut c)| {
            finish_late(*score.points);
            c.write::<Last>(sink, *score.points);
        });
    });
    db.flush_commands();
    assert_eq!(*db.get::<&Last>(sink)?, 4095);

    pool.install(|| {
        Query::<(&Value, Commands), With<Step>>::new(&db).run(&mut db).unwrap().par_each(|(value, mut c)| {
            finish_late(*value);
            c.write::<Last>(sink, *value);
        });
    });
    db.flush_commands();
    let mut expected = 0;
    Query::<&Value, With<Step>>::new(&db).view(&db)?.each(|value| expected = *value);
    assert_eq!(*db.get::<&Last>(sink)?, expected);
    Ok(())
}

#[test]
fn par_fold_pushes_what_each_pushes_in_order() -> Result<(), Box<dyn Error>> {
    let pool = rayon::ThreadPoolBuilder::new().num_threads(2).build()?;
    for n in [0, 1, 1023, 1024, 1025, 2049, 5000] {
        let (mut db, ids) = counted(n)?;
        for &id in ids.iter().rev() {
            db.put(id, Score { points: 1 })?;
        }

        let mut query = Query::<(Id, &Value, &Step)>::new(&db);
        let mut expected = vec![];
        query.view(&db)?.each(|(id, value, step)| {
            if *step != 3 {
                expected.push((id, *value));
            }
        });
        let mut pushed = vec![];
        pool.install(|| {
            query.view(&db).unwrap().par_fold(
                Vec::new,
                |out, (id, value, step)| {
                    finish_late(*value);
                    if *step != 3 {
                        out.push((id, *value));
                    }
                },
                |mut out| pushed.append(&mut out),
            );
        });
        assert_eq!(pushed, expected, "{n} records");

        let mut table = TableQuery::<&Score, (Id, &Value)>::new(&db);
        let mut expected = vec![];
        table.view(&db)?.each(|(_, (id, _))| expected.push(id));
        let mut pushed = vec![];
        pool.install(|| {
            table.run(&mut db).unwrap().par_fold(
                Vec::new,
                |out, (_, (id, value))| {
                    finish_late(*value);
                    out.push(id);
                },
                |mut out| pushed.append(&mut out),
            );
        });
        assert_eq!(pushed, expected, "{n} table rows");
    }
    Ok(())
}

#[test]
fn par_fold_folds_cascades_in_order() -> Result<(), Box<dyn Error>> {
    let (mut db, _) = forest(6000, 11)?;
    let mut query = Query::<(Id, &Local), Cascade<ChildOf>>::new(&db);
    let mut expected = vec![];
    query.run(&mut db)?.each(|(id, _)| expected.push(id));
    let mut pushed = vec![];
    query.run(&mut db)?.par_fold(Vec::new, |out, (id, _)| out.push(id), |mut out| pushed.append(&mut out));
    assert_eq!(pushed, expected);
    Ok(())
}

#[test]
fn par_fold_records_and_merges_on_the_calling_thread() -> Result<(), Box<dyn Error>> {
    for n in [500, 5000] {
        let (mut db, _) = counted(n)?;
        let caller = std::thread::current().id();
        let (mut even, mut rows, mut states) = (vec![], 0, 0);
        Query::<(Id, &Value, Commands)>::new(&db).run(&mut db)?.par_fold(
            || (vec![], 0),
            |(even, rows), (id, value, mut c)| {
                *rows += 1;
                if (*value % 2) == 0 {
                    even.push(id);
                    c.write::<Last>(id, *value);
                }
            },
            |(mut ids, n)| {
                assert_eq!(std::thread::current().id(), caller);
                even.append(&mut ids);
                rows += n;
                states += 1;
            },
        );
        assert_eq!(rows, n);
        assert_eq!(even.len() as u64, n / 2);
        if n <= 1024 {
            assert_eq!(states, 1, "a run of one chunk folds into one state");
        }

        assert_eq!(db.flush_commands(), 0);
        for id in even {
            assert_eq!(db.get::<&Last>(id)?, db.get::<&Value>(id)?);
        }
        assert_eq!(Query::<&Last>::new(&db).view(&db)?.iter().count() as u64, n / 2);
    }
    Ok(())
}
