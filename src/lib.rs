extern crate self as hex_db;

mod blueprint;
mod commands;
mod db;
mod id;
mod macros;
mod memory;
mod query;
mod text;
mod utils;

#[doc(hidden)]
pub use inventory as __inventory;

pub use blueprint::BlueprintError;
#[doc(hidden)]
pub use blueprint::{__repeated, __select_keys, Bare, Item, Removable, RowWriter};
pub use commands::{Commands, Recorder};
#[doc(hidden)]
pub use db::{__distinct, __member, Declared, ListStore};
pub use db::{
    Ancestors, Arity, ColMut, ColRef, Component, ComponentDef, ComponentId, ComponentKey, ComponentTuple, Cycles,
    DataOf, Database, Descendants, Edge, EdgesMut, OnDelete, RelMut, RelRef, RelateError, Relation, RelationDef,
    RelationDesc, RelationId, RelationKey, Reserved, RowIndex, RowStore, SetDef, SetId, SetKey, TableId, TableKey,
    TableRow, TableTicks, Tag, Tick, ValuesOf,
};
pub use hex_db_macros::{blueprint, query, schema};
pub use id::{
    Id,
    allocator::{IdsExhausted, NotAlive},
};
#[doc(hidden)]
pub use memory::TableData;
#[cfg(feature = "trackers")]
pub use query::tracker::{Changes, EdgeTracker, TrackData, Tracker};
pub use query::{
    DatabaseMismatch, GetError, Query, QueryHandle,
    access::{Access, Match, Target},
    combine::{QueryParam, QuerySet},
    data::{QueryData, ReadOnlyData, Rel, Row, RowAccess, SliceData, Table, Up},
    filter::{Cascade, QueryFilter, With, Without},
    iter::QueryIter,
    table::{TableQuery, TableQueryHandle, TableQueryIter},
};
pub use text::{Str, StrError};
pub use utils::KeySlot;
