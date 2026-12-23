use std::error::Error;

use hex_db::{Commands, Database, Id, Query, QuerySet, With, Without, insert, remove, schema};

schema! {

    pub component Mana: u32;
    pub component Hp: f32;
    pub component Player;
    pub component Order: u32;

    #[derive(Debug, PartialEq)]
    pub table Link { to: Id }
}

#[test]
fn commands_apply_in_order() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let a = insert!(ecs, { Mana: 1 })?;
    let mut cmds = ecs.commands();
    insert!(cmds, a, { Mana: 2, Player });
    insert!(cmds, a, { Mana: 3 });
    remove!(cmds, a, { Player });
    let b = insert!(cmds, { Hp: 1.5 })?;
    cmds.put(b, Link { to: a });

    assert_eq!(ecs.flush_commands(), 0);
    assert_eq!(ecs.flush_commands(), 0);

    assert_eq!(*ecs.get::<&Mana>(a)?, 3);
    assert!(!ecs.has::<Player>(a)?);
    assert_eq!(*ecs.get::<&Hp>(b)?, 1.5);
    assert_eq!(ecs.row::<Link>(b), Some(Link { to: a }));

    Ok(())
}

#[test]
fn reserved_ids_are_live_only_after_a_flush() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let mut cmds = ecs.commands();
    let a = cmds.insert_empty()?;
    let b = cmds.insert::<Mana>(7)?;
    assert_ne!(a, b);
    assert!(!ecs.is_alive(a) && !ecs.is_alive(b));

    ecs.flush_commands();
    assert!(ecs.is_alive(a) && ecs.is_alive(b));
    assert!(!ecs.has::<Mana>(a)?);
    assert_eq!(*ecs.get::<&Mana>(b)?, 7);
    assert_eq!(ecs.live_count(), 2);

    Ok(())
}

#[test]
fn reserved_ids_reuse_freed_indices() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let a = ecs.insert_empty()?;
    ecs.delete(a)?;

    let b = ecs.commands().insert::<Mana>(1)?;
    assert_eq!(b.index, a.index);
    assert_ne!(b, a);

    ecs.flush_commands();
    assert!(ecs.is_alive(b) && !ecs.is_alive(a));
    assert_eq!(*ecs.get::<&Mana>(b)?, 1);

    Ok(())
}

#[test]
fn direct_creation_settles_reserved_ids() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let a = ecs.insert_empty()?;
    ecs.delete(a)?;

    let mut cmds = ecs.commands();
    let r0 = cmds.insert::<Mana>(5)?;
    let r1 = cmds.insert_empty()?;

    let direct = insert!(ecs, { Hp: 2.0 })?;
    assert!(ecs.is_alive(r0) && ecs.is_alive(r1));
    assert!(![r0, r1].contains(&direct));
    assert!(!ecs.has::<Mana>(r0)?);

    ecs.flush_commands();
    assert_eq!(*ecs.get::<&Mana>(r0)?, 5);
    assert_eq!(*ecs.get::<&Hp>(direct)?, 2.0);
    assert_eq!(ecs.live_count(), 3);

    Ok(())
}

#[test]
fn commands_on_dead_ids_do_nothing_and_are_counted() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let a = insert!(ecs, { Mana: 1 })?;
    let b = insert!(ecs, { Mana: 2 })?;
    let mut cmds = ecs.commands();
    cmds.delete(a);
    insert!(cmds, a, { Mana: 9 });
    cmds.put(a, Link { to: b });
    cmds.evict::<Link>(a);
    cmds.delete(a);
    insert!(cmds, b, { Mana: 3 });

    assert_eq!(ecs.flush_commands(), 4);
    assert!(!ecs.is_alive(a));
    assert_eq!(*ecs.get::<&Mana>(b)?, 3);

    Ok(())
}

