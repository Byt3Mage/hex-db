use std::{collections::HashMap, error::Error};

use hex_db::{Cascade, Database, GetError, Id, Query, RelateError, Up, insert, schema};

schema! {

    #[derive(Debug, Default, PartialEq)]
    pub component Local { scale: f32, offset: f32 }

    #[derive(Debug, Default, PartialEq)]
    pub component World { scale: f32, offset: f32 }

    pub component Marked;

    pub relation ChildOf { hierarchy }
    pub relation MountedOn { hierarchy, on_target_delete: delete }
    pub relation Leads { hierarchy, sources: one, payload: u32 }
    pub relation Near { targets: one, cycles: forbidden }
}

fn node(db: &mut Database, scale: f32, offset: f32) -> Id {
    insert!(db, { Local { scale, offset }, World { scale: 1.0, offset: 0.0 } }).unwrap()
}

fn compose(parent: &World, local: &Local) -> World {
    World { scale: parent.scale * local.scale, offset: parent.offset + (parent.scale * local.offset) }
}

fn depth(db: &Database, id: Id) -> u32 {
    db.relation::<ChildOf>().depth(id).unwrap()
}

/// Runs the propagation pass, returning the depth of each visited row in
/// visiting order.
fn propagate(db: &mut Database) -> Vec<u32> {
    let mut visited = vec![];
    let mut pass = Query::<(Id, &Local, &mut World, Option<Up<ChildOf, &World>>), Cascade<ChildOf>>::new(db);
    pass.run(db).unwrap().each(|(id, local, world, parent)| {
        visited.push(id);
        *world = match parent {
            Some(p) => compose(p, local),
            None => World { scale: local.scale, offset: local.offset },
        };
    });
    visited.iter().map(|&id| depth(db, id)).collect()
}

/// Each node's world value, computed from its ancestors.
fn reference(db: &Database, id: Id) -> World {
    let local = *db.get::<&Local>(id).unwrap();
    match db.relation::<ChildOf>().parent(id) {
        Some(p) => compose(&reference(db, p), &local),
        None => World { scale: local.scale, offset: local.offset },
    }
}

#[test]
fn depth_follows_relate_and_unrelate() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let [a, b, c] = [0, 1, 2].map(|i| node(&mut db, 1.0, i as f32));

    db.relate::<ChildOf>(b, a)?;
    db.relate::<ChildOf>(c, b)?;
    assert_eq!([depth(&db, a), depth(&db, b), depth(&db, c)], [0, 1, 2]);

    assert!(db.unrelate::<ChildOf>(b, a)?);
    assert_eq!([depth(&db, a), depth(&db, b), depth(&db, c)], [0, 0, 1]);
    assert_eq!(db.relation::<ChildOf>().parent(b), None);
    assert_eq!(db.relation::<ChildOf>().parent(c), Some(b));
    Ok(())
}

#[test]
fn reparenting_moves_subtrees_by_the_depth_change() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let ids: Vec<Id> = (0..6).map(|i| node(&mut db, 1.0, i as f32)).collect();
    let [a, b, c, d, e, f] = ids[..] else { unreachable!() };
    db.relate::<ChildOf>(b, a)?;
    db.relate::<ChildOf>(c, b)?;
    db.relate::<ChildOf>(e, d)?;
    db.relate::<ChildOf>(f, e)?;

    db.relate::<ChildOf>(d, c)?;
    assert_eq!([depth(&db, d), depth(&db, e), depth(&db, f)], [3, 4, 5]);

    db.relate::<ChildOf>(d, a)?;
    assert_eq!([depth(&db, d), depth(&db, e), depth(&db, f)], [1, 2, 3]);

    let other = node(&mut db, 1.0, 9.0);
    let leaf = node(&mut db, 1.0, 9.0);
    db.relate::<ChildOf>(leaf, other)?;
    db.relate::<ChildOf>(d, leaf)?;
    db.relate::<ChildOf>(d, b)?;
    assert_eq!([depth(&db, d), depth(&db, e), depth(&db, f)], [2, 3, 4]);
    assert_eq!(db.relation::<ChildOf>().children(b), [c, d]);
    assert!(db.relation::<ChildOf>().children(leaf).is_empty());
    Ok(())
}

