use std::error::Error;

use glam::{Affine3A, DQuat, IVec3, Quat, Vec3, Vec3A};
use hex_db::{Cascade, Database, Query, Up, blueprint, insert, schema};

schema! {
    pub component Rotation: glam::Quat;
    pub component Spot: glam::Vec3A;
    pub component Place: glam::Vec3;
    pub component Cell: glam::IVec3;
    pub component Turn: glam::DQuat;
    pub component Local: glam::Affine3A;
    pub component World: glam::Affine3A;
    pub relation ChildOf { hierarchy }
}

#[test]
fn components_hold_glam_values_aligned() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let mut ids = Vec::new();
    for i in 0..5 {
        let angle = i as f32;
        let id = insert!(db, {
            Rotation: Quat::from_rotation_y(angle),
            Spot: Vec3A::new(angle, 1.0, 2.0),
            Cell: IVec3::new(i, -i, 0),
            Turn: DQuat::IDENTITY,
        })?;
        ids.push(id);
    }
    let mut seen = 0;
    Query::<(&mut Rotation, &Spot)>::new(&db).run(&mut db)?.each(|(rotation, spot)| {
        assert_eq!((rotation as *const Quat as usize) % align_of::<Quat>(), 0);
        assert_eq!((spot as *const Vec3A as usize) % align_of::<Vec3A>(), 0);
        *rotation = (*rotation * Quat::from_rotation_y(1.0)).normalize();
        seen += 1;
    });
    assert_eq!(seen, 5);
    let r = *db.get::<&Rotation>(ids[2])?;
    assert!(r.abs_diff_eq(Quat::from_rotation_y(3.0), 1e-5));
    assert_eq!(*db.get::<&Cell>(ids[3])?, IVec3::new(3, -3, 0));
    assert_eq!(*db.get::<&Spot>(ids[4])?, Vec3A::new(4.0, 1.0, 2.0));
    Ok(())
}

#[test]
fn transforms_propagate_through_a_hierarchy() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let step = Affine3A::from_translation(Vec3::new(1.0, 0.0, 0.0));
    let root = insert!(db, { Local: step, World: Affine3A::IDENTITY })?;
    let mut parent = root;
    let mut chain = vec![root];
    for _ in 0..3 {
        let child = insert!(db, { Local: step, World: Affine3A::IDENTITY })?;
        db.relate::<ChildOf>(child, parent)?;
        chain.push(child);
        parent = child;
    }

    let mut pass = Query::<(&Local, &mut World, Option<Up<ChildOf, &World>>), Cascade<ChildOf>>::new(&db);
    pass.run(&mut db)?.each(|(local, world, up)| {
        *world = match up {
            Some(parent) => *parent * *local,
            None => *local,
        };
    });

    for (depth, &id) in chain.iter().enumerate() {
        let world = *db.get::<&World>(id)?;
        let expected = Vec3A::new((depth + 1) as f32, 0.0, 0.0);
        assert!(world.translation.abs_diff_eq(expected, 1e-6), "{world:?}");
    }
    Ok(())
}

blueprint! {
    mod scene;
    use super::{ChildOf, Local, Place, Rotation, Spot};

    pivot {
        Rotation: glam::Quat::IDENTITY,
        Place: { x: 1.0, y: 2.0, z: 3.0 },
        Spot: glam::Vec3A::new(4.0, 5.0, 6.0),
        Local: glam::Affine3A::from_translation(glam::Vec3::new(0.0, 1.0, 0.0)),
        ChildOf <- { arm { Rotation: glam::Quat::from_rotation_z(0.5) } }
    }
}

#[test]
fn blueprints_write_glam_values() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let r = scene::insert(&mut db)?;
    assert_eq!(*db.get::<&Rotation>(r.pivot)?, Quat::IDENTITY);
    assert_eq!(*db.get::<&Place>(r.pivot)?, Vec3::new(1.0, 2.0, 3.0));
    assert_eq!(*db.get::<&Spot>(r.pivot)?, Vec3A::new(4.0, 5.0, 6.0));
    let local = *db.get::<&Local>(r.pivot)?;
    assert_eq!(local.translation, Vec3A::new(0.0, 1.0, 0.0));
    assert_eq!(*db.get::<&Rotation>(r.arm)?, Quat::from_rotation_z(0.5));
    assert_eq!(db.relation::<ChildOf>().parent(r.arm), Some(r.pivot));
    Ok(())
}
