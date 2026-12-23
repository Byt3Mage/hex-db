use crate::{
    db::{
        ComponentRecord,
        component::{Component, ComponentId, ComponentKey, unassigned},
        declared::Definitions,
        signature::Signature,
    },
    macros::declare_id,
    memory::TableData,
    utils::{IdVec, KeySlot, const_panic},
};

declare_id!(SetId, "S");

impl SetId {
    /// The set holding only the static component `key`. The database registers
    /// static components first, each with its own set, so the set's id is
    /// the component's.
    #[inline(always)]
    pub(crate) fn single(key: &'static ComponentKey) -> Self {
        Self::new(key.id().nonmax())
    }
}

/// A static set of two or more components, declared with `set` in
/// [`schema!`](crate::schema).
#[derive(Debug)]
pub struct SetKey {
    slot: &'static KeySlot,
    keys: &'static [&'static ComponentKey],
}

impl SetKey {
    #[doc(hidden)]
    pub const fn new(slot: &'static KeySlot, keys: &'static [&'static ComponentKey]) -> Self {
        Self { slot, keys }
    }

    /// The set's id, the same in every database of the process.
    ///
    /// # Panics
    /// Panics if no database has been created yet, or the key was not
    /// submitted as a [`Declared`](crate::Declared).
    #[inline(always)]
    pub fn id(&self) -> SetId {
        match SetId::from_raw(self.slot.load()) {
            Some(id) => id,
            None => unassigned("set", "schema!"),
        }
    }

    #[inline(always)]
    pub(crate) fn slot(&self) -> &'static KeySlot {
        self.slot
    }

    /// The set's components, in field order.
    #[inline(always)]
    pub const fn keys(&self) -> &'static [&'static ComponentKey] {
        self.keys
    }
}

/// One registered set.
pub(crate) struct SetRecord {
    /// The components, sorted.
    pub(crate) sig: Signature,
    /// `(component, field)` of each component with a column, sorted by
    /// component, where `field` counts the components with a column in
    /// field order.
    pub(crate) sized: Box<[(ComponentId, u32)]>,
}

/// The sets of one database.
pub(crate) struct Sets {
    records: IdVec<SetId, SetRecord>,
}

impl Sets {
    /// The set of each static component alone, in component order, then
    /// every static set, in list order. Each set's id is its position.
    pub(crate) fn new(definitions: &Definitions, components: &IdVec<ComponentId, ComponentRecord>) -> Self {
        let singles = definitions.components.iter().map(|key| SetRecord::new(&[key.id()], components));
        let declared = definitions.sets.iter().map(|key| {
            let list: Vec<ComponentId> = key.keys().iter().map(|k| k.id()).collect();
            SetRecord::new(&list, components)
        });
        Self { records: singles.chain(declared).collect() }
    }
}

impl std::ops::Index<SetId> for Sets {
    type Output = SetRecord;

    #[inline(always)]
    fn index(&self, id: SetId) -> &SetRecord {
        &self.records[id]
    }
}

impl SetRecord {
    /// The record of the set of `list`, distinct registered components.
    fn new(list: &[ComponentId], components: &IdVec<ComponentId, ComponentRecord>) -> Self {
        let mut sized: Box<[(ComponentId, u32)]> =
            list.iter().copied().filter(|&c| components[c].def.layout().size() != 0).zip(0..).collect();
        sized.sort_unstable_by_key(|&(c, _)| c);

        Self { sig: Signature::from(list), sized }
    }
}

/// Values written to one row as one set.
///
/// # Safety
/// `write` writes, for each component of the set with a column, in field
/// order, one valid value of that component to column `writes[i]` at `row`,
/// where `i` counts the components with a column.
pub(crate) unsafe trait RowSource {
    /// # Safety
    /// - `writes` holds one column of `data` per component of the set with
    ///   a column, in field order, storing that component.
    /// - `row` is within `data`'s capacity.
    unsafe fn write(self, data: &mut TableData, writes: &[u32], row: u32);
}

/// No values, for a set of tags.
// SAFETY: a set of tags has no components with a column.
unsafe impl RowSource for () {
    #[inline(always)]
    unsafe fn write(self, _: &mut TableData, _: &[u32], _: u32) {}
}

mod sealed {
    /// Implemented for every component and every tuple of two to sixteen
    /// components, and nothing else.
    pub trait Sealed {}
}