#[test]
fn cycles_are_refused() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let [a, b, c] = [0, 1, 2].map(|i| node(&mut db, 1.0, i as f32));
    db.relate::<ChildOf>(b, a)?;
    db.relate::<ChildOf>(c, b)?;
    assert_eq!(db.relate::<ChildOf>(a, a), Err(RelateError::FormsCycle));
    assert_eq!(db.relate::<ChildOf>(a, c), Err(RelateError::FormsCycle));
    assert_eq!([depth(&db, a), depth(&db, b), depth(&db, c)], [0, 1, 2]);

    db.relate::<ChildOf>(c, a)?;
    assert_eq!(depth(&db, c), 1);
    Ok(())
}

#[test]
fn deleting_a_parent_frees_its_subtrees() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let [a, b, c, d] = [0, 1, 2, 3].map(|i| node(&mut db, 1.0, i as f32));
    db.relate::<ChildOf>(b, a)?;
    db.relate::<ChildOf>(c, b)?;
    db.relate::<ChildOf>(d, a)?;

    db.delete(a)?;
    assert_eq!([depth(&db, b), depth(&db, c), depth(&db, d)], [0, 1, 0]);
    assert_eq!(db.relation::<ChildOf>().parent(b), None);
    assert_eq!(db.relation::<ChildOf>().parent(c), Some(b));
    assert_eq!(db.relation::<ChildOf>().depth(a), None);
    Ok(())
}

#[test]
fn deleting_with_delete_takes_the_subtree() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let [a, b, c, d] = [0, 1, 2, 3].map(|i| node(&mut db, 1.0, i as f32));
    db.relate::<MountedOn>(b, a)?;
    db.relate::<MountedOn>(c, b)?;
    db.relate::<ChildOf>(d, c)?;

    db.delete(a)?;
    assert!(!db.is_alive(a) && !db.is_alive(b) && !db.is_alive(c));
    assert!(db.is_alive(d));
    assert_eq!(depth(&db, d), 0);
    Ok(())
}

#[test]
fn one_source_per_target_frees_the_replaced_child() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let [a, b, c, d] = [0, 1, 2, 3].map(|i| node(&mut db, 1.0, i as f32));
    db.relate_with::<Leads>(b, a, 1)?;
    db.relate_with::<Leads>(d, b, 2)?;
    db.relate_with::<Leads>(c, a, 3)?;

    let leads = db.relation::<Leads>();
    assert_eq!(leads.parent(b), None);
    assert_eq!([leads.depth(b), leads.depth(d), leads.depth(c)], [Some(0), Some(1), Some(1)]);
    assert_eq!(leads.payload(c, a), Some(&3));
    Ok(())
}

#[test]
fn components_keep_the_depth() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let [a, b, c] = [0, 1, 2].map(|i| node(&mut db, 1.0, i as f32));
    db.relate::<ChildOf>(b, a)?;
    db.relate::<ChildOf>(c, b)?;

    insert!(db, b, { Marked })?;
    assert_eq!(depth(&db, b), 1);
    db.remove::<Marked>(b)?;
    db.remove::<World>(c)?;
    assert_eq!([depth(&db, b), depth(&db, c)], [1, 2]);
    insert!(db, c, { World { scale: 1.0, offset: 0.0 } })?;
    assert_eq!(depth(&db, c), 2);
    Ok(())
}

#[test]
fn several_hierarchies_keep_separate_depths() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let [a, b, c] = [0, 1, 2].map(|i| node(&mut db, 1.0, i as f32));
    db.relate::<ChildOf>(b, a)?;
    db.relate::<ChildOf>(c, b)?;
    db.relate::<MountedOn>(a, c)?;

    assert_eq!(db.relation::<MountedOn>().depth(a), Some(1));
    assert_eq!(db.relation::<MountedOn>().depth(c), Some(0));
    assert_eq!([depth(&db, a), depth(&db, b), depth(&db, c)], [0, 1, 2]);

    db.unrelate::<ChildOf>(c, b)?;
    assert_eq!(db.relation::<MountedOn>().depth(a), Some(1));
    assert_eq!(depth(&db, c), 0);
    Ok(())
}

