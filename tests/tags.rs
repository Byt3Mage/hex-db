use std::error::Error;

use hex_db::{Database, Query, With, Without, insert, remove, schema};

schema! {

    pub component Health: f32;
    pub component Position: (u32, u32);
    pub component Player;
    pub component Frozen;
}

#[test]
fn tags_have_no_column() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();

    let a = insert!(ecs, { Player, Health: 10.0, Frozen, Position: (1, 2) })?;
    let b = insert!(ecs, { Health: 20.0, Position: (3, 4) })?;
    let c = insert!(ecs, { Player })?;

    assert!(ecs.has::<Player>(a)? && ecs.has::<Frozen>(a)?);
    assert!(!ecs.has::<Player>(b)?);
    assert!(ecs.has::<Player>(c)?);
    assert_eq!(*ecs.get::<&Health>(a)?, 10.0);
    assert_eq!(*ecs.get::<&Position>(a)?, (1, 2));

    insert!(ecs, b, { Player })?;
    insert!(ecs, c, { Health: 5.0 })?;
    assert!(ecs.has::<Player>(b)?);
    assert_eq!(*ecs.get::<&Health>(b)?, 20.0);
    assert_eq!(*ecs.get::<&Position>(b)?, (3, 4));
    assert_eq!(*ecs.get::<&Health>(c)?, 5.0);

    remove!(ecs, a, { Frozen, Health })?;
    assert!(!ecs.has::<Frozen>(a)? && !ecs.has::<Health>(a)?);
    assert!(ecs.has::<Player>(a)?);
    assert_eq!(*ecs.get::<&Position>(a)?, (1, 2));

    remove!(ecs, b, { Player })?;
    assert!(!ecs.has::<Player>(b)?);
    assert_eq!(*ecs.get::<&Health>(b)?, 20.0);

    let mut sum = 0.0;
    let mut q = Query::<&Health, With<Player>>::new(&ecs);
    q.run(&mut ecs)?.each(|h| sum += *h);
    assert_eq!(sum, 5.0);

    let mut n = 0;
    let mut q = Query::<&Position, Without<Player>>::new(&ecs);
    q.run(&mut ecs)?.each(|_| n += 1);
    assert_eq!(n, 1);

    Ok(())
}

#[test]
fn tag_sets_filter_together() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();

    let _ = insert!(ecs, { Player, Frozen, Health: 1.0 })?;
    let _ = insert!(ecs, { Player, Health: 2.0 })?;
    let _ = insert!(ecs, { Frozen, Health: 4.0 })?;

    let mut sum = 0.0;
    let mut q = Query::<&Health, With<(Player, Frozen)>>::new(&ecs);
    q.run(&mut ecs)?.each(|h| sum += *h);
    assert_eq!(sum, 1.0);

    let mut sum = 0.0;
    let mut q = Query::<&Health, Without<(Player, Frozen)>>::new(&ecs);
    q.run(&mut ecs)?.each(|h| sum += *h);
    assert_eq!(sum, 0.0);

    Ok(())
}
