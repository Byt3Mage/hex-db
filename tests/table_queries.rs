use std::{
    collections::{HashMap, HashSet},
    error::Error,
};

use hex_db::{Commands, Database, GetError, Id, Query, QuerySet, Row, TableQuery, Tick, With, Without, schema};

schema! {

    pub component Pos: f32;
    pub component Vel: f32;
    pub component Enemy;

    #[derive(Debug, PartialEq)]
    pub table Threat { level: u32, target: Id }

    #[derive(Debug, PartialEq)]
    #[rows]
    pub table Placed { x: f32, y: f32 }

    pub table Stunned;
    pub set Moving = (Pos, Vel);
    pub set Foe = (Pos, Enemy);
}

fn threat(level: u32, target: Id) -> Threat {
    Threat { level, target }
}

#[test]
fn rows_join_by_id_and_skip_ids_without_one() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let a = s.insert::<Pos>(1.0)?;
    let b = s.insert::<Pos>(2.0)?;
    let c = s.insert::<Moving>((3.0, 0.0))?;
    s.put(a, threat(1, b))?;
    s.put(c, threat(3, a))?;

    let mut seen = vec![];
    Query::<(Id, &Pos, Row<&Threat>)>::new(&s).view(&s)?.iter().for_each(|(id, pos, t)| {
        seen.push((id, *pos, *t.level, *t.target));
    });
    seen.sort_by(|x, y| x.1.total_cmp(&y.1));
    assert_eq!(seen, [(a, 1.0, 1, b), (c, 3.0, 3, a)]);
    Ok(())
}

#[test]
fn optional_rows_keep_ids_without_one() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let a = s.insert::<Pos>(1.0)?;
    let b = s.insert::<Pos>(2.0)?;
    s.put(a, threat(7, b))?;

    let mut seen = vec![];
    Query::<(Id, Option<Row<&Threat>>)>::new(&s).view(&s)?.iter().for_each(|(id, t)| {
        seen.push((id, t.map(|t| *t.level)));
    });
    seen.sort_by_key(|(id, _)| id.index);
    assert_eq!(seen, [(a, Some(7)), (b, None)]);
    Ok(())
}

#[test]
fn whole_row_and_field_less_tables_join() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let a = s.insert::<Pos>(1.0)?;
    let b = s.insert::<Pos>(2.0)?;
    s.put(a, Placed { x: 4.0, y: 5.0 })?;
    s.put(b, Stunned)?;

    let mut placed = vec![];
    Query::<(Id, Row<&Placed>)>::new(&s).view(&s)?.iter().for_each(|(id, p)| placed.push((id, *p)));
    assert_eq!(placed, [(a, Placed { x: 4.0, y: 5.0 })]);

    let mut stunned = vec![];
    Query::<(Id, Row<&Stunned>)>::new(&s).view(&s)?.iter().for_each(|(id, _)| stunned.push(id));
    assert_eq!(stunned, [b]);
    Ok(())
}

#[test]
fn writable_rows_write_and_stamp_the_table() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let a = s.insert::<Pos>(2.0)?;
    let b = s.insert::<Pos>(3.0)?;
    s.put(a, threat(1, b))?;
    s.put(b, Placed { x: 0.0, y: 0.0 })?;

    let since = s.advance_tick();
    Query::<(&Pos, Row<&mut Threat>)>::new(&s).run(&mut s)?.each(|(pos, t)| {
        *t.level += (*pos) as u32;
    });
    Query::<(&Pos, Row<&mut Placed>)>::new(&s).run(&mut s)?.each(|(pos, p)| p.x = *pos);

    assert_eq!(s.row::<Threat>(a), Some(threat(3, b)));
    assert_eq!(s.row::<Placed>(b), Some(Placed { x: 3.0, y: 0.0 }));
    assert_eq!(s.table_ticks::<Threat>().latest(), since);
    assert_eq!(s.table_ticks::<Placed>().latest(), since);
    Ok(())
}

#[test]
fn reading_rows_does_not_stamp_the_table() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let a = s.insert::<Pos>(2.0)?;
    s.put(a, threat(1, a))?;
    let put = s.table_ticks::<Threat>().latest();

    let _ = s.advance_tick();
    Query::<Row<&Threat>>::new(&s).view(&s)?.iter().for_each(|_| {});
    let _ = s.get::<Row<&Threat>>(a)?;
    TableQuery::<&Threat>::new(&s).view(&s)?.iter().for_each(|_| {});
    assert_eq!(s.table_ticks::<Threat>().latest(), put);
    Ok(())
}

