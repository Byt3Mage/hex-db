use hex_db::{Database, Id, IdsExhausted, schema};

schema! {

    pub component Hp: f32;
    pub component Target: Option<Id>;
    pub component Marked;

    pub relation Follows { targets: one }
    pub set Unit = (Hp, Target);
    pub set Prop = (Hp, Marked);
}

#[test]
fn records_refer_to_each_other() -> Result<(), IdsExhausted> {
    let mut db = Database::new();
    let mut r = db.reserve::<2>()?;
    let [a, b] = *r.ids();
    assert!(a != b);
    r.insert::<Unit>(0, (1.0, Some(b)));
    r.insert::<Unit>(1, (2.0, Some(a)));
    r.finish();

    assert_eq!(db.get::<&Target>(a).copied().unwrap(), Some(b));
    assert_eq!(db.get::<&Target>(b).copied().unwrap(), Some(a));
    assert_eq!(*db.get::<&Hp>(b).unwrap(), 2.0);
    assert_eq!(db.live_count(), 2);
    db.relate::<Follows>(a, b).unwrap();
    Ok(())
}

#[test]
fn records_with_the_same_components_are_created_together() -> Result<(), IdsExhausted> {
    let mut db = Database::new();
    let mut r = db.reserve::<3>()?;
    let ids = *r.ids();
    r.insert_many::<Prop, 2>([2, 0], [(3.0, Marked), (1.0, Marked)]);
    r.insert::<Unit>(1, (2.0, None));
    drop(r);

    assert_eq!(*db.get::<&Hp>(ids[0]).unwrap(), 1.0);
    assert_eq!(*db.get::<&Hp>(ids[2]).unwrap(), 3.0);
    assert!(db.has::<Marked>(ids[2]).unwrap());
    assert!(!db.has::<Marked>(ids[1]).unwrap());
    Ok(())
}

#[test]
fn unfilled_slots_become_empty_records() -> Result<(), IdsExhausted> {
    let mut db = Database::new();
    let mut r = db.reserve::<3>()?;
    let ids = *r.ids();
    r.insert::<Hp>(1, 5.0);
    r.finish();

    assert!(ids.iter().all(|&id| db.is_alive(id)));
    assert!(!db.has::<Hp>(ids[0]).unwrap());
    assert!(db.has::<Hp>(ids[1]).unwrap());
    db.write::<Hp>(ids[2], 7.0).unwrap();
    assert_eq!(*db.get::<&Hp>(ids[2]).unwrap(), 7.0);
    Ok(())
}

#[test]
fn ids_reserved_by_command_buffers_stay_distinct() -> Result<(), IdsExhausted> {
    let mut db = Database::new();
    let old = db.insert_empty()?;
    db.delete(old).unwrap();

    let pending = db.commands().insert_empty()?;
    let mut r = db.reserve::<2>()?;
    let ids = *r.ids();
    r.insert::<Hp>(0, 1.0);
    r.insert::<Hp>(1, 2.0);
    r.finish();

    assert!(db.is_alive(pending));
    assert!(!ids.contains(&pending));
    assert!(ids.iter().all(|&id| db.is_alive(id)));
    assert_eq!(db.live_count(), 3);
    db.flush_commands();
    assert_eq!(db.live_count(), 3);
    Ok(())
}

#[test]
fn reserved_ids_are_reused_after_deletion() -> Result<(), IdsExhausted> {
    let mut db = Database::new();
    let mut r = db.reserve::<1>()?;
    let [a] = *r.ids();
    r.insert::<Hp>(0, 1.0);
    r.finish();
    db.delete(a).unwrap();

    let r = db.reserve::<1>()?;
    let [b] = *r.ids();
    assert_eq!(b.index, a.index);
    assert_ne!(b, a);
    drop(r);
    assert!(db.is_alive(b) && !db.is_alive(a));
    Ok(())
}

#[test]
#[should_panic(expected = "slot 0 is already filled")]
fn filling_a_slot_twice_panics() {
    let mut db = Database::new();
    let mut r = db.reserve::<1>().unwrap();
    r.insert::<Hp>(0, 1.0);
    r.insert::<Hp>(0, 2.0);
}

#[test]
#[should_panic(expected = "slot 1 is already filled")]
fn repeated_slots_panic_before_any_record_is_created() {
    let mut db = Database::new();
    let mut r = db.reserve::<2>().unwrap();
    r.insert_many::<Hp, 2>([1, 1], [1.0, 2.0]);
}
