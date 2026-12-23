use std::error::Error;

use hex_db::{Database, Edge, Id, Query, QuerySet, Row, TableQuery, Tick, Without, schema};

schema! {

    pub component Pos: f32;
    pub component Enemy;

    pub relation Sees { payload: u32 }
    pub relation Holds { targets: one, payload: u32 }
}

/// A walked source: its id, its position, and its edges.
type Walked = (Id, f32, Vec<(Id, u32)>);

fn pairs(edges: &[Edge<u32>]) -> Vec<(Id, u32)> {
    edges.iter().map(|e| (e.target(), e.payload)).collect()
}

#[test]
fn rows_join_a_sources_edges() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let [a, b, c] = s.insert_n::<3, Pos>(|i, _| i as f32)?;
    s.relate_with::<Sees>(a, b, 1)?;
    s.relate_with::<Sees>(a, c, 2)?;
    s.relate_with::<Sees>(c, a, 3)?;

    let mut seen = vec![];
    Query::<(Id, Row<&Sees>)>::new(&s).view(&s)?.iter().for_each(|(id, edges)| seen.push((id, pairs(edges))));
    seen.sort_by_key(|(id, _)| *id);
    assert_eq!(seen, [(a, vec![(b, 1), (c, 2)]), (c, vec![(a, 3)])]);

    let mut all = vec![];
    Query::<(Id, Option<Row<&Sees>>)>::new(&s).view(&s)?.iter().for_each(|(id, edges)| {
        all.push((id, edges.map(|e| e.len())));
    });
    all.sort_by_key(|(id, _)| *id);
    assert_eq!(all, [(a, Some(2)), (b, None), (c, Some(1))]);

    assert_eq!(pairs(s.get::<Row<&Sees>>(c)?), [(a, 3)]);
    assert!(s.get::<Row<&Sees>>(b).is_err());
    Ok(())
}

#[test]
fn rows_match_only_archetypes_with_the_tag() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let [a, b, c] = s.insert_n::<3, Pos>(|i, _| i as f32)?;
    s.relate::<Sees>(a, b)?;

    let mut sources = Query::<(Row<&mut Sees>, &mut Pos)>::new(&s);
    let mut rest = Query::<&mut Pos, Without<Sees>>::new(&s);
    let (mut sources, mut rest) = (&mut sources, &mut rest).run(&mut s)?;
    let mut n = 0;
    sources.each(|(_, pos)| {
        *pos += 10.0;
        n += 1;
    });
    rest.each(|pos| *pos += 100.0);
    assert_eq!(n, 1);

    assert_eq!(*s.get::<&Pos>(a)?, 10.0);
    assert_eq!(*s.get::<&Pos>(b)?, 101.0);
    assert_eq!(*s.get::<&Pos>(c)?, 102.0);
    Ok(())
}

#[test]
fn writable_rows_write_payloads_and_stamp_the_relation() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let [a, b, c] = s.insert_n::<3, Pos>(|i, _| i as f32)?;
    s.relate_with::<Sees>(a, b, 1)?;
    s.relate_with::<Sees>(a, c, 2)?;
    s.relate_with::<Sees>(b, c, 5)?;

    let related = s.relation_written::<Sees>();
    let _ = s.advance_tick();
    Query::<Row<&Sees>>::new(&s).view(&s)?.iter().for_each(|_| {});
    TableQuery::<&Sees>::new(&s).view(&s)?.iter().for_each(|_| {});
    assert_eq!(s.relation_written::<Sees>(), related);

    let since = s.advance_tick();
    Query::<(&Pos, Row<&mut Sees>)>::new(&s).run(&mut s)?.each(|(pos, mut edges)| {
        for (_, p) in edges.iter_mut() {
            *p += *pos as u32;
        }
        if let Some(p) = edges.payload_mut(c) {
            *p *= 10;
        }
        assert!(!edges.is_empty());
    });
    assert_eq!(s.relation_written::<Sees>(), since);

    let r = s.relation::<Sees>();
    assert_eq!(pairs(r.edges(a)), [(b, 1), (c, 20)]);
    assert_eq!(pairs(r.edges(b)), [(c, 60)]);
    assert_eq!(r.sources(c), &[a, b]);
    Ok(())
}

#[test]
fn table_queries_walk_every_source_with_edges() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let [a, b, c, d] = s.insert_n::<4, Pos>(|i, _| i as f32)?;
    s.relate_with::<Sees>(a, b, 1)?;
    s.relate_with::<Sees>(b, c, 2)?;
    s.relate_with::<Sees>(b, d, 3)?;
    s.relate_with::<Sees>(d, a, 4)?;

    let walk = |s: &Database| -> Result<Vec<Walked>, Box<dyn Error>> {
        let mut out = vec![];
        TableQuery::<&Sees, (Id, &Pos)>::new(s).view(s)?.iter().for_each(|(edges, (id, pos))| {
            out.push((id, *pos, pairs(edges)));
        });
        out.sort_by_key(|(id, ..)| *id);
        Ok(out)
    };

    assert_eq!(walk(&s)?, [(a, 0.0, vec![(b, 1)]), (b, 1.0, vec![(c, 2), (d, 3)]), (d, 3.0, vec![(a, 4)]),]);

    assert!(s.unrelate::<Sees>(a, b)?);
    s.delete(d)?;
    assert_eq!(walk(&s)?, [(b, 1.0, vec![(c, 2)])]);

    TableQuery::<&mut Sees>::new(&s).run(&mut s)?.each(|(mut edges, ())| {
        if let Some(p) = edges.payload_mut(c) {
            *p = 9;
        }
    });
    assert_eq!(s.relation::<Sees>().payload(b, c), Some(&9));
    Ok(())
}

