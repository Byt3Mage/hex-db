# hex-db

hex-db is an in-memory relational database for Rust that stores its data like an ECS. Records with the same components sit together in contiguous columns, so a query runs as a loop over arrays. Relations are declared in the schema with their cardinality, payload, cycle rule, and delete rule.

```toml
[dependencies]
hex-db = { git = "https://github.com/Byt3Mage/hex-db" }
```

## Example

```rust
use hex_db::{Database, insert, query, schema};

schema! {
    pub component Position: [f32; 2];
    pub component Velocity: [f32; 2];
    pub component Frozen;

    pub table Account { gold: u32, level: u16 }

    pub relation Threat { payload: f32 }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut db = Database::new();

    let player = insert!(db, { Position: [0.0, 0.0], Velocity: [1.0, 0.0] })?;
    let wolf = insert!(db, { Position: [8.0, 2.0], Velocity: [-1.0, 0.0] })?;

    db.put(player, Account { gold: 50, level: 3 })?;
    db.relate_with::<Threat>(wolf, player, 12.5)?;

    let mut movement = <query! {
        select mut Position, Velocity
        filter !Frozen
    }>::new(&db);

    movement.run(&mut db)?.each(|(position, velocity)| {
        position[0] += velocity[0];
        position[1] += velocity[1];
    });

    for edge in db.relation::<Threat>().edges(wolf) {
        println!("{:?} has {} threat", edge.target(), edge.payload);
    }

    // Also removes the player's account and the wolf's edge to it.
    db.delete(player)?;

    Ok(())
}
```

## Storage

| Kind | Stored in | Use it for |
|---|---|---|
| Component | Columns shared by records with the same components | Data read in bulk |
| Table | Its own rows, indexed by id | Data few records have, or that comes and goes often |
| Relation | The source's row for one target, edge lists for many | Links between records |

All stored data is `Copy`. Adding or removing a component moves the record to another set of columns. Adding or removing a table row doesn't.

## Hierarchies

A relation marked `hierarchy` groups records by depth. `cascade` visits parents before their children, and `up` reads a component from the parent.

```rust
schema! {
    pub component Local: f32;
    pub component Global: f32;
    pub relation ChildOf { hierarchy }
}

let mut propagate = <query! {
    select Local, mut Global, ?Global(up ChildOf)
    cascade ChildOf
}>::new(&db);

propagate.run(&mut db)?.each(|(local, global, parent)| {
    *global = parent.map_or(*local, |parent| parent + local);
});
```

## Also included

- `blueprint!` declares records and reusable templates, and expands to typed Rust.
- Commands record inserts, writes, and deletes during a query, and `flush_commands` applies them in order.
- Change ticks show which columns, tables, and relations were written since a given tick.
- The `parallel` feature adds `par_each` and `par_fold`, which run on rayon.
- The `trackers` feature reports which records or edges started or stopped matching since the last check.

hex-db only stores data. It has no systems, scheduler, or resources, and it can't save to disk yet.

## Performance

Times are relative to a hand-written loop over `Vec`s, measured on an Intel i7-11800H.

| Workload | Relative time |
|---|---|
| Component query, 1M rows | 1.22x |
| Table query, 100k rows | 1.00x |
| Hierarchy pass, 100k records | 1.64x |
| Table query joined with components, 100k rows | 10.7x |

The joined query looks up every row by id. If you read data alongside other components every frame, make it a component.

Run the benchmarks with `cargo bench --features parallel,trackers`.

## License

MIT
