use std::error::Error;

use hex_db::{Cascade, Database, Id, Query, Rel, Row, Table, TableQuery, Up, With, Without, query, schema};

schema! {
    pub component Local: f32;
    pub component World: f32;
    pub component Alive;
    pub component Static;
    pub relation ChildOf { hierarchy }
    pub relation Likes { targets: many }

    pub table Stats { hp: u32 }
    pub table Loot { gold: u32 }
    pub set Node = (Local, World, Alive);
}

mod nested {
    pub use super::World as Placed;
}

/// Fails to compile unless `A` and `B` are the same type.
fn same<A, B>()
where
    A: Is<B>,
{
}

trait Is<T> {}
impl<T> Is<T> for T {}

#[test]
fn clauses_become_the_types_they_describe() {
    same::<query! { select Local }, Query<&Local>>();
    same::<query! { select mut World }, Query<&mut World>>();
    same::<query! { select ?Local, ?mut World }, Query<(Option<&Local>, Option<&mut World>)>>();
    same::<query! { select id, Local }, Query<(Id, &Local)>>();
    same::<
        query! { select World(up ChildOf), ?nested::Placed(up ChildOf) },
        Query<(Up<ChildOf, &World>, Option<Up<ChildOf, &World>>)>,
    >();
    same::<query! { select Local join Stats, ?mut Loot }, Query<(&Local, Row<&Stats>, Option<Row<&mut Loot>>)>>();
    same::<query! { join Likes(up ChildOf) }, Query<Up<ChildOf, Row<&Likes>>>>();
    same::<query! { select Local using Table<Stats>, mut Rel<Likes> }, Query<(&Local, Table<&Stats>, Rel<&mut Likes>)>>(
    );
    same::<query! { select Local filter Alive }, Query<&Local, With<Alive>>>();
    same::<query! { select Local filter Alive, !Static }, Query<&Local, (With<Alive>, Without<Static>)>>();
    same::<
        query! {
            select  Local, mut World, ?World(up ChildOf)
            filter  Alive, !Static
            cascade ChildOf
        },
        Query<(&Local, &mut World, Option<Up<ChildOf, &World>>), (With<Alive>, Without<Static>, Cascade<ChildOf>)>,
    >();
    same::<query! { cascade ChildOf select World }, Query<&World, Cascade<ChildOf>>>();
}

#[test]
fn data_terms_are_optional() {
    same::<query! {}, Query<(), ()>>();
    same::<query! { filter Alive, !Static }, Query<(), (With<Alive>, Without<Static>)>>();
    same::<query! { using Table<Stats> }, Query<Table<&Stats>>>();
}

#[test]
fn from_drives_a_table_query() {
    same::<query! { from Stats }, TableQuery<&Stats, (), ()>>();
    same::<query! { from mut Stats select Local }, TableQuery<&mut Stats, &Local, ()>>();
    same::<
        query! { from Likes select id join Stats filter !Static },
        TableQuery<&Likes, (Id, Row<&Stats>), Without<Static>>,
    >();
}

#[test]
fn trailing_commas_and_raw_names() {
    same::<query! { select Local, World, filter Alive, }, Query<(&Local, &World), With<Alive>>>();
}

struct Propagate {
    pass: query! {
        select  Local, mut World, ?World(up ChildOf)
        filter  Alive
        cascade ChildOf
    },
}

#[test]
fn macro_queries_run() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let root = db.insert::<Node>((1.0, 0.0, Alive))?;
    let child = db.insert::<Node>((2.0, 0.0, Alive))?;
    db.relate::<ChildOf>(child, root)?;

    let mut system = Propagate { pass: Query::new(&db) };
    system.pass.run(&mut db)?.each(|(local, world, parent)| {
        *world = parent.map_or(*local, |p| *p + *local);
    });
    assert_eq!(*db.get::<&World>(child)?, 3.0);

    let mut count = <query! { filter Alive }>::new(&db);
    assert_eq!(count.view(&db)?.iter().count(), 2);
    Ok(())
}