#[test]
fn getting_an_id_without_a_row_does_not_match() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let a = s.insert::<Pos>(1.0)?;
    let b = s.insert::<Pos>(2.0)?;
    s.put(a, threat(4, b))?;

    assert_eq!(*s.get::<Row<&Threat>>(a)?.level, 4);
    assert!(matches!(s.get::<(&Pos, Row<&Threat>)>(b), Err(GetError::NoMatch)));
    assert!(s.get::<Option<Row<&Threat>>>(b)?.is_none());

    *s.get_mut::<Row<&mut Threat>>(a)?.level = 9;
    assert_eq!(s.row::<Threat>(a), Some(threat(9, b)));
    Ok(())
}

#[test]
fn table_queries_walk_rows_in_table_order() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let a = s.insert::<Pos>(1.0)?;
    let b = s.insert_empty()?;
    let c = s.insert::<Moving>((3.0, 0.0))?;
    s.put(c, threat(3, a))?;
    s.put(b, threat(2, a))?;
    s.put(a, threat(1, c))?;

    let mut all = vec![];
    TableQuery::<&Threat>::new(&s).view(&s)?.iter().for_each(|(t, ())| all.push(*t.level));
    assert_eq!(all, [3, 2, 1]);

    let mut ids = vec![];
    TableQuery::<&Threat, Id>::new(&s).view(&s)?.iter().for_each(|(_, id)| ids.push(id));
    assert_eq!(ids, [c, b, a]);

    let mut with_pos = vec![];
    TableQuery::<&Threat, (Id, &Pos)>::new(&s).view(&s)?.iter().for_each(|(t, (id, pos))| {
        with_pos.push((id, *t.level, *pos));
    });
    assert_eq!(with_pos, [(c, 3, 3.0), (a, 1, 1.0)]);
    Ok(())
}

#[test]
fn table_queries_filter_by_archetype() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let a = s.insert::<Pos>(1.0)?;
    let b = s.insert::<Foe>((2.0, Enemy))?;
    s.put(a, threat(1, b))?;
    s.put(b, threat(2, a))?;

    let mut enemies = vec![];
    TableQuery::<&Threat, Id, With<Enemy>>::new(&s).view(&s)?.iter().for_each(|(_, id)| enemies.push(id));
    assert_eq!(enemies, [b]);

    let mut others = vec![];
    TableQuery::<&Threat, Id, Without<Enemy>>::new(&s).view(&s)?.iter().for_each(|(_, id)| others.push(id));
    assert_eq!(others, [a]);
    Ok(())
}

#[test]
fn table_queries_write_rows_and_components() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let a = s.insert::<Moving>((1.0, 0.0))?;
    let b = s.insert::<Moving>((2.0, 0.0))?;
    let c = s.insert::<Pos>(3.0)?;
    s.put(a, threat(10, b))?;
    s.put(c, threat(30, a))?;
    let _ = b;

    let since = s.advance_tick();
    TableQuery::<&mut Threat, &mut Vel>::new(&s).run(&mut s)?.each(|(t, v)| {
        *v = (*t.level) as f32;
        *t.level += 1;
    });

    assert_eq!(*s.get::<&Vel>(a)?, 10.0);
    assert_eq!(*s.get::<&Vel>(b)?, 0.0);
    assert_eq!(s.row::<Threat>(a), Some(threat(11, b)));
    assert_eq!(s.row::<Threat>(c), Some(threat(30, a)));
    assert_eq!(s.table_ticks::<Threat>().latest(), since);

    // Only the archetype holding a visited row was stamped.
    let mut vel = Query::<&Vel>::new(&s);
    let mut visited = 0;
    vel.view(&s)?.each_archetype(since, |_| visited += 1);
    assert_eq!(visited, 1);
    Ok(())
}

#[test]
fn table_queries_stamp_only_visited_archetypes() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let a = s.insert::<Pos>(1.0)?;
    let _ = s.insert::<Moving>((2.0, 0.0))?;
    s.put(a, threat(1, a))?;

    let since = s.advance_tick();
    TableQuery::<&Threat, &mut Pos>::new(&s).run(&mut s)?.each(|(_, p)| *p += 1.0);

    let mut pos = Query::<&Pos>::new(&s);
    let mut visited = 0;
    pos.view(&s)?.each_archetype(since, |_| visited += 1);
    assert_eq!(visited, 1);
    assert_eq!(*s.get::<&Pos>(a)?, 2.0);
    Ok(())
}