/// Components named by their marker types, in order. Every component is one,
/// and so is every tuple of two to sixteen components; no other type is:
///
/// ```compile_fail
/// # use hex_db::{ComponentKey, ComponentTuple, TableData};
/// struct Mine;
/// impl ComponentTuple for Mine {
///     const KEYS: &'static [&'static ComponentKey] = &[];
///     type Values = ();
///     unsafe fn write(_: (), _: &mut TableData, _: &[u32], _: u32) {}
/// }
/// ```
#[diagnostic::on_unimplemented(
    message = "`{Self}` is not a tuple of two to sixteen components",
    note = "components are declared with `component` in `schema!`"
)]
pub trait ComponentTuple: sealed::Sealed + 'static {
    /// Every component, in order.
    const KEYS: &'static [&'static ComponentKey];
    /// One value per component, in order. A tag's value is its marker type.
    type Values: Copy;

    /// Writes the value of each component with a column to column
    /// `writes[i]` of `data` at `row`, where `i` counts the components with
    /// a column in order.
    ///
    /// # Safety
    /// - `writes` holds one column of `data` per component with a column,
    ///   in order, storing that component.
    /// - `row` is within `data`'s capacity.
    #[doc(hidden)]
    unsafe fn write(values: Self::Values, data: &mut TableData, writes: &[u32], row: u32);
}

/// Fails compilation of every instantiation where `T` names a component
/// more than once, or names a relation's edge column, reporting its path.
#[inline(always)]
pub(crate) const fn assert_writable<T: ComponentTuple>() {
    const {
        if let Some(path) = ComponentKey::find_repeated(T::KEYS) {
            panic!("{}", path);
        }
        if let Some(path) = ComponentKey::find_managed(T::KEYS) {
            panic!("{}", path);
        }
    }
}

/// Writes `value` to column `writes[*next]` at `row` and advances `next`,
/// unless `K` is a tag.
///
/// # Safety
/// When `K` has a column, `writes[*next]` is a column of `data` storing `K`,
/// and `row` is within `data`'s capacity.
#[inline(always)]
pub(crate) unsafe fn write_one<K: Component>(
    value: K::Data,
    data: &mut TableData,
    writes: &[u32],
    next: &mut usize,
    row: u32,
) {
    if size_of::<K::Data>() != 0 {
        let col = writes[*next];
        *next += 1;
        // SAFETY: the column stores `K`, whose values are `K::Data`, and
        // `row` is within capacity.
        unsafe { data.column(col).row(row).cast::<K::Data>().write(value) };
    }
}

impl<K: Component> sealed::Sealed for K {}
impl<K: Component> ComponentTuple for K {
    const KEYS: &'static [&'static ComponentKey] = &[K::KEY];
    type Values = K::Data;

    #[inline(always)]
    unsafe fn write(values: K::Data, data: &mut TableData, writes: &[u32], row: u32) {
        let mut next = 0;
        // SAFETY: forwarded from the caller.
        unsafe { write_one::<K>(values, data, writes, &mut next, row) };
    }
}

/// Implements `ComponentTuple` for tuples of two or more components. A
/// single component is always spelled `K`, never `(K,)`.
macro_rules! impl_tuples {
    ($(($K:ident, $v:ident)),+) => {
        impl<$($K: Component),+> sealed::Sealed for ($($K,)+) {}
        impl<$($K: Component),+> ComponentTuple for ($($K,)+) {
            const KEYS: &'static [&'static ComponentKey] = &[$(<$K as Component>::KEY),+];
            type Values = ($($K::Data,)+);

            #[inline(always)]
            unsafe fn write(values: Self::Values, data: &mut TableData, writes: &[u32], row: u32) {
                let ($($v,)+) = values;
                let mut next = 0;
                // SAFETY: forwarded from the caller, one component at a time.
                unsafe { $(write_one::<$K>($v, data, writes, &mut next, row);)+ }
            }
        }
    };
}

