use std::error::Error;

use hex_db::{Database, Id, Query, SliceData, Tick, insert, remove, schema};

schema! {

    pub component Player;
    pub component Mana: u32;
    pub component Hp: f32;
    pub component Level: u8;
    pub set Stats = (Hp, Mana, Level);
}

fn archetypes_with<D: SliceData>(ecs: &mut Database) -> Result<usize, Box<dyn Error>> {
    let mut n = 0;
    Query::<D>::new(ecs).run(ecs)?.each_archetype(Tick::ZERO, |_| n += 1);
    Ok(n)
}

#[test]
fn single_component_with_value() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();

    let a = insert!(ecs, { Mana: 4 + 1 })?;
    let b = insert!(ecs, { Mana: 9, })?;
    let c = ecs.insert::<Mana>(11)?;

    assert_eq!(*ecs.get::<&Mana>(a)?, 5);
    assert_eq!(*ecs.get::<&Mana>(b)?, 9);
    assert_eq!(*ecs.get::<&Mana>(c)?, 11);
    assert_eq!(archetypes_with::<&Mana>(&mut ecs)?, 1);

    Ok(())
}

#[test]
fn single_tag() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();

    let a = insert!(ecs, { Player })?;

    assert!(ecs.has::<Player>(a)?);
    assert!(!ecs.has::<Mana>(a)?);

    Ok(())
}

#[test]
fn values_and_tags_mix() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();

    let a = insert!(ecs, { Player, Mana: 2, Hp: 3.0, Level: 4 })?;

    assert!(ecs.has::<Player>(a)?);
    assert_eq!(*ecs.get::<&Mana>(a)?, 2);
    assert_eq!(*ecs.get::<&Hp>(a)?, 3.0);
    assert_eq!(*ecs.get::<&Level>(a)?, 4);

    Ok(())
}

#[test]
fn field_order_does_not_matter() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();

    let a = insert!(ecs, { Hp: 1.5, Mana: 2 })?;
    let b = insert!(ecs, { Mana: 3, Hp: 4.5 })?;

    assert_eq!(*ecs.get::<&Hp>(a)?, 1.5);
    assert_eq!(*ecs.get::<&Mana>(a)?, 2);
    assert_eq!(*ecs.get::<&Hp>(b)?, 4.5);
    assert_eq!(*ecs.get::<&Mana>(b)?, 3);
    assert_eq!(archetypes_with::<&Hp>(&mut ecs)?, 1);

    Ok(())
}

#[test]
fn writes_overwrite_and_add() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();

    let a = insert!(ecs, { Mana: 7, Hp: 2.0 })?;
    insert!(ecs, a, { Mana: 1, Player })?;

    assert_eq!(*ecs.get::<&Mana>(a)?, 1);
    assert_eq!(*ecs.get::<&Hp>(a)?, 2.0);
    assert!(ecs.has::<Player>(a)?);

    insert!(ecs, a, { Hp: 6.0 })?;
    assert_eq!(*ecs.get::<&Hp>(a)?, 6.0);
    assert_eq!(*ecs.get::<&Mana>(a)?, 1);

    Ok(())
}

#[test]
fn values_from_locals_and_blocks() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let base = 10;

    let a = insert!(ecs, {
        Mana: base * 2,
        Hp: {
            let half = 0.75;
            half * 2.0
        },
        Player,
    })?;

    assert_eq!(*ecs.get::<&Mana>(a)?, 20);
    assert_eq!(*ecs.get::<&Hp>(a)?, 1.5);
    assert!(ecs.has::<Player>(a)?);

    Ok(())
}

#[test]
fn named_sets_insert_write_and_remove() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();

    let a = ecs.insert::<Stats>((1.0, 2, 3))?;
    let b = insert!(ecs, { Player })?;
    ecs.write::<Stats>(b, (4.0, 5, 6))?;

    assert_eq!((*ecs.get::<&Hp>(a)?, *ecs.get::<&Mana>(a)?, *ecs.get::<&Level>(a)?), (1.0, 2, 3));
    assert_eq!((*ecs.get::<&Hp>(b)?, *ecs.get::<&Mana>(b)?, *ecs.get::<&Level>(b)?), (4.0, 5, 6));
    assert!(ecs.has::<Player>(b)?);

    ecs.remove::<Stats>(b)?;
    assert!(!ecs.has::<Hp>(b)? && !ecs.has::<Mana>(b)? && !ecs.has::<Level>(b)?);
    assert!(ecs.has::<Player>(b)?);

    Ok(())
}