#[test]
fn table_queries_get_by_id() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let a = s.insert::<Pos>(1.0)?;
    let b = s.insert::<Vel>(2.0)?;
    let c = s.insert::<Pos>(3.0)?;
    s.put(a, threat(1, c))?;
    s.put(b, threat(2, c))?;

    let mut q = TableQuery::<&Threat, &Pos>::new(&s);
    let view = q.view(&s)?;
    let (t, pos) = view.get(a)?;
    assert_eq!((*t.level, *pos), (1, 1.0));
    assert!(matches!(view.get(b), Err(GetError::NoMatch)));
    assert!(matches!(view.get(c), Err(GetError::NoMatch)));

    let mut w = TableQuery::<&mut Threat, &mut Pos>::new(&s);
    let mut run = w.run(&mut s)?;
    let (t, pos) = run.get_mut(a)?;
    *t.level = 5;
    *pos = 5.0;
    assert_eq!(s.row::<Threat>(a), Some(threat(5, c)));
    assert_eq!(*s.get::<&Pos>(a)?, 5.0);
    Ok(())
}

#[test]
fn table_queries_see_rows_added_later() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let a = s.insert::<Pos>(1.0)?;
    let mut q = TableQuery::<&Threat, &Vel>::new(&s);
    let mut n = 0;
    q.view(&s)?.iter().for_each(|_| n += 1);
    assert_eq!(n, 0);

    let b = s.insert::<Moving>((2.0, 4.0))?;
    s.put(a, threat(1, b))?;
    s.put(b, threat(2, a))?;
    let mut seen = vec![];
    q.view(&s)?.iter().for_each(|(t, v)| seen.push((*t.level, *v)));
    assert_eq!(seen, [(2, 4.0)]);
    Ok(())
}

#[test]
fn combined_queries_mix_table_and_archetype_queries() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let a = db.insert::<Foe>((1.0, Enemy))?;
    let b = db.insert::<Pos>(2.0)?;
    db.put(a, threat(1, b))?;
    db.put(b, threat(2, a))?;

    // Both write `Threat` rows, but one matches only enemies and the other
    // only non-enemies, so they reach different rows.
    let mut enemies = TableQuery::<&mut Threat, (), With<Enemy>>::new(&db);
    let mut others = Query::<(&Pos, Row<&mut Threat>), Without<Enemy>>::new(&db);
    let (mut enemies, mut others) = (&mut enemies, &mut others).run(&mut db)?;
    enemies.each(|(t, ())| *t.level = 10);
    others.each(|(pos, t)| *t.level = (*pos) as u32);
    let (t, ()) = enemies.get_mut(a)?;
    *t.level += 1;

    assert_eq!(db.row::<Threat>(a), Some(threat(11, b)));
    assert_eq!(db.row::<Threat>(b), Some(threat(2, a)));
    Ok(())
}

#[test]
fn combined_table_queries_read_together() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let a = db.insert::<Pos>(1.0)?;
    db.put(a, threat(3, a))?;
    db.put(a, Placed { x: 1.0, y: 2.0 })?;

    let mut threats = TableQuery::<&Threat, &Pos>::new(&db);
    let mut placed = TableQuery::<&Placed>::new(&db);
    let (mut threats, mut placed) = (&mut threats, &mut placed).run(&mut db)?;

    let mut levels = vec![];
    threats.iter().for_each(|(t, pos)| levels.push((*t.level, *pos)));
    let mut xs = vec![];
    placed.iter().for_each(|(p, ())| xs.push(p.x));
    assert_eq!(levels, [(3, 1.0)]);
    assert_eq!(xs, [1.0]);
    assert_eq!(*placed.get(a)?.0, Placed { x: 1.0, y: 2.0 });
    assert_eq!(db.tick(), Tick::ZERO);
    Ok(())
}

