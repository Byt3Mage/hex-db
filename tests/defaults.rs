use std::error::Error;

use hex_db::{Database, blueprint, schema};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stamp {
    kind: u8,
    count: u32,
}

impl Default for Stamp {
    fn default() -> Self {
        Self { kind: 7, count: 9 }
    }
}

schema! {

    #[default]
    pub component Health: f32;

    #[default]
    pub component Marked: Stamp;

    pub component Hidden;

    #[default]
    #[derive(Default)]
    pub table Ledger { amount: u32, rate: f32 }

    #[default]
    pub table Shelf { slot: u16 }

    pub table Audited;
}

impl Default for Shelf {
    fn default() -> Self {
        Self { slot: 3 }
    }
}

blueprint! {
    mod stock;
    use super::*;

    item { Health, Marked, Hidden, Ledger, Shelf, Audited }
}

#[test]
fn records_naming_items_without_values_take_their_defaults() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let r = stock::insert(&mut db)?;

    assert_eq!(*db.get::<&Health>(r.item)?, 0.0);
    assert_eq!(*db.get::<&Marked>(r.item)?, Stamp { kind: 7, count: 9 });
    assert!(db.has::<Hidden>(r.item)?);

    let ledger = db.row::<Ledger>(r.item).unwrap();
    assert_eq!((ledger.amount, ledger.rate), (0, 0.0));
    assert_eq!(db.row::<Shelf>(r.item).unwrap().slot, 3);
    assert!(db.row::<Audited>(r.item).is_some());
    Ok(())
}