#[test]
fn cascade_visits_parents_first() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let mut rng = 0x2545F4914F6CDD1Du64;
    let mut next = |n: usize| {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        (rng % (n as u64)) as usize
    };

    let mut ids: Vec<Id> = (0..200).map(|i| node(&mut db, 1.0 + ((i % 3) as f32 * 0.5), (i % 7) as f32)).collect();
    for round in 0..40 {
        for _ in 0..50 {
            let child = ids[next(ids.len())];
            let parent = ids[next(ids.len())];
            match db.relate::<ChildOf>(child, parent) {
                Ok(()) | Err(RelateError::FormsCycle) => {}
                Err(e) => return Err(e.into()),
            }
        }
        for _ in 0..5 {
            let child = ids[next(ids.len())];
            if let Some(parent) = db.relation::<ChildOf>().parent(child) {
                db.unrelate::<ChildOf>(child, parent)?;
            }
        }
        if round % 4 == 3 {
            let gone = ids.swap_remove(next(ids.len()));
            db.delete(gone)?;
            ids.push(node(&mut db, 2.0, 1.0));
        }

        let depths = propagate(&mut db);
        assert_eq!(depths.len(), ids.len());
        assert!(depths.windows(2).all(|w| w[0] <= w[1]), "visited out of depth order");
        for &id in &ids {
            assert_eq!(*db.get::<&World>(id)?, reference(&db, id));
            let rel = db.relation::<ChildOf>();
            assert_eq!(rel.depth(id), Some(rel.ancestors(id).count() as u32));
        }
    }
    Ok(())
}

#[test]
fn up_reads_the_parent_and_skips_parents_without_the_data() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let root = node(&mut db, 2.0, 1.0);
    let bare = insert!(db, { Local { scale: 1.0, offset: 0.0 } })?;
    let a = node(&mut db, 1.0, 1.0);
    let b = node(&mut db, 1.0, 1.0);
    db.relate::<ChildOf>(a, root)?;
    db.relate::<ChildOf>(b, bare)?;
    propagate(&mut db);

    let mut seen = HashMap::new();
    Query::<(Id, Up<ChildOf, &World>)>::new(&db).view(&db)?.iter().for_each(|(id, parent)| {
        seen.insert(id, *parent);
    });
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[&a], World { scale: 2.0, offset: 1.0 });

    assert_eq!(*db.get::<Up<ChildOf, &World>>(a)?, World { scale: 2.0, offset: 1.0 });
    assert!(matches!(db.get::<Up<ChildOf, &World>>(root), Err(GetError::NoMatch)));
    assert!(matches!(db.get::<Up<ChildOf, &World>>(b), Err(GetError::NoMatch)));
    assert!(matches!(db.get::<Up<ChildOf, Up<ChildOf, &Local>>>(b), Err(GetError::NoMatch)));
    Ok(())
}

/// Consecutive rows whose parents sit in the same archetype, in another
/// archetype that still matches, and in one that doesn't, so that `Up`
/// reuses, replaces, and drops what it remembers from row to row, one and
/// two levels up.
#[test]
fn up_follows_parents_across_archetypes() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let world = |scale: f32| World { scale, offset: 0.0 };
    let full = [node(&mut db, 1.0, 0.0), node(&mut db, 1.0, 0.0)];
    let marked = node(&mut db, 1.0, 0.0);
    db.write::<Marked>(marked, Marked)?;
    let bare = insert!(db, { Local { scale: 1.0, offset: 0.0 } })?;
    db.write::<World>(full[0], world(10.0))?;
    db.write::<World>(full[1], world(11.0))?;
    db.write::<World>(marked, world(12.0))?;

    let parents = [full[0], full[0], marked, bare, full[1], bare, marked, full[0]];
    let expected = [Some(10.0), Some(10.0), Some(12.0), None, Some(11.0), None, Some(12.0), Some(10.0)];
    let children: Vec<Id> = parents
        .iter()
        .map(|&p| {
            let child = node(&mut db, 1.0, 0.0);
            db.relate::<ChildOf>(child, p).map(|()| child)
        })
        .collect::<Result<_, _>>()?;
    let grandchildren: Vec<Id> = children
        .iter()
        .map(|&c| {
            let grandchild = node(&mut db, 1.0, 0.0);
            db.relate::<ChildOf>(grandchild, c).map(|()| grandchild)
        })
        .collect::<Result<_, _>>()?;

    let mut parent_of = Query::<(Id, Option<Up<ChildOf, &World>>)>::new(&db);
    let mut each = HashMap::new();
    parent_of.view(&db)?.each(|(id, w)| _ = each.insert(id, w.map(|w| w.scale)));
    let iter: HashMap<Id, Option<f32>> = parent_of.view(&db)?.iter().map(|(id, w)| (id, w.map(|w| w.scale))).collect();
    for (k, &child) in children.iter().enumerate() {
        assert_eq!(each[&child], expected[k], "child {k}, each");
        assert_eq!(iter[&child], expected[k], "child {k}, iter");
        assert_eq!(db.get::<Up<ChildOf, &World>>(child).ok().map(|w| w.scale), expected[k], "child {k}, get");
    }

    let mut grandparent_of = Query::<(Id, Option<Up<ChildOf, Up<ChildOf, &World>>>)>::new(&db);
    let mut each = HashMap::new();
    grandparent_of.view(&db)?.each(|(id, w)| _ = each.insert(id, w.map(|w| w.scale)));
    for (k, &grandchild) in grandchildren.iter().enumerate() {
        assert_eq!(each[&grandchild], expected[k], "grandchild {k}");
    }
    for &child in &children {
        assert_eq!(each[&child], None, "children's parents are roots");
    }
    Ok(())
}

