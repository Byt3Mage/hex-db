use std::error::Error;

use hex_db::{Database, Edge, Id, Query, Row, TableQuery, schema};

schema! {

    pub component Pos: f32;

    pub relation Friends { symmetric: many, payload: u32 }
    pub relation Married { symmetric: one, payload: u32 }
    pub relation Allies { symmetric: many, on_target_delete: delete }
}

fn ids<const N: usize>(s: &mut Database) -> [Id; N] {
    s.insert_n::<N, Pos>(|i, _| i as f32).unwrap()
}

fn pairs(edges: &[Edge<u32>]) -> Vec<(Id, u32)> {
    edges.iter().map(|e| (e.target(), e.payload)).collect()
}

fn friends(s: &Database, id: Id) -> Vec<(Id, u32)> {
    pairs(s.relation::<Friends>().edges(id))
}

fn spouse(s: &Database, id: Id) -> Option<(Id, u32)> {
    s.get::<&Married>(id).ok().map(|e| (e.target(), e.payload))
}

#[test]
fn many_edges_are_held_by_both_ends() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let [a, b, c] = ids::<3>(&mut s);

    s.relate_with::<Friends>(a, b, 1)?;
    s.relate_with::<Friends>(c, a, 2)?;
    assert_eq!(friends(&s, a), [(b, 1), (c, 2)]);
    assert_eq!(friends(&s, b), [(a, 1)]);
    assert_eq!(friends(&s, c), [(a, 2)]);
    assert!(s.has::<Friends>(a)? && s.has::<Friends>(b)? && s.has::<Friends>(c)?);

    s.relate_with::<Friends>(b, a, 5)?;
    assert_eq!(friends(&s, a), [(b, 5), (c, 2)]);
    assert_eq!(friends(&s, b), [(a, 5)]);

    assert!(s.unrelate::<Friends>(b, a)?);
    assert!(!s.unrelate::<Friends>(a, b)?);
    assert_eq!(friends(&s, a), [(c, 2)]);
    assert!(friends(&s, b).is_empty());
    assert!(!s.has::<Friends>(b)?);
    assert!(s.has::<Friends>(a)?);

    assert!(s.unrelate::<Friends>(a, c)?);
    assert!(!s.has::<Friends>(a)? && !s.has::<Friends>(c)?);
    Ok(())
}

#[test]
fn one_edge_per_record_replaces_both_partners() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let [a, b, c, d] = ids::<4>(&mut s);

    s.relate_with::<Married>(a, b, 1)?;
    assert_eq!(spouse(&s, a), Some((b, 1)));
    assert_eq!(spouse(&s, b), Some((a, 1)));

    s.relate_with::<Married>(a, c, 2)?;
    assert_eq!(spouse(&s, a), Some((c, 2)));
    assert_eq!(spouse(&s, c), Some((a, 2)));
    assert_eq!(spouse(&s, b), None);
    assert!(!s.has::<Married>(b)?);

    s.relate_with::<Married>(d, c, 3)?;
    assert_eq!(spouse(&s, d), Some((c, 3)));
    assert_eq!(spouse(&s, c), Some((d, 3)));
    assert_eq!(spouse(&s, a), None);

    s.relate_with::<Married>(c, d, 4)?;
    assert_eq!(spouse(&s, d), Some((c, 4)));
    assert_eq!(spouse(&s, c), Some((d, 4)));

    s.relate_with::<Married>(b, a, 5)?;
    assert!(s.unrelate::<Married>(a, b)?);
    assert_eq!((spouse(&s, a), spouse(&s, b)), (None, None));
    assert_eq!(*s.get::<&Pos>(a)?, 0.0);
    Ok(())
}

#[test]
fn self_edges_are_held_once() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let [a, b] = ids::<2>(&mut s);

    s.relate_with::<Friends>(a, a, 1)?;
    s.relate_with::<Friends>(a, b, 2)?;
    assert_eq!(friends(&s, a), [(a, 1), (b, 2)]);
    assert!(s.set_payload::<Friends>(a, a, 3)?);
    assert_eq!(friends(&s, a), [(a, 3), (b, 2)]);
    assert!(s.unrelate::<Friends>(a, a)?);
    assert_eq!(friends(&s, a), [(b, 2)]);

    s.relate_with::<Married>(a, b, 1)?;
    s.relate_with::<Married>(a, a, 2)?;
    assert_eq!(spouse(&s, a), Some((a, 2)));
    assert_eq!(spouse(&s, b), None);
    s.relate_with::<Married>(a, b, 3)?;
    assert_eq!(spouse(&s, a), Some((b, 3)));
    assert_eq!(spouse(&s, b), Some((a, 3)));
    Ok(())
}

