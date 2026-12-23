use std::error::Error;

use hex_db::{Cascade, Database, Id, Query, QuerySet, Row, TableQuery, Up, With, Without, schema};

schema! {
    pub component Pos: f32;
    pub component Vel: f32;
    pub component Enemy;

    #[derive(Debug, PartialEq)]
    pub table Threat { level: u32 }

    pub relation ChildOf { hierarchy }
    pub set Moving = (Pos, Vel);
    pub set Foe = (Pos, Enemy);
}

/// Records in three archetypes, two of them with a threat.
fn populated() -> Result<(Database, [Id; 5]), Box<dyn Error>> {
    let mut db = Database::new();
    let a = db.insert::<Pos>(1.0)?;
    let b = db.insert::<Moving>((2.0, 0.5))?;
    let c = db.insert::<Foe>((3.0, Enemy))?;
    let d = db.insert::<Moving>((4.0, 1.5))?;
    let e = db.insert::<Pos>(5.0)?;
    db.put(b, Threat { level: 2 })?;
    db.put(e, Threat { level: 5 })?;
    Ok((db, [a, b, c, d, e]))
}

#[test]
fn iter_visits_what_read_visits() -> Result<(), Box<dyn Error>> {
    let (db, _) = populated()?;
    let mut q = Query::<(Id, &Pos, Option<&Vel>)>::new(&db);
    let mut read = vec![];
    q.view(&db)?.iter().for_each(|(id, pos, vel)| read.push((id, *pos, vel.copied())));
    let iterated: Vec<_> = q.view(&db)?.iter().map(|(id, pos, vel)| (id, *pos, vel.copied())).collect();
    assert_eq!(iterated, read);
    assert_eq!(read.len(), 5);
    Ok(())
}

#[test]
fn iter_skips_rows_a_join_skips() -> Result<(), Box<dyn Error>> {
    let (db, [_, b, _, _, e]) = populated()?;
    let mut q = Query::<(Id, Row<&Threat>)>::new(&db);
    let mut found: Vec<_> = q.view(&db)?.iter().map(|(id, t)| (id, *t.level)).collect();
    found.sort();
    assert_eq!(found, [(b, 2), (e, 5)]);

    let hint = q.view(&db)?.iter().size_hint();
    assert_eq!(hint, (0, Some(5)), "the upper bound counts every matched row");
    Ok(())
}

#[test]
fn iter_is_fused_and_supports_adapters() -> Result<(), Box<dyn Error>> {
    let (db, [_, _, c, _, _]) = populated()?;
    let mut q = Query::<(Id, &Pos), With<Enemy>>::new(&db);
    let mut it = q.view(&db)?.iter();
    assert_eq!(it.next().map(|(id, _)| id), Some(c));
    assert!(it.next().is_none());
    assert!(it.next().is_none());

    let mut all = Query::<&Pos>::new(&db);
    assert_eq!(all.view(&db)?.iter().copied().find(|p| *p > 4.5), Some(5.0));
    assert_eq!(all.view(&db)?.iter().filter(|p| **p < 3.0).count(), 2);
    let total: f32 = all.view(&db)?.iter().sum();
    assert_eq!(total, 15.0);
    Ok(())
}

#[test]
fn iter_mut_items_coexist() -> Result<(), Box<dyn Error>> {
    let (mut db, [_, b, _, d, _]) = populated()?;
    let mut q = Query::<(&mut Pos, &Vel)>::new(&db);
    let mut run = q.run(&mut db)?;
    let mut items: Vec<_> = run.iter_mut().collect();
    assert_eq!(items.len(), 2);
    for (pos, vel) in items.iter_mut() {
        **pos += **vel;
    }
    drop(items);
    assert_eq!(*db.get::<&Pos>(b)?, 2.5);
    assert_eq!(*db.get::<&Pos>(d)?, 5.5);
    Ok(())
}

#[test]
fn iter_mut_stamps_the_columns_it_reaches() -> Result<(), Box<dyn Error>> {
    let (mut db, _) = populated()?;
    let since = db.advance_tick();
    let mut changed = 0;
    Query::<&Vel>::new(&db).view(&db)?.each_archetype(since, |_| changed += 1);
    assert_eq!(changed, 0);

    for v in Query::<&mut Vel>::new(&db).run(&mut db)?.iter_mut() {
        *v *= 2.0;
    }
    Query::<&Vel>::new(&db).view(&db)?.each_archetype(since, |_| changed += 1);
    assert_eq!(changed, 1);
    Ok(())
}