#[test]
fn up_reaches_grandparents_and_works_without_a_hierarchy() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let [a, b, c] = [0, 1, 2].map(|i| node(&mut db, 1.0, i as f32));
    db.relate::<ChildOf>(b, a)?;
    db.relate::<ChildOf>(c, b)?;
    assert_eq!(db.get::<Up<ChildOf, Up<ChildOf, &Local>>>(c)?.offset, 0.0);

    db.relate::<Near>(a, c)?;
    assert_eq!(db.get::<Up<Near, &Local>>(a)?.offset, 2.0);
    let near = db.relation::<Near>();
    assert_eq!(near.ancestors(a).collect::<Vec<_>>(), [c]);
    assert_eq!(near.children(c), [a]);
    Ok(())
}

#[test]
fn helpers_walk_the_tree() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let ids: Vec<Id> = (0..6).map(|i| node(&mut db, 1.0, i as f32)).collect();
    let [a, b, c, d, e, f] = ids[..] else { unreachable!() };
    db.relate::<ChildOf>(b, a)?;
    db.relate::<ChildOf>(c, a)?;
    db.relate::<ChildOf>(d, b)?;
    db.relate::<ChildOf>(e, b)?;
    db.relate::<ChildOf>(f, c)?;

    let rel = db.relation::<ChildOf>();
    assert_eq!(rel.parent(d), Some(b));
    assert_eq!(rel.parent(a), None);
    assert_eq!(rel.children(a), [b, c]);
    assert_eq!(rel.ancestors(d).collect::<Vec<_>>(), [b, a]);
    assert_eq!(rel.ancestors(a).count(), 0);
    assert_eq!(rel.descendants(a).collect::<Vec<_>>(), [b, c, d, e, f]);
    assert_eq!(rel.descendants(f).count(), 0);
    assert_eq!(rel.depth(f), Some(2));

    let rel = db.relation_mut::<ChildOf>();
    assert_eq!(rel.descendants(b).collect::<Vec<_>>(), [d, e]);
    assert_eq!(rel.depth(e), Some(2));
    Ok(())
}

#[test]
fn commands_relate_hierarchies() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let [a, b, c] = [0, 1, 2].map(|i| node(&mut db, 1.0, i as f32));
    let mut cmd = db.commands();
    cmd.relate::<ChildOf>(b, a);
    cmd.relate::<ChildOf>(c, b);
    cmd.relate::<ChildOf>(a, c);
    assert_eq!(db.flush_commands(), 1);
    assert_eq!([depth(&db, a), depth(&db, b), depth(&db, c)], [0, 1, 2]);

    let mut cmd = db.commands();
    cmd.unrelate::<ChildOf>(b, a);
    assert_eq!(db.flush_commands(), 0);
    assert_eq!([depth(&db, b), depth(&db, c)], [0, 1]);
    Ok(())
}

#[test]
fn depth_moves_count_as_row_changes() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let [a, b, c] = [0, 1, 2].map(|i| node(&mut db, 1.0, i as f32));
    db.relate::<ChildOf>(b, a)?;
    let since = db.advance_tick();

    let mut changed = 0;
    Query::<&Local>::new(&db).view(&db)?.each_archetype(since, |rows| changed += rows.len());
    assert_eq!(changed, 0);

    db.relate::<ChildOf>(c, b)?;
    Query::<&Local>::new(&db).view(&db)?.each_archetype(since, |rows| changed += rows.len());
    assert!(changed >= 1);
    Ok(())
}