#[test]
fn set_payload_writes_both_ends() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let [a, b, c] = ids::<3>(&mut s);
    s.relate_with::<Friends>(a, b, 1)?;
    s.relate_with::<Married>(a, b, 1)?;

    let since = s.advance_tick();
    assert!(s.set_payload::<Friends>(b, a, 7)?);
    assert!(s.set_payload::<Married>(b, a, 8)?);
    assert_eq!(friends(&s, a), [(b, 7)]);
    assert_eq!(friends(&s, b), [(a, 7)]);
    assert_eq!(spouse(&s, a), Some((b, 8)));
    assert_eq!(spouse(&s, b), Some((a, 8)));
    assert_eq!(s.relation_written::<Friends>(), since);
    assert_eq!(s.relation_written::<Married>(), since);

    let mut stamped = 0;
    Query::<&Married>::new(&s).view(&s)?.each_archetype(since, |rows| stamped += rows.len());
    assert_eq!(stamped, 2);

    assert!(!s.set_payload::<Friends>(a, c, 3)?);
    assert!(!s.set_payload::<Married>(c, a, 3)?);
    assert!(friends(&s, c).is_empty());
    Ok(())
}

#[test]
fn deleting_either_end_removes_the_other_copy() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let [a, b, c, d] = ids::<4>(&mut s);
    s.relate_with::<Friends>(a, b, 1)?;
    s.relate_with::<Friends>(c, a, 2)?;
    s.relate_with::<Friends>(b, c, 3)?;
    s.relate_with::<Married>(d, a, 4)?;

    s.delete(a)?;
    assert_eq!(friends(&s, b), [(c, 3)]);
    assert_eq!(friends(&s, c), [(b, 3)]);
    assert_eq!(spouse(&s, d), None);
    assert!(!s.has::<Married>(d)?);

    s.delete(c)?;
    assert!(friends(&s, b).is_empty());
    assert!(!s.has::<Friends>(b)?);
    Ok(())
}

#[test]
fn deleting_with_delete_takes_the_connected_records() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let [a, b, c, d, e] = ids::<5>(&mut s);
    s.relate::<Allies>(a, b)?;
    s.relate::<Allies>(c, b)?;
    s.relate::<Allies>(c, a)?;
    s.relate::<Allies>(d, d)?;

    s.delete(b)?;
    assert!(!s.is_alive(a) && !s.is_alive(b) && !s.is_alive(c));
    assert!(s.is_alive(d) && s.is_alive(e));
    assert_eq!(s.relation::<Allies>().edges(d).len(), 1);

    s.delete(d)?;
    assert!(s.is_alive(e));
    Ok(())
}

#[test]
fn rows_and_table_queries_see_both_ends() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let [a, b, c] = ids::<3>(&mut s);
    s.relate_with::<Friends>(a, b, 1)?;
    s.relate_with::<Friends>(b, c, 2)?;

    let mut rows = vec![];
    Query::<(Id, Row<&Friends>)>::new(&s).view(&s)?.iter().for_each(|(id, e)| rows.push((id, pairs(e))));
    rows.sort_by_key(|(id, _)| *id);
    assert_eq!(rows, [(a, vec![(b, 1)]), (b, vec![(a, 1), (c, 2)]), (c, vec![(b, 2)]),]);

    let mut walked = vec![];
    TableQuery::<&Friends, Id>::new(&s).view(&s)?.iter().for_each(|(e, id)| walked.push((id, e.len())));
    walked.sort();
    let mut expected = vec![(a, 1), (b, 2), (c, 1)];
    expected.sort();
    assert_eq!(walked, expected);
    Ok(())
}

#[test]
fn commands_relate_symmetric_relations() -> Result<(), Box<dyn Error>> {
    let mut s = Database::new();
    let [a, b] = ids::<2>(&mut s);
    let mut cmd = s.commands();
    cmd.relate_with::<Friends>(a, b, 1);
    cmd.set_payload::<Friends>(b, a, 4);
    cmd.relate_with::<Married>(b, a, 2);
    assert_eq!(s.flush_commands(), 0);
    assert_eq!(friends(&s, a), [(b, 4)]);
    assert_eq!(spouse(&s, a), Some((b, 2)));

    let mut cmd = s.commands();
    cmd.unrelate::<Friends>(b, a);
    cmd.unrelate::<Married>(a, b);
    assert_eq!(s.flush_commands(), 0);
    assert!(friends(&s, a).is_empty() && friends(&s, b).is_empty());
    assert_eq!((spouse(&s, a), spouse(&s, b)), (None, None));
    Ok(())
}