/// A table query with nothing to join visits every row, whatever its id's
/// archetype, and its rowless terms (`Commands` here) serve every row; a
/// filter still looks up each row's archetype.
#[test]
fn table_queries_with_nothing_to_join_visit_every_row() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let ids =
        [db.insert::<Pos>(1.0)?, db.insert::<Moving>((2.0, 0.5))?, db.insert::<Foe>((3.0, Enemy))?, db.insert_empty()?];
    for (i, &id) in ids.iter().enumerate() {
        db.put(id, threat(i as u32, id))?;
    }

    TableQuery::<&mut Threat>::new(&db).run(&mut db)?.each(|(t, ())| *t.level += 10);
    let levels: Vec<u32> = TableQuery::<&Threat>::new(&db).view(&db)?.iter().map(|(t, ())| *t.level).collect();
    assert_eq!(levels, [10, 11, 12, 13]);
    let friendly: Vec<u32> =
        TableQuery::<&Threat, (), Without<Enemy>>::new(&db).view(&db)?.iter().map(|(t, ())| *t.level).collect();
    assert_eq!(friendly, [10, 11, 13]);

    let before = db.live_count();
    TableQuery::<&Threat, Commands>::new(&db).run(&mut db)?.each(|(t, mut cmd)| {
        let _ = cmd.insert::<Pos>(*t.level as f32).unwrap();
    });
    assert_eq!(db.flush_commands(), 0);
    assert_eq!(db.live_count(), before + 4);
    let mut created: Vec<f32> = Query::<&Pos>::new(&db).view(&db)?.iter().copied().collect();
    created.sort_by(f32::total_cmp);
    assert_eq!(created, [1.0, 2.0, 3.0, 10.0, 11.0, 12.0, 13.0]);
    Ok(())
}

/// Consecutive rows whose ids sit in the same archetype, in another one
/// that matches, and in one that doesn't, joined through `each` and `iter`.
#[test]
fn table_queries_join_rows_whose_archetypes_alternate() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let ids = [
        db.insert::<Pos>(1.0)?,
        db.insert::<Pos>(2.0)?,
        db.insert::<Moving>((3.0, 0.5))?,
        db.insert::<Foe>((4.0, Enemy))?,
        db.insert::<Pos>(5.0)?,
        db.insert::<Foe>((6.0, Enemy))?,
        db.insert::<Moving>((7.0, 0.5))?,
        db.insert_empty()?,
        db.insert::<Pos>(9.0)?,
    ];
    for (i, &id) in ids.iter().enumerate() {
        db.put(id, threat(i as u32, id))?;
    }
    let expected = [(0, 1.0), (1, 2.0), (2, 3.0), (4, 5.0), (6, 7.0), (8, 9.0)];

    let mut q = TableQuery::<&Threat, &Pos, Without<Enemy>>::new(&db);
    let mut each = vec![];
    q.view(&db)?.each(|(t, p)| each.push((*t.level, *p)));
    assert_eq!(each, expected);
    let iter: Vec<(u32, f32)> = q.view(&db)?.iter().map(|(t, p)| (*t.level, *p)).collect();
    assert_eq!(iter, expected);
    Ok(())
}

