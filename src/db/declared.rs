//! Every static definition of the process. Each one is submitted where it is
//! declared, by a function that runs before `main`, and collected into the
//! lists here when the first database is created.

use std::sync::LazyLock;

use crate::db::{ComponentKey, RelationKey, SetKey, TableKey};

/// The key of one static definition, as its declaration submits it.
#[doc(hidden)]
pub enum Declared {
    Component(&'static ComponentKey),
    Relation(&'static RelationKey),
    /// A set declared with `set` in [`schema!`](crate::schema), or one that
    /// `insert!`, `remove!`, or a blueprint declares where it is used.
    Set(&'static SetKey),
    Table(&'static TableKey),
}

inventory::collect!(Declared);

/// Every static definition, by kind. A definition's id is its position in
/// its list, except that sets are numbered after the single-component sets
/// of the components.
pub(crate) struct Definitions {
    /// Sorted by path, as relations and tables are, so ids don't depend on
    /// the order in which definitions were submitted.
    pub(crate) components: Vec<&'static ComponentKey>,
    pub(crate) relations: Vec<&'static RelationKey>,
    pub(crate) tables: Vec<&'static TableKey>,
    /// In no particular order: a set has no path.
    pub(crate) sets: Vec<&'static SetKey>,
}

/// The definitions of the process, collected when first read.
pub(crate) static DEFINITIONS: LazyLock<Definitions> = LazyLock::new(|| {
    let mut definitions = Definitions { components: vec![], relations: vec![], tables: vec![], sets: vec![] };
    for declared in inventory::iter::<Declared> {
        match *declared {
            Declared::Component(key) => definitions.components.push(key),
            Declared::Relation(key) => definitions.relations.push(key),
            Declared::Table(key) => definitions.tables.push(key),
            Declared::Set(key) => definitions.sets.push(key),
        }
    }
    definitions.components.sort_unstable_by_key(|key| key.path());
    definitions.relations.sort_unstable_by_key(|key| key.path());
    definitions.tables.sort_unstable_by_key(|key| key.path());
    definitions
});

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Component, Relation, SetDef, TableRow, schema};

    schema! {
        component Zeta: u32;
        component Alpha: f32;
        relation Middle { targets: many }
        table Rows { value: u32 }
        set Both = (Zeta, Alpha);
    }

    #[test]
    fn every_kind_of_definition_is_collected_once_in_order() {
        let _ = crate::Database::new();
        let all = &*DEFINITIONS;

        let paths: Vec<_> = all.components.iter().map(|key| key.path()).collect();
        assert!(paths.is_sorted_by(|a, b| a < b), "sorted, none twice: {paths:?}");
        for key in [Zeta::KEY, Alpha::KEY, Middle::KEY] {
            assert_eq!(all.components[key.id().index()].path(), key.path());
        }
        let relation = Middle::RELATION;
        assert_eq!(all.relations[relation.id().index()].path(), relation.path());
        assert_eq!(all.tables[Rows::KEY.id().index()].path(), Rows::KEY.path());
        let set = all.sets[Both::id().index() - all.components.len()];
        assert!(set.keys().iter().map(|key| key.path()).eq([Zeta::KEY.path(), Alpha::KEY.path()]));
    }
}
