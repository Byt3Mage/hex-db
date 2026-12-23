use std::error::Error;

use hex_db::{Database, GetError, Id, Query, QuerySet, Rel, With, Without, insert, schema};

schema! {

    pub component Pos: f32;
    pub component Vel: f32;
    pub component Mass: u32;
    pub component Frozen;

    pub relation Follows { targets: one }
}

#[test]
fn queries_look_each_other_up() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let leader = insert!(ecs, { Vel: 2.0, Mass: 10 })?;
    let a = insert!(ecs, { Pos: 0.0 })?;
    let b = insert!(ecs, { Pos: 1.0 })?;
    ecs.relate::<Follows>(a, leader)?;
    ecs.relate::<Follows>(b, a)?;

    let mut nodes = Query::<(&mut Pos, &Follows)>::new(&ecs);
    let mut vels = Query::<&Vel>::new(&ecs);
    let mut masses = Query::<&mut Mass>::new(&ecs);

    let (mut run, vels, mut masses) = (&mut nodes, &mut vels, &mut masses).run(&mut ecs)?;

    run.each(|(p, edge)| match vels.get(edge.target()) {
        Ok(v) => {
            *p += *v;
            if let Ok(m) = masses.get_mut(edge.target()) {
                *m += 1;
            }
        }
        Err(GetError::NoMatch) => *p -= 1.0,
        Err(e) => panic!("{e}"),
    });
    masses.each(|m| *m *= 2);

    assert_eq!(*ecs.get::<&Pos>(a)?, 2.0);
    assert_eq!(*ecs.get::<&Pos>(b)?, 0.0);
    assert_eq!(*ecs.get::<&Mass>(leader)?, 22);

    let mut total = 0.0;
    nodes.run(&mut ecs)?.each(|(p, _)| total += *p);
    assert_eq!(total, 2.0);

    Ok(())
}

#[test]
fn disjoint_filters_share_a_component() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let frozen = insert!(ecs, { Pos: 1.0, Frozen })?;
    let moving = insert!(ecs, { Pos: 1.0, Vel: 3.0 })?;

    let mut ice = Query::<&mut Pos, With<Frozen>>::new(&ecs);
    let mut flow = Query::<(Id, &mut Pos, &Vel), Without<Frozen>>::new(&ecs);

    let (mut ice, mut flow) = (&mut ice, &mut flow).run(&mut ecs)?;
    flow.each(|(id, p, v)| {
        *p += *v;
        assert!(matches!(ice.get_mut(id), Err(GetError::NoMatch)));
    });
    ice.each(|p| *p = 0.0);

    assert_eq!(*ecs.get::<&Pos>(frozen)?, 0.0);
    assert_eq!(*ecs.get::<&Pos>(moving)?, 4.0);

    Ok(())
}

#[test]
fn relations_combine_with_queries() -> Result<(), Box<dyn Error>> {
    let mut ecs = Database::new();
    let a = insert!(ecs, { Pos: 5.0 })?;
    let b = insert!(ecs, { Pos: 0.0 })?;
    ecs.relate::<Follows>(b, a)?;

    let mut followers = Query::<(Id, Rel<&Follows>)>::new(&ecs);
    let mut pos = Query::<&mut Pos>::new(&ecs);

    let (followers, mut pos) = (&mut followers, &mut pos).run(&mut ecs)?;
    let mut moves = Vec::new();
    followers.iter().for_each(|(id, r)| {
        for &s in r.sources(id) {
            moves.push((s, id));
        }
    });
    for (s, t) in moves {
        let target = *pos.get_mut(t).unwrap();
        *pos.get_mut(s).unwrap() = target;
    }

    assert_eq!(*ecs.get::<&Pos>(b)?, 5.0);

    Ok(())
}
