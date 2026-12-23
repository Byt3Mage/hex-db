use std::error::Error;

use hex_db::{Database, Id, insert, schema};

schema! {
    pub component Amount: f32;
    pub component Player;

    #[derive(Debug, PartialEq)]
    pub table Threat { level: u32, target: Id }

    #[derive(Debug, PartialEq)]
    pub table Cooldown { ticks: u32 }

    pub table Stunned;

    #[derive(Debug, PartialEq)]
    #[rows]
    pub table Placed { x: f32, y: f32, shelf: u16 }

    #[derive(Debug, PartialEq)]
    pub table Mixed { flag: u8, wide: u64, half: u16 }

    #[derive(Debug, PartialEq)]
    #[rows]
    pub table Marked { slot: u32, marker: () }
}

fn ids<const N: usize>(ecs: &mut Database) -> [Id; N] {
    ecs.insert_n::<N, Player>(|_, _| Player).unwrap()
}

#[test]
fn put_row_and_evict() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let a = insert!(ecs, { Amount: 9.0 })?;
    let b = ecs.insert_empty()?;

    ecs.put(a, Threat { level: 3, target: b })?;

    assert_eq!(ecs.row::<Threat>(a), Some(Threat { level: 3, target: b }));
    assert_eq!(ecs.row::<Threat>(b), None);

    ecs.put(a, Threat { level: 5, target: a })?;
    assert_eq!(ecs.row::<Threat>(a), Some(Threat { level: 5, target: a }));
    assert_eq!(*ecs.get::<&Amount>(a)?, 9.0);

    assert!(ecs.evict::<Threat>(a));
    assert!(!ecs.evict::<Threat>(a));
    assert_eq!(ecs.row::<Threat>(a), None);

    Ok(())
}

#[test]
fn columns_are_named_by_field_and_indexed_by_row() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let ids = ids::<3>(&mut ecs);

    for (i, &id) in ids.iter().enumerate() {
        ecs.put(id, Threat { level: i as u32, target: ids[0] })?;
    }

    let mut t = ecs.table_mut::<Threat>();
    for (level, target) in t.level.iter_mut().zip(t.target.iter_mut()) {
        *level += 10;
        *target = ids[2];
    }
    let r = t.find(ids[1]).unwrap();
    t.level[r] = 99;

    let t = ecs.table::<Threat>();
    assert_eq!(t.len(), 3);
    assert_eq!(t.ids(), &ids[..]);
    assert_eq!(&*t.level, &[10, 99, 12]);
    assert!(t.target.iter().all(|&id| id == ids[2]));
    assert_eq!(t.find(ids[0]), Some(0));
    assert_eq!(t.level(ids[1]), Some(99));
    assert_eq!(t.row(ids[2]), Some(Threat { level: 12, target: ids[2] }));
    assert_eq!(
        t.iter().map(|(id, row)| (id, row.level)).collect::<Vec<_>>(),
        [(ids[0], 10), (ids[1], 99), (ids[2], 12)]
    );

    let b = ecs.insert_empty()?;
    let t = ecs.table::<Threat>();
    assert_eq!(t.find(b), None);
    assert_eq!(t.level(b), None);
    assert_eq!(t.row(b), None);

    Ok(())
}

#[test]
fn row_tables_view_whole_rows() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let ids = ids::<3>(&mut ecs);

    for (i, &id) in ids.iter().enumerate() {
        let f = i as f32;
        ecs.put(id, Placed { x: f, y: -f, shelf: i as u16 })?;
    }

    let mut t = ecs.table_mut::<Placed>();
    for (_, row) in t.iter_mut() {
        row.x += 10.0;
    }
    let row = t.row_mut(ids[1]).unwrap();
    row.shelf = 7;
    row.y *= 2.0;
    let r = t.find(ids[2]).unwrap();
    t.rows[r].shelf = 9;

    assert!(ecs.evict::<Placed>(ids[0]));

    let t = ecs.table::<Placed>();
    assert_eq!(t.len(), 2);
    assert_eq!(t.ids(), &[ids[2], ids[1]]);
    assert_eq!(&*t.rows, &[Placed { x: 12.0, y: -2.0, shelf: 9 }, Placed { x: 11.0, y: -2.0, shelf: 7 }]);
    assert_eq!(t.row(ids[0]), None);
    assert_eq!(t.row(ids[1]).map(|p| p.shelf), Some(7));
    assert_eq!(t.iter().map(|(id, p)| (id, p.shelf)).collect::<Vec<_>>(), [(ids[2], 9), (ids[1], 7)]);
    assert_eq!(ecs.row::<Placed>(ids[2]).as_ref(), t.row(ids[2]));

    Ok(())
}

#[test]
fn eviction_keeps_other_rows_intact() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let ids = ids::<4>(&mut ecs);

    for (i, &id) in ids.iter().enumerate() {
        ecs.put(id, Cooldown { ticks: i as u32 })?;
    }

    assert!(ecs.evict::<Cooldown>(ids[1]));
    assert!(ecs.evict::<Cooldown>(ids[3]));

    assert_eq!(ecs.row::<Cooldown>(ids[0]), Some(Cooldown { ticks: 0 }));
    assert_eq!(ecs.row::<Cooldown>(ids[2]), Some(Cooldown { ticks: 2 }));
    assert_eq!(ecs.table::<Cooldown>().len(), 2);

    Ok(())
}