#[test]
fn clearing_sources_keeps_the_other_lists_intact() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let sources = s.insert_n::<6, Pos>(|i, _| i as f32)?;
    let targets = s.insert_n::<4, Pos>(|i, _| (10 + i) as f32)?;
    for (i, &src) in sources.iter().enumerate() {
        for (j, &tgt) in targets.iter().enumerate().take(i % 4 + 1) {
            s.relate_with::<Sees>(src, tgt, ((i * 10) + j) as u32)?;
        }
    }

    s.delete(sources[0])?;
    for &t in &targets[..2] {
        assert!(s.unrelate::<Sees>(sources[3], t)?);
    }
    for &t in &targets[2..4] {
        assert!(s.unrelate::<Sees>(sources[3], t)?);
    }
    s.delete(targets[1])?;

    let r = s.relation::<Sees>();
    for (i, &src) in sources.iter().enumerate().skip(1) {
        let expected: Vec<(Id, u32)> = targets
            .iter()
            .enumerate()
            .take(i % 4 + 1)
            .filter(|&(j, _)| (i != 3) && (j != 1))
            .map(|(j, &t)| (t, ((i * 10) + j) as u32))
            .collect();
        assert_eq!(pairs(r.edges(src)), expected, "source {i}");
        assert_eq!(s.has::<Sees>(src)?, !expected.is_empty());
    }
    for (j, &t) in targets.iter().enumerate().filter(|&(j, _)| j != 1) {
        let mut expected: Vec<Id> = sources
            .iter()
            .enumerate()
            .skip(1)
            .filter(|&(i, _)| (i != 3) && (j < (i % 4 + 1)))
            .map(|(_, &src)| src)
            .collect();
        expected.sort();
        let mut got = r.sources(t).to_vec();
        got.sort();
        assert_eq!(got, expected, "target {j}");
    }

    let mut walked = vec![];
    TableQuery::<&Sees, Id>::new(&s).view(&s)?.iter().for_each(|(_, id)| walked.push(id));
    walked.sort();
    let mut expected: Vec<Id> = [1usize, 2, 4, 5].iter().map(|&i| sources[i]).collect();
    expected.sort();
    assert_eq!(walked, expected);
    Ok(())
}

#[test]
fn set_payload_replaces_existing_payloads_only() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let [a, b, c] = s.insert_n::<3, Pos>(|i, _| i as f32)?;
    s.relate_with::<Sees>(a, b, 1)?;
    s.relate_with::<Holds>(a, b, 1)?;

    let since = s.advance_tick();
    assert!(s.set_payload::<Sees>(a, b, 7)?);
    assert!(s.set_payload::<Holds>(a, b, 8)?);
    assert_eq!(s.relation::<Sees>().payload(a, b), Some(&7));
    assert_eq!(s.get::<&Holds>(a)?.payload, 8);
    assert_eq!(s.relation_written::<Sees>(), since);
    assert_eq!(s.relation_written::<Holds>(), since);

    let later = s.advance_tick();
    let mut q = Query::<&Holds>::new(&s);
    let mut stamped = vec![];
    q.view(&s)?.each_archetype(Tick::ZERO, |_| stamped.push(()));
    assert!(!stamped.is_empty());
    stamped.clear();
    q.view(&s)?.each_archetype(later, |_| stamped.push(()));
    assert!(stamped.is_empty());
    assert!(s.set_payload::<Holds>(a, b, 9)?);
    q.view(&s)?.each_archetype(later, |_| stamped.push(()));
    assert_eq!(stamped.len(), 1);

    let untouched = s.advance_tick();
    assert!(!s.set_payload::<Sees>(a, c, 3)?);
    assert!(!s.set_payload::<Holds>(a, c, 3)?);
    assert!(!s.set_payload::<Sees>(b, a, 3)?);
    assert!(s.relation::<Sees>().edges(b).is_empty());
    assert_eq!(s.get::<&Holds>(a)?.target(), b);
    assert!(s.relation_written::<Sees>() < untouched);

    s.delete(c)?;
    assert!(s.set_payload::<Sees>(c, a, 3).is_err());
    Ok(())
}

#[test]
fn commands_set_payloads() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let [a, b] = s.insert_n::<2, Pos>(|i, _| i as f32)?;
    s.relate_with::<Sees>(a, b, 1)?;
    let mut cmd = s.commands();
    cmd.set_payload::<Sees>(a, b, 6);
    cmd.set_payload::<Sees>(b, a, 2);
    assert_eq!(s.flush_commands(), 0);

    assert_eq!(s.relation::<Sees>().payload(a, b), Some(&6));
    assert!(s.relation::<Sees>().edges(b).is_empty());
    Ok(())
}