#[test]
fn deleted_and_evicted_through_commands() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let a = insert!(ecs, { Mana: 1 })?;
    let b = insert!(ecs, { Mana: 2 })?;
    ecs.put(a, Link { to: b })?;
    ecs.put(b, Link { to: a })?;

    let mut cmds = ecs.commands();
    cmds.evict::<Link>(a);
    cmds.delete(b);

    assert_eq!(ecs.flush_commands(), 0);
    assert_eq!(ecs.row::<Link>(a), None);
    assert!(!ecs.is_alive(b));
    assert_eq!(ecs.table::<Link>().len(), 0);

    Ok(())
}

/// Each row writes the next value of a shared counter into its own `Order`,
/// so the order the commands apply in is the order they were recorded in.
#[test]
fn runs_record_in_row_order() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let ids = ecs.insert_n::<5, Mana>(|i, _| i as u32)?;

    let mut q = Query::<(Id, &Mana, Commands)>::new(&ecs);
    let mut seen = vec![];
    q.run(&mut ecs)?.each(|(id, mana, mut cmd)| {
        seen.push(id);
        cmd.write::<Order>(id, *mana * 10);
    });
    let b = ecs.commands().insert::<Order>(99)?;
    assert!(!ecs.has::<Order>(ids[0])?);

    assert_eq!(ecs.flush_commands(), 0);
    assert_eq!(seen, ids);
    for (i, id) in ids.iter().enumerate() {
        assert_eq!(*ecs.get::<&Order>(*id)?, (i as u32) * 10);
    }
    assert_eq!(*ecs.get::<&Order>(b)?, 99);

    Ok(())
}

#[test]
fn recorders_coexist_in_one_run() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let [a, b, c] = ecs.insert_n::<3, Mana>(|i, _| i as u32)?;

    let mut q = Query::<(Id, Commands)>::new(&ecs);
    let mut run = q.run(&mut ecs)?;
    let mut items: Vec<_> = run.iter_mut().collect();
    items.reverse();
    for (id, cmd) in &mut items {
        cmd.write::<Hp>(*id, 1.0);
    }
    let (_, cmd) = &mut items[0];
    cmd.delete(a);
    drop(items);
    run.get_mut(b)?.1.write::<Player>(b, Player);

    assert_eq!(ecs.flush_commands(), 0);
    assert!(!ecs.is_alive(a));
    assert_eq!(*ecs.get::<&Hp>(b)?, 1.0);
    assert!(ecs.has::<Player>(b)?);
    assert_eq!(*ecs.get::<&Hp>(c)?, 1.0);

    Ok(())
}

#[test]
fn queries_run_together_record_in_one_order() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let a = insert!(ecs, { Mana: 1, Player })?;
    let b = insert!(ecs, { Mana: 2 })?;

    let mut players = Query::<(Id, Commands), With<Player>>::new(&ecs);
    let mut others = Query::<(Id, &Mana, Commands), Without<Player>>::new(&ecs);
    let (mut players, mut others) = (&mut players, &mut others).run(&mut ecs)?;
    players.each(|(id, mut cmd)| cmd.write::<Order>(id, 1));
    others.each(|(id, mana, mut cmd)| cmd.write::<Order>(id, *mana));
    players.each(|(id, mut cmd)| cmd.write::<Order>(id, 3));

    assert_eq!(ecs.flush_commands(), 0);
    assert_eq!(*ecs.get::<&Order>(a)?, 3);
    assert_eq!(*ecs.get::<&Order>(b)?, 2);

    Ok(())
}

#[test]
fn query_records_commands_through_the_macro() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let a = insert!(ecs, { Mana: 4 })?;

    let mut q = <hex_db::query! { select id, Mana, commands }>::new(&ecs);
    q.run(&mut ecs)?.each(|(id, mana, mut cmd)| {
        cmd.write::<Hp>(id, *mana as f32);
    });

    assert_eq!(ecs.flush_commands(), 0);
    assert_eq!(*ecs.get::<&Hp>(a)?, 4.0);

    Ok(())
}