/// A table query is `Send` and `Sync`, so a system holding one can run on
/// another thread.
#[test]
fn table_queries_move_between_threads() -> Result<(), Box<dyn Error>> {
    fn send_sync<T: Send + Sync>(_: &T) {}

    let mut db = Database::new();
    let id = db.insert::<Pos>(1.0)?;
    db.put(id, threat(1, id))?;
    let mut q = TableQuery::<&mut Threat, (&Pos, Commands)>::new(&db);
    send_sync(&q);
    std::thread::scope(|s| {
        s.spawn(|| {
            q.run(&mut db).unwrap().each(|(t, (p, _))| *t.level += *p as u32);
        });
    });
    assert_eq!(db.row::<Threat>(id).map(|t| t.level), Some(2));
    Ok(())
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

/// Rows put, replaced, and evicted between runs, on a column table, a table
/// of whole rows, and a field-less table, until each holds many times what
/// it first held. Each round reads and writes them through table queries,
/// joins, and `get_mut`, and checks them against plain maps.
#[test]
fn table_queries_reach_rows_of_every_table_kind_as_tables_change() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let mut ids = vec![];
    for i in 0..600 {
        let id = match i % 3 {
            0 => db.insert::<Pos>(i as f32)?,
            1 => db.insert::<Moving>((i as f32, 1.0))?,
            _ => db.insert::<Foe>((i as f32, Enemy))?,
        };
        ids.push(id);
    }
    let mut threats: HashMap<Id, (u32, Id)> = HashMap::new();
    let mut placed: HashMap<Id, (f32, f32)> = HashMap::new();
    let mut stunned: HashSet<Id> = HashSet::new();

    let mut threat_q = TableQuery::<&mut Threat, Id>::new(&db);
    let mut placed_q = TableQuery::<&mut Placed, (Id, &Pos)>::new(&db);
    let mut stunned_q = TableQuery::<&Stunned, Id>::new(&db);
    let mut joined = Query::<(Id, Row<&mut Threat>, Row<&Placed>)>::new(&db);
    let mut rng = Rng(0x5eed);

    for round in 0..40 {
        for _ in 0..(50 + (round * 10)) {
            let id = ids[(rng.next() as usize) % ids.len()];
            match rng.next() % 6 {
                0 | 1 => {
                    let row = ((rng.next() % 1000) as u32, ids[(rng.next() as usize) % ids.len()]);
                    db.put(id, threat(row.0, row.1))?;
                    threats.insert(id, row);
                }
                2 => assert_eq!(db.evict::<Threat>(id), threats.remove(&id).is_some()),
                3 => {
                    let row = ((rng.next() % 100) as f32, (rng.next() % 100) as f32);
                    db.put(id, Placed { x: row.0, y: row.1 })?;
                    placed.insert(id, row);
                }
                4 => assert_eq!(db.evict::<Placed>(id), placed.remove(&id).is_some()),
                _ => {
                    if stunned.remove(&id) {
                        assert!(db.evict::<Stunned>(id));
                    } else {
                        db.put(id, Stunned)?;
                        stunned.insert(id);
                    }
                }
            }
        }

        threat_q.run(&mut db)?.each(|(t, id)| {
            *t.level = (*t.level % 1000) + 1;
            *t.target = id;
        });
        for (id, row) in &mut threats {
            *row = ((row.0 % 1000) + 1, *id);
        }

        placed_q.run(&mut db)?.each(|(p, (_, pos))| {
            p.x += 1.0;
            p.y = *pos;
        });
        for (id, row) in &mut placed {
            *row = (row.0 + 1.0, *db.get::<&Pos>(*id)?);
        }

        let mut seen: Vec<Id> = stunned_q.view(&db)?.iter().map(|(_, id)| id).collect();
        let mut expected: Vec<Id> = stunned.iter().copied().collect();
        seen.sort_by_key(|id| id.index);
        expected.sort_by_key(|id| id.index);
        assert_eq!(seen, expected);

        joined.run(&mut db)?.each(|(_, t, p)| *t.level += p.x as u32);
        for (id, row) in &mut threats {
            if let Some(p) = placed.get(id) {
                row.0 += p.0 as u32;
            }
        }

        let probe = ids[(rng.next() as usize) % ids.len()];
        let got = threat_q.run(&mut db)?.get_mut(probe).map(|(t, _)| {
            *t.level += 5;
            *t.level
        });
        match threats.get_mut(&probe) {
            Some(row) => {
                row.0 += 5;
                assert_eq!(got.ok(), Some(row.0));
            }
            None => assert!(got.is_err()),
        }

        for &id in &ids {
            assert_eq!(db.row::<Threat>(id), threats.get(&id).map(|&(l, t)| threat(l, t)));
            assert_eq!(db.row::<Placed>(id), placed.get(&id).map(|&(x, y)| Placed { x, y }));
        }
    }
    Ok(())
}

/// Consuming adapters, which run through `fold`, see the items `next`
/// returns, from wherever a run was left, across archetypes and past ids a
/// join skips.
#[test]
fn query_iterators_fold_the_rows_next_returns() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    for i in 0..30 {
        let id = match i % 3 {
            0 => db.insert::<Pos>(i as f32)?,
            1 => db.insert::<Moving>((i as f32, 1.0))?,
            _ => db.insert::<Foe>((i as f32, Enemy))?,
        };
        if (i % 4) != 1 {
            db.put(id, threat(i, id))?;
        }
    }

    let mut q = Query::<(Id, &Pos, Row<&Threat>)>::new(&db);
    let handle = q.view(&db)?;
    let mut it = handle.iter();
    let all: Vec<(Id, f32, u32)> = std::iter::from_fn(|| it.next()).map(|(id, p, t)| (id, *p, *t.level)).collect();
    assert_eq!(all.len(), 22);

    for k in 0..=all.len() {
        let mut it = handle.iter();
        for _ in 0..k {
            assert!(it.next().is_some());
        }
        let mut rest = vec![];
        it.for_each(|(id, p, t)| rest.push((id, *p, *t.level)));
        assert_eq!(rest, all[k..]);

        let mut it = handle.iter();
        for _ in 0..k {
            assert!(it.next().is_some());
        }
        let sum = it.fold(0, |acc, (_, _, t)| acc + *t.level);
        assert_eq!(sum, all[k..].iter().map(|r| r.2).sum::<u32>());
    }
    Ok(())
}
