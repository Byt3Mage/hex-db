//! Writes and removals of many sets from many archetypes, in random order,
//! checked against a model after every step. Each transition is taken many
//! times, so a transition found for the wrong archetype or set shows up as
//! a wrong component.

use std::error::Error;

use hex_db::{Database, Id, schema};

schema! {
    pub component A: u32;
    pub component B: u32;
    pub component C: u32;
    pub component D: u32;
    pub component E: u32;
    pub component Mark;
    pub set AB = (A, B);
    pub set CD = (C, D);
    pub set BCE = (B, C, E);
    pub set AMark = (A, Mark);
}

/// A small deterministic generator.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// What one record holds: `A` to `E`, then whether it has `Mark`.
type Model = ([Option<u32>; 5], bool);

/// Applies operation `op` with value `v` to `id` in the database and in
/// `model`.
fn apply(db: &mut Database, id: Id, model: &mut Model, op: u64, v: u32) -> Result<(), Box<dyn Error>> {
    let (values, mark) = model;
    match op {
        0 => {
            db.write::<A>(id, v)?;
            values[0] = Some(v);
        }
        1 => {
            db.write::<AB>(id, (v, v + 1))?;
            values[0] = Some(v);
            values[1] = Some(v + 1);
        }
        2 => {
            db.write::<CD>(id, (v, v + 1))?;
            values[2] = Some(v);
            values[3] = Some(v + 1);
        }
        3 => {
            db.write::<BCE>(id, (v, v + 1, v + 2))?;
            values[1] = Some(v);
            values[2] = Some(v + 1);
            values[4] = Some(v + 2);
        }
        4 => {
            db.write::<AMark>(id, (v, Mark))?;
            values[0] = Some(v);
            *mark = true;
        }
        5 => {
            db.remove::<AB>(id)?;
            values[0] = None;
            values[1] = None;
        }
        6 => {
            db.remove::<CD>(id)?;
            values[2] = None;
            values[3] = None;
        }
        7 => {
            db.remove::<BCE>(id)?;
            values[1] = None;
            values[2] = None;
            values[4] = None;
        }
        8 => {
            db.remove::<Mark>(id)?;
            *mark = false;
        }
        _ => {
            db.write::<E>(id, v)?;
            values[4] = Some(v);
        }
    }
    Ok(())
}

/// What the database holds for `id`, in the model's shape.
fn read(db: &Database, id: Id) -> Result<Model, Box<dyn Error>> {
    Ok((
        [
            db.get::<Option<&A>>(id)?.copied(),
            db.get::<Option<&B>>(id)?.copied(),
            db.get::<Option<&C>>(id)?.copied(),
            db.get::<Option<&D>>(id)?.copied(),
            db.get::<Option<&E>>(id)?.copied(),
        ],
        db.has::<Mark>(id)?,
    ))
}

#[test]
fn transitions_match_a_model() -> Result<(), Box<dyn Error>> {
    let mut db = Database::new();
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    let ids: Vec<Id> = (0..64).map(|_| db.insert_empty()).collect::<Result<_, _>>()?;
    let mut models = vec![([None; 5], false); ids.len()];

    for step in 0..20_000u32 {
        let k = (rng.next() as usize) % ids.len();
        let op = rng.next() % 10;
        apply(&mut db, ids[k], &mut models[k], op, step)?;
        assert_eq!(read(&db, ids[k])?, models[k], "step {step}, record {k}, op {op}");
    }
    for (k, &id) in ids.iter().enumerate() {
        assert_eq!(read(&db, id)?, models[k], "record {k} at the end");
    }
    Ok(())
}
