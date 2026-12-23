use std::error::Error;

use hex_db::{Database, Id, Query, Rel, RelateError, Relation, With, schema};

schema! {

    pub component Pos: f32;

    pub relation ReportsTo { targets: one, cycles: forbidden }
    pub relation Supplies { payload: f32 }
    pub relation PartOf { targets: one, on_target_delete: delete }
    pub relation Owns { sources: one }
    pub relation Links { cycles: forbidden }
    pub relation Rates { targets: one, payload: u32 }
    pub relation Marks { targets: one, payload: u8 }
    pub relation Grades { payload: u8 }
    pub relation Pals { symmetric: many, payload: u8 }
}

fn ids<const N: usize>(ecs: &mut Database) -> [Id; N] {
    ecs.insert_n::<N, Pos>(|i, _| i as f32).unwrap()
}

fn targets_of<R: Relation>(ecs: &Database, id: Id) -> Vec<Id> {
    ecs.relation::<R>().edges(id).iter().map(|e| e.target()).collect()
}

#[test]
fn one_target_edges_are_components() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let [a, b, c] = ids::<3>(&mut ecs);

    ecs.relate::<ReportsTo>(a, b)?;
    assert_eq!(ecs.get::<&ReportsTo>(a)?.target(), b);
    assert_eq!(targets_of::<ReportsTo>(&ecs, a), [b]);
    assert_eq!(ecs.relation::<ReportsTo>().sources(b), &[a]);

    ecs.relate::<ReportsTo>(a, c)?;
    assert_eq!(ecs.get::<&ReportsTo>(a)?.target(), c);
    assert!(ecs.relation::<ReportsTo>().sources(b).is_empty());
    assert_eq!(ecs.relation::<ReportsTo>().sources(c), &[a]);

    assert!(ecs.unrelate::<ReportsTo>(a, c)?);
    assert!(!ecs.unrelate::<ReportsTo>(a, c)?);
    assert!(!ecs.has::<ReportsTo>(a)?);
    assert!(ecs.relation::<ReportsTo>().sources(c).is_empty());
    assert_eq!(*ecs.get::<&Pos>(a)?, 0.0);

    Ok(())
}

#[test]
fn forbidden_cycles_are_rejected() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let [a, b, c] = ids::<3>(&mut ecs);

    assert!(matches!(ecs.relate::<ReportsTo>(a, a), Err(RelateError::FormsCycle)));
    ecs.relate::<ReportsTo>(a, b)?;
    ecs.relate::<ReportsTo>(b, c)?;
    assert!(matches!(ecs.relate::<ReportsTo>(c, a), Err(RelateError::FormsCycle)));
    assert!(!ecs.has::<ReportsTo>(c)?);

    ecs.relate::<Links>(a, b)?;
    ecs.relate::<Links>(a, c)?;
    ecs.relate::<Links>(c, b)?;
    assert!(matches!(ecs.relate::<Links>(b, a), Err(RelateError::FormsCycle)));
    ecs.relate::<Links>(b, b).unwrap_err();
    assert!(targets_of::<Links>(&ecs, b).is_empty());

    Ok(())
}

#[test]
fn many_target_lists_keep_order_and_payloads() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let [s, t0, t1, t2, t3] = ids::<5>(&mut ecs);

    for (i, &t) in [t0, t1, t2, t3].iter().enumerate() {
        ecs.relate_with::<Supplies>(s, t, i as f32)?;
    }
    assert!(ecs.has::<Supplies>(s)?);

    assert_eq!(targets_of::<Supplies>(&ecs, s), [t0, t1, t2, t3]);
    let r = ecs.relation::<Supplies>();
    assert_eq!(r.payload(s, t2), Some(&2.0));
    assert_eq!(r.payload(t2, s), None);
    assert_eq!(r.sources(t1), &[s]);

    ecs.relate_with::<Supplies>(s, t1, 9.0)?;
    assert!(ecs.unrelate::<Supplies>(s, t0)?);
    *ecs.relation_mut::<Supplies>().payload_mut(s, t3).unwrap() += 1.0;

    assert_eq!(targets_of::<Supplies>(&ecs, s), [t1, t2, t3]);
    assert_eq!(ecs.relation::<Supplies>().edges(s).iter().map(|e| e.payload).collect::<Vec<_>>(), [9.0, 2.0, 4.0]);

    for t in [t1, t2, t3] {
        ecs.unrelate::<Supplies>(s, t)?;
    }
    assert!(!ecs.has::<Supplies>(s)?);
    assert!(targets_of::<Supplies>(&ecs, s).is_empty());

    Ok(())
}