#[test]
fn removing_absent_components_does_nothing() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();

    let a = insert!(ecs, { Mana: 3 })?;
    remove!(ecs, a, { Hp })?;
    remove!(ecs, a, { Hp, Player })?;

    assert_eq!(*ecs.get::<&Mana>(a)?, 3);
    assert!(!ecs.has::<Hp>(a)?);

    Ok(())
}

#[test]
fn removing_everything_keeps_the_row() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();

    let a = insert!(ecs, { Mana: 3, Player })?;
    remove!(ecs, a, { Mana, Player })?;

    let mut ids = Vec::new();
    Query::<Id>::new(&ecs).run(&mut ecs)?.each(|id| ids.push(id));
    assert_eq!(ids, [a]);

    insert!(ecs, a, { Hp: 1.0 })?;
    assert_eq!(*ecs.get::<&Hp>(a)?, 1.0);

    Ok(())
}

#[test]
fn empty_ids_take_writes() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();

    let a = ecs.insert_empty()?;
    let b = ecs.insert_empty()?;
    ecs.write::<Stats>(a, (1.0, 2, 3))?;
    ecs.write::<Stats>(b, (4.0, 5, 6))?;

    assert_eq!(*ecs.get::<&Mana>(a)?, 2);
    assert_eq!(*ecs.get::<&Mana>(b)?, 5);
    assert_eq!(archetypes_with::<&Mana>(&mut ecs)?, 1);

    Ok(())
}

#[test]
fn insert_many_fills_every_slot() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let mut ids = [Id::new(0, std::num::NonZeroU32::MIN); 5];

    ecs.insert_many::<Stats>(&mut ids, |i, _| (i as f32, i as u32, 0))?;

    for (i, &id) in ids.iter().enumerate() {
        assert_eq!(*ecs.get::<&Mana>(id)?, i as u32);
        assert_eq!(*ecs.get::<&Hp>(id)?, i as f32);
    }
    assert_eq!(ecs.live_count(), 5);

    let mut tags = [ids[0]; 3];
    ecs.insert_many::<Player>(&mut tags, |_, _| Player)?;
    assert!(tags.iter().all(|&id| ecs.has::<Player>(id).unwrap()));

    Ok(())
}

#[test]
fn writes_to_dead_ids_fail() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();

    let a = insert!(ecs, { Mana: 3 })?;
    ecs.delete(a)?;

    assert!(insert!(ecs, a, { Mana: 4 }).is_err());
    assert!(remove!(ecs, a, { Mana }).is_err());
    assert!(ecs.write::<Stats>(a, (1.0, 2, 3)).is_err());
    assert!(ecs.delete(a).is_err());

    Ok(())
}

#[test]
fn deleting_keeps_other_rows_intact() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();

    let a = insert!(ecs, { Mana: 1, Hp: 1.0 })?;
    let b = insert!(ecs, { Mana: 2, Hp: 2.0 })?;
    let c = insert!(ecs, { Mana: 3, Hp: 3.0 })?;
    ecs.delete(a)?;

    assert!(!ecs.is_alive(a));
    assert_eq!(*ecs.get::<&Mana>(b)?, 2);
    assert_eq!(*ecs.get::<&Mana>(c)?, 3);
    assert_eq!(*ecs.get::<&Hp>(c)?, 3.0);

    let d = insert!(ecs, { Mana: 4, Hp: 4.0 })?;
    assert_ne!(d, a);
    assert_eq!(*ecs.get::<&Mana>(d)?, 4);

    Ok(())
}

#[test]
fn a_panic_while_inserting_many_leaves_only_written_records() {
    let mut ecs = Database::new();
    let mut ids = [Id::from_bits(1 << 32).unwrap(); 3];

    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        ecs.insert_many::<Mana>(&mut ids, |i, _| match i {
            2 => panic!("the third value fails"),
            _ => i as u32 + 10,
        })
    }));
    assert!(result.is_err());

    assert_eq!(ecs.live_count(), 2);
    let mut values = vec![];
    Query::<&Mana>::new(&ecs).view(&ecs).unwrap().iter().for_each(|m| values.push(*m));
    assert_eq!(values, [10, 11]);
}