#[test]
fn tables_without_fields_record_membership() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let a = ecs.insert_empty()?;
    let b = ecs.insert_empty()?;

    ecs.put(a, Stunned)?;
    assert!(ecs.row::<Stunned>(a).is_some());
    assert!(ecs.row::<Stunned>(b).is_none());
    assert_eq!(ecs.table::<Stunned>().ids(), &[a]);
    assert!(ecs.evict::<Stunned>(a));

    Ok(())
}

#[test]
fn deleting_an_id_evicts_it_from_every_table() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let a = ecs.insert_empty()?;
    let b = ecs.insert_empty()?;

    ecs.put(a, Threat { level: 1, target: b })?;
    ecs.put(a, Cooldown { ticks: 5 })?;
    ecs.put(a, Stunned)?;
    ecs.put(b, Cooldown { ticks: 7 })?;
    ecs.delete(a)?;

    assert!(ecs.row::<Threat>(a).is_none());
    assert!(ecs.row::<Cooldown>(a).is_none());
    assert!(ecs.row::<Stunned>(a).is_none());
    assert_eq!(ecs.row::<Cooldown>(b), Some(Cooldown { ticks: 7 }));

    let c = ecs.insert_empty()?;
    assert_eq!(c.index, a.index);
    assert!(ecs.row::<Cooldown>(c).is_none());

    Ok(())
}

#[test]
fn stale_handles_see_no_rows() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let a = ecs.insert_empty()?;
    ecs.delete(a)?;

    let b = ecs.insert_empty()?;
    assert_eq!(b.index, a.index);
    ecs.put(b, Cooldown { ticks: 2 })?;

    assert!(ecs.row::<Cooldown>(a).is_none());
    assert!(!ecs.evict::<Cooldown>(a));
    assert!(ecs.put(a, Cooldown { ticks: 1 }).is_err());
    assert_eq!(ecs.row::<Cooldown>(b), Some(Cooldown { ticks: 2 }));

    Ok(())
}

#[test]
fn rows_resolve_across_index_pages() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let ids = ids::<5000>(&mut ecs);

    for (i, &id) in ids.iter().enumerate().filter(|(i, _)| i % 3 == 0) {
        ecs.put(id, Cooldown { ticks: i as u32 })?;
    }
    for (i, &id) in ids.iter().enumerate() {
        let expected = (i % 3 == 0).then_some(Cooldown { ticks: i as u32 });
        assert_eq!(ecs.row::<Cooldown>(id), expected);
    }

    Ok(())
}

#[test]
#[should_panic(expected = "index out of bounds")]
fn columns_replaced_in_a_view_are_bounds_checked() {
    let mut ecs = Database::new();
    let [a, b] = ids::<2>(&mut ecs);
    ecs.put(a, Threat { level: 1, target: b }).unwrap();
    ecs.put(b, Threat { level: 2, target: a }).unwrap();

    let mut view = ecs.table::<Threat>();
    view.level = hex_db::ColRef(&[]);
    let _ = view.level(b);
}

#[test]
#[should_panic(expected = "index out of bounds")]
fn rows_replaced_in_a_view_are_bounds_checked() {
    let mut ecs = Database::new();
    let [a, b] = ids::<2>(&mut ecs);
    let placed = Placed { x: 1.0, y: 2.0, shelf: 3 };
    ecs.put(a, placed).unwrap();
    ecs.put(b, placed).unwrap();

    let mut view = ecs.table::<Placed>();
    view.rows = hex_db::ColRef(&[]);
    let _ = view.row(b);
}

#[test]
fn columns_of_mixed_alignment_hold_their_fields() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let [a, b] = ids::<2>(&mut ecs);
    let first = Mixed { flag: 1, wide: u64::MAX - 1, half: 3 };
    ecs.put(a, first)?;
    ecs.put(b, Mixed { flag: 4, wide: 5, half: 6 })?;
    assert_eq!(ecs.row::<Mixed>(a), Some(first));

    let replaced = Mixed { flag: 7, wide: 8, half: u16::MAX };
    ecs.put(a, replaced)?;
    assert_eq!(ecs.row::<Mixed>(a), Some(replaced));
    assert_eq!(ecs.row::<Mixed>(b).map(|m| m.wide), Some(5));

    let view = ecs.table::<Mixed>();
    assert_eq!(view.len(), 2);
    assert_eq!(view.wide(a), Some(8));
    assert_eq!(view.half(b), Some(6));
    Ok(())
}

#[test]
fn whole_rows_may_hold_zero_sized_fields() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let [a] = ids::<1>(&mut ecs);
    ecs.put(a, Marked { slot: 9, marker: () })?;
    assert_eq!(ecs.row::<Marked>(a), Some(Marked { slot: 9, marker: () }));
    assert_eq!(ecs.table::<Marked>().row(a).map(|m| m.slot), Some(9));
    Ok(())
}