#[test]
fn lists_survive_growth_and_reuse() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let sources = ids::<8>(&mut ecs);
    let targets = ids::<40>(&mut ecs);
    let mut model: Vec<Vec<(Id, f32)>> = vec![Vec::new(); sources.len()];

    for round in 0..3 {
        for (i, &s) in sources.iter().enumerate() {
            for (j, &t) in targets.iter().enumerate().filter(|(j, _)| (j + i + round) % 3 != 0) {
                let p = ((i * 100) + j) as f32;
                ecs.relate_with::<Supplies>(s, t, p)?;
                match model[i].iter_mut().find(|e| e.0 == t) {
                    Some(e) => e.1 = p,
                    None => model[i].push((t, p)),
                }
            }
            for (_, &t) in targets.iter().enumerate().filter(|(j, _)| (j + round) % 4 == 0) {
                let had = model[i].iter().any(|e| e.0 == t);
                assert_eq!(ecs.unrelate::<Supplies>(s, t)?, had);
                model[i].retain(|e| e.0 != t);
            }
        }
    }

    let r = ecs.relation::<Supplies>();
    for (i, &s) in sources.iter().enumerate() {
        let expected: Vec<Id> = model[i].iter().map(|e| e.0).collect();
        assert_eq!(targets_of::<Supplies>(&ecs, s), expected);
        for &(t, p) in &model[i] {
            assert_eq!(r.payload(s, t), Some(&p));
        }
    }
    for &t in &targets {
        let expected: Vec<Id> =
            sources.iter().enumerate().filter(|(i, _)| model[*i].iter().any(|e| e.0 == t)).map(|(_, &s)| s).collect();
        let mut got = r.sources(t).to_vec();
        got.sort();
        assert_eq!(got, expected);
    }

    Ok(())
}

#[test]
fn one_source_per_target_replaces_the_source() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let [a, b, item] = ids::<3>(&mut ecs);

    ecs.relate::<Owns>(a, item)?;
    ecs.relate::<Owns>(b, item)?;
    let r = ecs.relation::<Owns>();
    assert_eq!(r.sources(item), &[b]);
    assert!(r.edges(a).is_empty());
    assert!(!ecs.has::<Owns>(a)?);
    assert!(ecs.has::<Owns>(b)?);

    Ok(())
}

#[test]
fn payloads_default_to_the_relation() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let [a, b] = ids::<2>(&mut ecs);

    ecs.relate::<ReportsTo>(a, b)?;
    assert_eq!(ecs.relation::<ReportsTo>().payload(a, b), Some(&ReportsTo));
    assert_eq!(size_of::<hex_db::DataOf<ReportsTo>>(), size_of::<Id>());

    ecs.relate::<Rates>(a, b)?;
    assert_eq!(ecs.get::<&Rates>(a)?.payload, 0);
    ecs.relate_with::<Rates>(a, b, 5)?;
    assert_eq!(ecs.relation::<Rates>().payload(a, b), Some(&5));
    *ecs.relation_mut::<Rates>().payload_mut(a, b).unwrap() += 1;
    assert_eq!(ecs.relation::<Rates>().payload(a, b), Some(&6));
    Ok(())
}

