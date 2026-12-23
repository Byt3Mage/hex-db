use std::error::Error;

use hex_db::{Component, Database, insert, schema};

schema! {

    /// An RGBA color.
    #[derive(Debug, PartialEq)]
    pub component Color {
        /// Red.
        r: u8,
        g: u8,
        b: u8,
        a: u8,
    }

    #[default]
    #[derive(Debug, Default, PartialEq)]
    pub component Motion { velocity: glam::Vec2, spin: f32 }

    pub component Tint: Color;
    pub component Hidden;
    pub component Health: f32;

    pub table Swatch { color: Color, weight: f32 }
    pub relation Paints { targets: one, payload: Color }
}

const RED: Color = Color { r: 255, g: 0, b: 0, a: 255 };

#[test]
fn fields_insert_without_their_type_repeated() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let a = insert!(db, { Color { r: 255, g: 0, b: 0, a: 255 } })?;
    assert_eq!(*db.get::<&Color>(a)?, RED);

    let b = insert!(db, { Hidden, Color { r: 1, g: 2, b: 3, a: 4 }, Health: 5.0 })?;
    assert_eq!(*db.get::<&Color>(b)?, Color { r: 1, g: 2, b: 3, a: 4 });
    assert!(db.has::<Hidden>(b)?);
    assert_eq!(*db.get::<&Health>(b)?, 5.0);

    insert!(db, b, { Color { r: 9, g: 9, b: 9, a: 9 }, Health: 6.0, })?;
    assert_eq!(db.get::<&Color>(b)?.r, 9);
    assert_eq!(*db.get::<&Health>(b)?, 6.0);

    let c = insert!(db, { Color: RED })?;
    assert_eq!(*db.get::<&Color>(c)?, RED);
    Ok(())
}

#[test]
fn commands_insert_fields() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let a = insert!(db, { Hidden })?;
    let mut cmds = db.commands();
    insert!(cmds, a, { Color { r: 4, g: 3, b: 2, a: 1 } });
    let b = insert!(cmds, { Color { r: 1, g: 1, b: 1, a: 1 }, Hidden })?;
    assert_eq!(db.flush_commands(), 0);
    assert_eq!(*db.get::<&Color>(a)?, Color { r: 4, g: 3, b: 2, a: 1 });
    assert_eq!(db.get::<&Color>(b)?.a, 1);
    Ok(())
}

#[test]
fn the_struct_is_its_own_data() {
    fn data_is<C: Component<Data = C>>() {}
    data_is::<Color>();
    data_is::<Motion>();
    assert_eq!(Color::KEY.def().layout(), std::alloc::Layout::new::<Color>());
}

#[test]
fn fields_hold_their_types() {
    let motion = Motion { velocity: glam::Vec2::new(1.0, 2.0), spin: 0.5 };
    assert_eq!(motion.velocity.y, 2.0);
    assert_eq!(motion.spin, 0.5);
}

#[test]
fn the_struct_is_a_data_type_for_other_items() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let a = insert!(db, { Tint: RED })?;
    assert_eq!(*db.get::<&Tint>(a)?, RED);

    db.put::<Swatch>(a, Swatch { color: RED, weight: 2.0 })?;
    assert_eq!(db.row::<Swatch>(a).map(|s| s.color), Some(RED));

    let b = insert!(db, { Hidden })?;
    db.relate_with::<Paints>(a, b, RED)?;
    assert_eq!(db.relation::<Paints>().payload(a, b), Some(&RED));
    Ok(())
}
