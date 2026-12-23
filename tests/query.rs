use std::error::Error;

use hex_db::{Database, DatabaseMismatch, GetError, Id, Query, Table, Tick, With, insert, schema};

schema! {

    pub component Pos: f32;
    pub component Vel: f32;
    pub component Mass: u32;
    pub component Player;

    #[derive(Debug, PartialEq)]
    pub table Threat { level: u32, target: Id }

    pub table Marked;
}

#[test]
fn each_reads_and_writes_matching_rows() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let a = insert!(ecs, { Pos: 1.0, Vel: 2.0 })?;
    let b = insert!(ecs, { Pos: 3.0, Vel: 4.0, Mass: 9 })?;
    let c = insert!(ecs, { Pos: 5.0 })?;

    let mut q = Query::<(&mut Pos, &Vel)>::new(&ecs);
    q.run(&mut ecs)?.each(|(p, v)| *p += *v);

    assert_eq!(*ecs.get::<&Pos>(a)?, 3.0);
    assert_eq!(*ecs.get::<&Pos>(b)?, 7.0);
    assert_eq!(*ecs.get::<&Pos>(c)?, 5.0);

    let mut seen = Vec::new();
    let mut q = Query::<(Id, Option<&Mass>)>::new(&ecs);
    q.view(&ecs)?.iter().for_each(|(id, m)| seen.push((id, m.copied())));
    seen.sort();
    assert_eq!(seen, [(a, None), (b, Some(9)), (c, None)]);

    Ok(())
}

#[test]
fn queries_see_archetypes_created_after_them() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let mut q = Query::<&Pos>::new(&ecs);
    let _ = insert!(ecs, { Pos: 1.0 })?;

    let mut sum = 0.0;
    q.view(&ecs)?.iter().for_each(|p| sum += *p);
    assert_eq!(sum, 1.0);

    let _ = insert!(ecs, { Pos: 2.0, Player })?;
    let _ = insert!(ecs, { Pos: 4.0, Mass: 1 })?;

    let mut sum = 0.0;
    q.view(&ecs)?.iter().for_each(|p| sum += *p);
    assert_eq!(sum, 7.0);

    Ok(())
}

#[test]
fn archetype_slices_cover_every_row() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let _ = ecs.insert_n::<4, Pos>(|i, _| i as f32)?;
    let _ = insert!(ecs, { Pos: 10.0, Player })?;

    let mut q = Query::<&mut Pos, With<Player>>::new(&ecs);
    q.run(&mut ecs)?.each_archetype(Tick::ZERO, |p| p.iter_mut().for_each(|p| *p *= 2.0));

    let mut lens = Vec::new();
    let mut sum = 0.0;
    let mut q = Query::<(Id, &Pos)>::new(&ecs);
    q.view(&ecs)?.each_archetype(Tick::ZERO, |(ids, p)| {
        assert_eq!(ids.len(), p.len());
        lens.push(p.len());
        sum += p.iter().sum::<f32>();
    });
    lens.sort();
    assert_eq!(lens, [1, 4]);
    assert_eq!(sum, 26.0);

    Ok(())
}

#[test]
fn point_gets_fetch_tuples_or_report_why_not() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let a = insert!(ecs, { Pos: 1.0, Vel: 2.0 })?;
    let b = insert!(ecs, { Pos: 3.0 })?;

    let (p, v) = ecs.get_mut::<(&mut Pos, &Vel)>(a)?;
    *p += *v;
    assert_eq!(ecs.get::<(Id, &Pos)>(a)?, (a, &3.0));
    assert_eq!(ecs.get::<Option<&Vel>>(b)?, None);
    assert!(matches!(ecs.get::<&Vel>(b), Err(GetError::NoMatch)));

    ecs.delete(b)?;
    assert!(matches!(ecs.get::<&Pos>(b), Err(GetError::NotAlive(_))));

    Ok(())
}

#[test]
fn cached_gets_use_the_query() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let a = insert!(ecs, { Pos: 1.0, Player })?;
    let b = insert!(ecs, { Pos: 2.0 })?;

    let mut q = Query::<&mut Pos, With<Player>>::new(&ecs);
    let mut run = q.run(&mut ecs)?;
    *run.get_mut(a)? = 5.0;
    assert!(matches!(run.get_mut(b), Err(GetError::NoMatch)));
    assert_eq!(*ecs.get::<&Pos>(a)?, 5.0);

    let mut q = Query::<&Pos>::new(&ecs);
    assert_eq!(*q.view(&ecs)?.get(b)?, 2.0);

    let other = Database::new();
    assert!(matches!(q.view(&other), Err(DatabaseMismatch { .. })));

    Ok(())
}

#[test]
fn table_terms_find_rows_by_id() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let a = insert!(ecs, { Pos: 1.0 })?;
    let b = insert!(ecs, { Pos: 2.0 })?;
    let c = insert!(ecs, { Pos: 3.0, Mass: 1 })?;
    ecs.put(a, Threat { level: 1, target: b })?;
    ecs.put(c, Threat { level: 3, target: a })?;
    ecs.put(b, Marked)?;

    let mut q = Query::<(Id, &Pos, Table<&mut Threat>)>::new(&ecs);
    q.run(&mut ecs)?.each(|(id, p, mut t)| {
        if let Some(r) = t.find(id) {
            t.level[r] += *p as u32;
        }
    });

    assert_eq!(ecs.row::<Threat>(a), Some(Threat { level: 2, target: b }));
    assert_eq!(ecs.row::<Threat>(c), Some(Threat { level: 6, target: a }));

    let mut q = Query::<(Id, Table<&mut Threat>)>::new(&ecs);
    q.run(&mut ecs)?.each(|(id, mut t)| {
        if let Some(target) = t.target(id)
            && let Some(r) = t.find(target)
        {
            t.level[r] += 100;
        }
    });
    assert_eq!(ecs.table::<Threat>().level(a), Some(102));
    assert_eq!(ecs.table::<Threat>().level(c), Some(6));

    let mut seen = Vec::new();
    let mut q = Query::<(Id, Table<&Threat>, Table<&Marked>)>::new(&ecs);
    q.view(&ecs)?
        .iter()
        .for_each(|(id, t, m)| seen.push((id, t.row(id).map(|t| (t.level, t.target)), m.find(id).is_some())));
    seen.sort();
    assert_eq!(seen, [(a, Some((102, b)), false), (b, None, true), (c, Some((6, a)), false)]);

    let (p, mut t) = ecs.get_mut::<(&mut Pos, Table<&mut Threat>)>(c)?;
    *p = 0.0;
    let r = t.find(c).unwrap();
    t.target[r] = c;
    assert_eq!(ecs.table::<Threat>().target(c), Some(c));
    assert_eq!(ecs.get::<Table<&Threat>>(b)?.level(b), None);

    Ok(())
}