#[test]
fn deleting_a_target_removes_edges() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let [a, b, c] = ids::<3>(&mut ecs);

    ecs.relate::<ReportsTo>(a, c)?;
    ecs.relate::<ReportsTo>(b, c)?;
    ecs.relate_with::<Supplies>(a, c, 1.0)?;
    ecs.relate_with::<Supplies>(a, b, 2.0)?;
    ecs.relate_with::<Supplies>(c, a, 3.0)?;
    ecs.delete(c)?;

    assert!(!ecs.has::<ReportsTo>(a)?);
    assert!(!ecs.has::<ReportsTo>(b)?);
    assert_eq!(targets_of::<Supplies>(&ecs, a), [b]);
    assert!(ecs.relation::<Supplies>().sources(a).is_empty());
    assert!(ecs.has::<Supplies>(a)?);

    ecs.delete(b)?;
    assert!(!ecs.has::<Supplies>(a)?);

    let d = ecs.insert_empty()?;
    assert_eq!(d.index, b.index);
    assert!(ecs.relation::<Supplies>().sources(d).is_empty());
    let e = ecs.insert_empty()?;
    assert_eq!(e.index, c.index);
    assert!(targets_of::<Supplies>(&ecs, e).is_empty());
    assert!(ecs.relation::<ReportsTo>().sources(e).is_empty());

    Ok(())
}

#[test]
fn deleting_a_target_deletes_its_sources() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let [root, mid, leaf, other, stray] = ids::<5>(&mut ecs);

    ecs.relate::<PartOf>(mid, root)?;
    ecs.relate::<PartOf>(leaf, mid)?;
    ecs.relate::<PartOf>(other, root)?;
    ecs.relate::<ReportsTo>(stray, leaf)?;
    ecs.delete(root)?;

    for id in [root, mid, leaf, other] {
        assert!(!ecs.is_alive(id));
    }
    assert!(ecs.is_alive(stray));
    assert!(!ecs.has::<ReportsTo>(stray)?);

    Ok(())
}

#[test]
fn commands_relate_and_unrelate() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let [a, b] = ids::<2>(&mut ecs);
    let mut cmd = ecs.commands();
    let c = cmd.insert_empty()?;
    cmd.relate::<ReportsTo>(c, a);
    cmd.relate_with::<Supplies>(a, b, 4.0);
    cmd.relate::<ReportsTo>(a, c);
    cmd.unrelate::<Supplies>(b, a);
    assert_eq!(ecs.flush_commands(), 1);

    assert_eq!(targets_of::<ReportsTo>(&ecs, c), [a]);
    assert!(targets_of::<ReportsTo>(&ecs, a).is_empty());
    assert_eq!(ecs.relation::<Supplies>().payload(a, b), Some(&4.0));

    Ok(())
}

#[test]
fn relations_in_queries() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let [a, b, c] = ids::<3>(&mut ecs);
    ecs.relate::<ReportsTo>(a, c)?;
    ecs.relate::<ReportsTo>(b, c)?;
    ecs.relate_with::<Supplies>(c, a, 1.0)?;
    ecs.relate_with::<Supplies>(c, b, 2.0)?;

    let mut q = Query::<(Id, &ReportsTo)>::new(&ecs);
    let mut seen = Vec::new();
    q.view(&ecs)?.iter().for_each(|(id, edge)| seen.push((id, edge.target())));
    seen.sort();
    assert_eq!(seen, [(a, c), (b, c)]);

    let mut q = Query::<(Id, Rel<&mut Supplies>)>::new(&ecs);
    q.run(&mut ecs)?.each(|(id, mut r)| {
        if let Some(p) = r.payload_mut(c, id) {
            *p *= 10.0;
        }
    });
    assert_eq!(ecs.relation::<Supplies>().payload(c, b), Some(&20.0));

    let mut q = Query::<Id, With<Supplies>>::new(&ecs);
    let mut suppliers = Vec::new();
    q.view(&ecs)?.iter().for_each(|id| suppliers.push(id));
    assert_eq!(suppliers, [c]);

    Ok(())
}

