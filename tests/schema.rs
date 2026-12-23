use std::error::Error;

use hex_db::{Component, Database, Tag, insert, schema};

schema! {

    pub component Health: f32;
    pub component Velocity: glam::Vec3;
    pub component Player;
}

#[test]
fn data_is_laid_out_as_its_type() {
    assert_eq!(Health::KEY.def().layout(), std::alloc::Layout::new::<f32>());
    assert_eq!(Velocity::KEY.def().layout(), std::alloc::Layout::new::<glam::Vec3>());
}

#[test]
fn tags_are_their_own_value() {
    let value: <Player as Component>::Data = <Player as Tag>::VALUE;
    assert_eq!(value, Player);
    assert_eq!(Player::KEY.def().layout().size(), 0);
}

#[test]
fn foreign_data_is_stored_directly() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();

    let a = insert!(db, {
        Health: 10.0,
        Velocity: glam::Vec3::new(1.0, 2.0, 3.0),
        Player,
    })?;

    assert_eq!(*db.get::<&Velocity>(a)?, glam::Vec3::new(1.0, 2.0, 3.0));

    db.get_mut::<&mut Velocity>(a)?.y += 1.0;
    assert_eq!(db.get::<&Velocity>(a)?.y, 3.0);

    Ok(())
}

mod nested {
    pub mod deeper {
        hex_db::schema! {

            pub component Armor: u32;
        }
    }
}

#[test]
fn paths_are_rust_paths() {
    assert_eq!(Health::KEY.path(), "schema::Health");
    assert_eq!(Player::KEY.path(), "schema::Player");
}

#[test]
fn paths_follow_the_declaring_module() {
    assert_eq!(nested::deeper::Armor::KEY.path(), "schema::nested::deeper::Armor");
}

mod attributed {
    hex_db::schema! {

        /// A component with its own attributes.
        #[derive(PartialOrd)]
        pub component Ward: u32;
    }
}

#[test]
fn other_attributes_pass_through() {
    assert!(attributed::Ward <= attributed::Ward);
}