#[test]
fn iter_follows_cascade_order() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let root = db.insert::<Pos>(0.0)?;
    let mid = db.insert::<Pos>(1.0)?;
    let leaf = db.insert::<Pos>(2.0)?;
    let other = db.insert::<Pos>(10.0)?;
    db.relate::<ChildOf>(leaf, mid)?;
    db.relate::<ChildOf>(mid, root)?;
    db.relate::<ChildOf>(other, leaf)?;

    let mut q = Query::<(Id, Option<Up<ChildOf, &Pos>>), Cascade<ChildOf>>::new(&db);
    let order: Vec<_> = q.view(&db)?.iter().map(|(id, parent)| (id, parent.copied())).collect();
    assert_eq!(order, [(root, None), (mid, Some(0.0)), (leaf, Some(1.0)), (other, Some(2.0)),]);
    Ok(())
}

#[test]
fn table_queries_iterate_in_store_order() -> Result<(), Box<dyn Error>> {
    let (mut db, [a, b, _, _, e]) = populated()?;
    db.put(a, Threat { level: 1 })?;
    let mut q = TableQuery::<&Threat, &Pos>::new(&db);
    let mut read = vec![];
    q.view(&db)?.iter().for_each(|(t, p)| read.push((*t.level, *p)));
    let iterated: Vec<_> = q.view(&db)?.iter().map(|(t, p)| (*t.level, *p)).collect();
    assert_eq!(iterated, read);
    assert_eq!(iterated.len(), 3);

    let mut raise = TableQuery::<&mut Threat, &Pos>::new(&db);
    let mut run = raise.run(&mut db)?;
    let mut rows: Vec<_> = run.iter_mut().collect();
    for (t, p) in rows.iter_mut() {
        *t.level += **p as u32;
    }
    drop(rows);
    let mut levels: Vec<_> =
        Query::<(Id, Row<&Threat>)>::new(&db).view(&db)?.iter().map(|(id, t)| (id, *t.level)).collect();
    levels.sort();
    assert_eq!(levels, [(a, 2), (b, 4), (e, 10)]);

    let mut only_enemies = TableQuery::<&Threat, (), With<Enemy>>::new(&db);
    assert_eq!(only_enemies.view(&db)?.iter().count(), 0);
    Ok(())
}

#[test]
fn combined_handles_iterate() -> Result<(), Box<dyn Error>> {
    let (mut db, [_, b, c, d, _]) = populated()?;
    let mut enemies = Query::<(Id, &mut Pos), With<Enemy>>::new(&db);
    let mut others = Query::<(Id, &mut Pos), Without<Enemy>>::new(&db);
    let mut threats = TableQuery::<&Threat, &Vel>::new(&db);
    {
        let (mut enemies, mut others, mut threats) = (&mut enemies, &mut others, &mut threats).run(&mut db)?;
        for (_, pos) in enemies.iter_mut() {
            *pos = -*pos;
        }
        assert_eq!(others.iter_mut().count(), 4);
        let found: Vec<_> = threats.iter().map(|(t, v)| (*t.level, *v)).collect();
        assert_eq!(found, [(2, 0.5)]);
    }
    assert_eq!(*db.get::<&Pos>(c)?, -3.0);

    let mut pos = Query::<&Pos>::new(&db);
    let mut vel = Query::<&Vel>::new(&db);
    let (pos, vel) = (&mut pos, &mut vel).run(&mut db)?;
    assert_eq!(pos.iter().count(), 5);
    let vels: Vec<f32> = vel.iter().copied().collect();
    assert_eq!(vels.len(), 2);
    let _ = (b, d);
    Ok(())
}

/// An iterator's upper bound is the rows it hasn't reached, wherever it was
/// left, for archetype and table queries alike.
#[test]
fn iterators_bound_the_rows_left() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    for i in 0..12 {
        let id = match i % 3 {
            0 => db.insert::<Pos>(i as f32)?,
            1 => db.insert::<Moving>((i as f32, 0.5))?,
            _ => db.insert::<Foe>((i as f32, Enemy))?,
        };
        db.put(id, Threat { level: i })?;
    }

    let mut q = Query::<&Pos>::new(&db);
    let handle = q.view(&db)?;
    for k in 0..=12 {
        let mut it = handle.iter();
        for _ in 0..k {
            assert!(it.next().is_some());
        }
        assert_eq!(it.size_hint(), (0, Some(12 - k)));
    }

    let mut t = TableQuery::<&Threat>::new(&db);
    let mut handle = t.view(&db)?;
    for k in 0..=12 {
        let mut it = handle.iter();
        for _ in 0..k {
            assert!(it.next().is_some());
        }
        assert_eq!(it.size_hint(), (0, Some(12 - k)));
    }
    Ok(())
}