impl_tuples!((K0, v0), (K1, v1));
impl_tuples!((K0, v0), (K1, v1), (K2, v2));
impl_tuples!((K0, v0), (K1, v1), (K2, v2), (K3, v3));
impl_tuples!((K0, v0), (K1, v1), (K2, v2), (K3, v3), (K4, v4));
impl_tuples!((K0, v0), (K1, v1), (K2, v2), (K3, v3), (K4, v4), (K5, v5));
impl_tuples!((K0, v0), (K1, v1), (K2, v2), (K3, v3), (K4, v4), (K5, v5), (K6, v6));
impl_tuples!((K0, v0), (K1, v1), (K2, v2), (K3, v3), (K4, v4), (K5, v5), (K6, v6), (K7, v7));
impl_tuples!((K0, v0), (K1, v1), (K2, v2), (K3, v3), (K4, v4), (K5, v5), (K6, v6), (K7, v7), (K8, v8));
impl_tuples!((K0, v0), (K1, v1), (K2, v2), (K3, v3), (K4, v4), (K5, v5), (K6, v6), (K7, v7), (K8, v8), (K9, v9));
impl_tuples!(
    (K0, v0),
    (K1, v1),
    (K2, v2),
    (K3, v3),
    (K4, v4),
    (K5, v5),
    (K6, v6),
    (K7, v7),
    (K8, v8),
    (K9, v9),
    (K10, v10)
);
impl_tuples!(
    (K0, v0),
    (K1, v1),
    (K2, v2),
    (K3, v3),
    (K4, v4),
    (K5, v5),
    (K6, v6),
    (K7, v7),
    (K8, v8),
    (K9, v9),
    (K10, v10),
    (K11, v11)
);
impl_tuples!(
    (K0, v0),
    (K1, v1),
    (K2, v2),
    (K3, v3),
    (K4, v4),
    (K5, v5),
    (K6, v6),
    (K7, v7),
    (K8, v8),
    (K9, v9),
    (K10, v10),
    (K11, v11),
    (K12, v12)
);
impl_tuples!(
    (K0, v0),
    (K1, v1),
    (K2, v2),
    (K3, v3),
    (K4, v4),
    (K5, v5),
    (K6, v6),
    (K7, v7),
    (K8, v8),
    (K9, v9),
    (K10, v10),
    (K11, v11),
    (K12, v12),
    (K13, v13)
);
impl_tuples!(
    (K0, v0),
    (K1, v1),
    (K2, v2),
    (K3, v3),
    (K4, v4),
    (K5, v5),
    (K6, v6),
    (K7, v7),
    (K8, v8),
    (K9, v9),
    (K10, v10),
    (K11, v11),
    (K12, v12),
    (K13, v13),
    (K14, v14)
);
impl_tuples!(
    (K0, v0),
    (K1, v1),
    (K2, v2),
    (K3, v3),
    (K4, v4),
    (K5, v5),
    (K6, v6),
    (K7, v7),
    (K8, v8),
    (K9, v9),
    (K10, v10),
    (K11, v11),
    (K12, v12),
    (K13, v13),
    (K14, v14),
    (K15, v15)
);

/// A static list of components written together. Every component is a set
/// of itself; `set` in [`schema!`](crate::schema) declares sets of two or
/// more.
///
/// ```
/// # use hex_db::{Database, schema};
/// schema! {
///     pub component Pos: f32;
///     pub component Vel: f32;
///     pub set Body = (Pos, Vel);
/// }
/// # let mut db = Database::new();
/// let id = db.insert::<Body>((1.0, 0.5))?;
/// assert_eq!(*db.get::<&Vel>(id)?, 0.5);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
///
/// A set names only components, each once, through whatever paths:
///
/// ```compile_fail
/// mod parts {
///     hex_db::schema! { pub component A; pub component B; }
/// }
/// use parts::A as Other;
/// hex_db::schema! { set S = (parts::A, parts::B, Other); }
/// ```
///
/// ```compile_fail
/// hex_db::schema! { component A; set S = (A, u32); }
/// ```
///
/// # Safety
/// `id` returns the id of a set whose list is exactly `Components::KEYS`.
pub unsafe trait SetDef: 'static {
    type Components: ComponentTuple;

    #[doc(hidden)]
    fn id() -> SetId;
}

/// Fails compilation where a set names `K` if `K` is not a component.
#[doc(hidden)]
pub const fn __member<K: Component>() {}

/// Fails compilation of the set `what` describes if `keys` names a component
/// more than once.
#[doc(hidden)]
pub const fn __distinct(what: &str, keys: &[&'static ComponentKey]) {
    if let Some(path) = ComponentKey::find_repeated(keys) {
        const_panic(&[what, " names the component `", path, "` twice"]);
    }
}

/// The values a write of `S` takes, one per component, in order.
pub type ValuesOf<S> = <<S as SetDef>::Components as ComponentTuple>::Values;

// SAFETY: the set holding only static component `K` has `K`'s id.
unsafe impl<K: Component> SetDef for K {
    type Components = K;

    #[inline(always)]
    fn id() -> SetId {
        SetId::single(K::KEY)
    }
}

/// A component whose marker type is its only value. It has no column.
pub trait Tag: Component<Data = Self> {
    const VALUE: Self;
}

/// The values of one row of `T`, written by its typed writer.
pub(crate) struct Typed<T: ComponentTuple>(pub(crate) T::Values);

// SAFETY: `T::write` writes each component of `T` with a column, in order,
// which is the field order of a set whose list is `T::KEYS`.
unsafe impl<T: ComponentTuple> RowSource for Typed<T> {
    #[inline(always)]
    unsafe fn write(self, data: &mut TableData, writes: &[u32], row: u32) {
        // SAFETY: forwarded from the caller.
        unsafe { T::write(self.0, data, writes, row) };
    }
}
