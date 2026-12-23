use std::error::Error;

use hex_db::{ComponentTuple, Database, SetDef, insert, remove, schema};

mod parts {
    hex_db::schema! {
        pub component Hp: f32;
        pub component Mana: u32;
    }
}

mod sets {
    use super::parts::{Hp, Mana};

    hex_db::schema! {
        /// A record that fights.
        pub set Fighter = (Hp, Mana, super::Armed,);
        pub(crate) set Caster = (crate::parts::Mana, super::Level);
    }
}

schema! {
    pub set Unit = (parts::Hp, Level);
    pub component Armed;
    pub component Level: u8;
}

use parts::{Hp, Mana};
use sets::{Caster, Fighter};

#[test]
fn sets_insert_write_and_remove() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();

    let a = db.insert::<Fighter>((10.0, 3, Armed))?;
    assert_eq!(*db.get::<&Hp>(a)?, 10.0);
    assert_eq!(*db.get::<&Mana>(a)?, 3);
    assert!(db.has::<Armed>(a)?);

    db.write::<Caster>(a, (7, 2))?;
    assert_eq!(*db.get::<&Mana>(a)?, 7);
    assert_eq!(*db.get::<&Level>(a)?, 2);

    db.remove::<Fighter>(a)?;
    assert!(!db.has::<Hp>(a)?);
    assert!(!db.has::<Mana>(a)?);
    assert!(!db.has::<Armed>(a)?);
    assert_eq!(*db.get::<&Level>(a)?, 2);

    Ok(())
}

#[test]
fn sets_place_reserved_records() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();

    let mut reserved = db.reserve::<2>()?;
    let [a, b] = *reserved.ids();
    reserved.insert::<Unit>(0, (5.0, 1));
    reserved.insert::<Fighter>(1, (6.0, 2, Armed));
    reserved.finish();

    assert_eq!(*db.get::<&Hp>(a)?, 5.0);
    assert_eq!(*db.get::<&Level>(a)?, 1);
    assert_eq!(*db.get::<&Mana>(b)?, 2);

    Ok(())
}

#[test]
fn sets_record_commands() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let a = db.insert::<Unit>((1.0, 1))?;

    let mut commands = db.commands();
    let b = commands.insert::<Fighter>((2.0, 4, Armed))?;
    commands.write::<Caster>(a, (9, 3));
    commands.remove::<Unit>(b);
    db.flush_commands();

    assert_eq!(*db.get::<&Mana>(a)?, 9);
    assert_eq!(*db.get::<&Level>(a)?, 3);
    assert!(!db.has::<Hp>(b)?);
    assert_eq!(*db.get::<&Mana>(b)?, 4);

    Ok(())
}

#[test]
fn sets_list_their_components_in_written_order() {
    fn paths<S: SetDef>() -> Vec<&'static str> {
        <S::Components as ComponentTuple>::KEYS.iter().map(|k| k.path()).collect()
    }
    assert_eq!(paths::<Unit>(), ["sets::parts::Hp", "sets::Level"]);
    assert_eq!(paths::<Fighter>(), ["sets::parts::Hp", "sets::parts::Mana", "sets::Armed"]);
    assert_eq!(paths::<Caster>(), ["sets::parts::Mana", "sets::Level"]);
}

#[test]
fn sets_are_unit_structs_with_derives() {
    let set = Fighter;
    assert_eq!(set, <Fighter as Default>::default());
    assert_eq!(format!("{set:?}"), "Fighter");
    let copy = set;
    let _ = (set, copy, Caster, Unit);
}

#[test]
fn call_site_sets_still_work() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();

    let a = insert!(db, { Hp: 1.0, Mana: 2, Armed })?;
    assert_eq!(*db.get::<&Mana>(a)?, 2);

    remove!(db, a, { Hp, Armed })?;
    assert!(!db.has::<Hp>(a)?);
    assert!(!db.has::<Armed>(a)?);
    assert!(db.has::<Mana>(a)?);

    Ok(())
}