#[test]
fn padded_payloads_are_written_whole() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let [a, b, c] = ids::<3>(&mut ecs);

    ecs.relate_with::<Marks>(a, b, 7)?;
    assert_eq!(ecs.relation::<Marks>().payload(a, b), Some(&7));
    ecs.relate_with::<Marks>(a, b, 8)?;
    assert_eq!(ecs.relation::<Marks>().edges(a).len(), 1);
    assert_eq!(ecs.relation::<Marks>().payload(a, b), Some(&8));
    ecs.relate_with::<Marks>(a, c, 9)?;
    assert_eq!(targets_of::<Marks>(&ecs, a), [c]);
    assert_eq!(ecs.relation::<Marks>().payload(a, c), Some(&9));
    assert_eq!(ecs.set_payload::<Marks>(a, c, 10), Ok(true));
    assert_eq!(ecs.set_payload::<Marks>(a, b, 11), Ok(false));
    assert_eq!(ecs.relation::<Marks>().payload(a, c), Some(&10));

    ecs.relate_with::<Grades>(a, b, 1)?;
    ecs.relate_with::<Grades>(a, c, 2)?;
    ecs.relate_with::<Grades>(a, b, 3)?;
    let edges: Vec<_> = ecs.relation::<Grades>().edges(a).iter().map(|e| (e.target(), e.payload)).collect();
    assert_eq!(edges, [(b, 3), (c, 2)]);
    assert_eq!(ecs.set_payload::<Grades>(a, c, 4), Ok(true));
    assert_eq!(ecs.relation::<Grades>().payload(a, c), Some(&4));

    ecs.relate_with::<Pals>(a, b, 5)?;
    assert_eq!(ecs.relation::<Pals>().payload(b, a), Some(&5));
    ecs.relate_with::<Pals>(b, a, 6)?;
    assert_eq!(ecs.relation::<Pals>().payload(a, b), Some(&6));
    assert_eq!(ecs.set_payload::<Pals>(a, b, 7), Ok(true));
    assert_eq!(ecs.relation::<Pals>().payload(a, b), Some(&7));
    assert_eq!(ecs.relation::<Pals>().payload(b, a), Some(&7));
    assert_eq!(ecs.relation::<Pals>().edges(a).len(), 1);

    assert_eq!(ecs.unrelate_all::<Grades>(a), Ok(2));
    assert!(ecs.relation::<Grades>().edges(a).is_empty());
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

/// Checks, for every live record of `live`, that each edge of `R` from it
/// leads to a live record that lists it as a source, and that each source it
/// lists has an edge to it.
fn check_directed<R: Relation>(db: &Database, live: &[Id]) {
    let rel = db.relation::<R>();
    for &id in live {
        for t in targets_of::<R>(db, id) {
            assert!(db.is_alive(t), "an edge from {id} leads to dead {t}");
            assert!(rel.sources(t).contains(&id), "{t} doesn't list {id}");
        }
        for &s in rel.sources(id) {
            assert!(db.is_alive(s), "{id} lists dead source {s}");
            assert!(targets_of::<R>(db, s).contains(&id), "{s} has no edge to {id}");
        }
    }
}

/// Random relating, unrelating, and deleting across relations with many
/// targets, one target, a deleting target, and both ends, checked after
/// every step: no record is left with edges to or from a dead record, and
/// both directions of every edge agree.
#[test]
fn deletes_leave_no_edges_behind() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    let mut live: Vec<Id> = ids::<48>(&mut db).to_vec();

    for step in 0..6_000 {
        let a = live[(rng.next() as usize) % live.len()];
        let b = live[(rng.next() as usize) % live.len()];
        match rng.next() % 9 {
            0 => db.relate_with::<Supplies>(a, b, 1.0)?,
            1 => db.relate_with::<Rates>(a, b, 2)?,
            2 => db.relate_with::<Pals>(a, b, 3)?,
            3 => _ = db.relate::<PartOf>(a, b),
            4 => _ = db.unrelate::<Supplies>(a, b)?,
            5 => _ = db.unrelate::<Pals>(a, b)?,
            _ => {
                db.delete(a)?;
                live.retain(|&id| db.is_alive(id));
                while live.len() < 48 {
                    live.push(db.insert::<Pos>(step as f32)?);
                }
            }
        }

        check_directed::<Supplies>(&db, &live);
        check_directed::<Rates>(&db, &live);
        check_directed::<PartOf>(&db, &live);
        for &id in &live {
            for t in targets_of::<Pals>(&db, id) {
                assert!(db.is_alive(t), "step {step}: {id} is pals with dead {t}");
                assert!(targets_of::<Pals>(&db, t).contains(&id), "step {step}: {t} doesn't hold the edge to {id}");
            }
        }
    }
    Ok(())
}
