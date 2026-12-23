//! Support for the code `blueprint!` generates.

use crate::{
    db::{Component, ComponentKey, Database, RelateError, write_one},
    id::{
        Id,
        allocator::{IdsExhausted, NotAlive},
    },
    memory::TableData,
    utils::KeySlot,
};

/// Creating a blueprint's records failed.
///
/// A blueprint's own failures other than `FormsCycle` happen before it
/// creates anything. Templates of other blueprints that its records spread
/// are applied after its own records are created, and their failures leave
/// what was created before them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum BlueprintError {
    /// No ids were left for the records.
    #[error(transparent)]
    IdsExhausted(#[from] IdsExhausted),
    /// A record a template's parameter names, or the record a template is
    /// applied to, is not alive.
    #[error(transparent)]
    NotAlive(#[from] NotAlive),
    /// Relating the edge written as `edge` would close a cycle in a relation
    /// that forbids them. The records, rows, and edges created before it
    /// remain.
    #[error("the edge `{edge}` would close a cycle")]
    FormsCycle { edge: &'static str },
    /// The text written as `text`, with a template's parameters filled in,
    /// is `len` bytes, more than the `cap` its `Str` holds.
    #[error("the text `{text}` is {len} bytes, more than the {cap} its `Str` holds")]
    TextTooLong { text: &'static str, len: usize, cap: usize },
}

impl BlueprintError {
    /// The error for relating the edge written as `edge` failing with `e`.
    #[doc(hidden)]
    #[cold]
    pub fn __relate(e: RelateError, edge: &'static str) -> Self {
        match e {
            RelateError::NotAlive(e) => Self::NotAlive(e),
            RelateError::FormsCycle => Self::FormsCycle { edge },
        }
    }

    /// The error for formatting the text written as `text` failing with `e`.
    #[doc(hidden)]
    #[cold]
    pub fn __text(e: crate::StrError, text: &'static str) -> Self {
        match e {
            crate::StrError::TooLong { len, cap } => Self::TextTooLong { text, len, cap },
            crate::StrError::Nul => {
                unreachable!("a parameter's text and a blueprint's text hold no NUL")
            }
        }
    }
}

/// A component or table, as a record in a blueprint writes it. `schema!`
/// implements it for each component and table it declares.
///
/// # Safety
/// `COMPONENT` is `Some` exactly for a component, holding its key, and
/// `Value` is then its data; `write` writes the value with
/// [`RowWriter::component`] for `Self` and does nothing else. For a table,
/// `COMPONENT` is `None`, `Value` is its row, and `write` does nothing.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`{Self}` is neither a component nor a table",
    label = "a record's value is written for a component or a table",
    note = "an edge is written `Relation(target)`"
)]
pub unsafe trait Item: 'static {
    /// The value a record holds.
    type Value: Copy;

    /// The component's key; `None` for a table.
    const COMPONENT: Option<&'static ComponentKey>;

    /// Writes `value` to the row `w` writes, for a component.
    ///
    /// # Safety
    /// As [`RowWriter::component`] for `Self`, when `Self` is a component.
    unsafe fn write(value: &Self::Value, w: &mut RowWriter<'_>);

    /// Puts `value` into `id`'s row of the table, for a table.
    fn put(db: &mut Database, id: Id, value: &Self::Value);
}

/// A component or table a record in a blueprint may name without a value:
/// a tag, a field-less table, or a declaration with a default. `schema!`
/// implements it for each of them.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`{Self}` is written without a value, but it is not a tag, a field-less table, or \
               declared with `#[default]`",
    label = "this needs a value"
)]
pub trait Bare: Item {
    /// The value a record naming it without a value holds.
    fn bare() -> Self::Value;
}

/// A component, table, or relation, as a record in a blueprint removes it
/// with `!Path` where what it removes is only known when the record is
/// created: after a spread of another blueprint's template, or at a
/// template's root. `schema!` implements it for each component, table, and
/// relation it declares.
#[doc(hidden)]
#[diagnostic::on_unimplemented(
    message = "`{Self}` is neither a component, a table, nor a relation",
    label = "a record removes a component, a table's row, or a relation's edges",
    note = "one edge is removed with `!Relation(target)`"
)]
pub trait Removable: 'static {
    /// Removes the component from `id`, `id`'s row of the table, or every
    /// edge from `id` in the relation. Removing what `id` lacks does
    /// nothing.
    ///
    /// # Panics
    /// A component or relation panics if `id` is not alive; a blueprint's
    /// records are.
    fn remove(db: &mut Database, id: Id);
}

/// Writes one row's component values, in the order of its set's
/// components.
#[doc(hidden)]
pub struct RowWriter<'a> {
    pub(crate) data: &'a mut TableData,
    pub(crate) writes: &'a [u32],
    pub(crate) next: usize,
    pub(crate) row: u32,
}

impl RowWriter<'_> {
    /// Writes `value` as the next component of the set.
    ///
    /// # Safety
    /// `C` is the set's next component in field order.
    #[inline(always)]
    pub unsafe fn component<C: Component>(&mut self, value: C::Data) {
        // SAFETY: `C` is the next component, so when it has a column,
        // `writes[next]` is its column, and the row is within capacity.
        unsafe { write_one::<C>(value, self.data, self.writes, &mut self.next, self.row) };
    }
}

/// Fails the record naming the component at `path` twice, when its
/// blueprint is compiled.
#[doc(hidden)]
pub const fn __repeated(path: &str) -> ! {
    crate::utils::const_panic(&["a record names the component `", path, "` twice"])
}

/// Stands in for keys in arrays being filled; never registered or read.
static FILLER_SLOT: KeySlot = KeySlot::new();
static FILLER: ComponentKey = ComponentKey::new::<u8>(&FILLER_SLOT, "");

/// The `N` keys among `keys` that are `Some`, in order.
///
/// # Panics
/// Panics if `keys` holds a number of keys other than `N`.
#[doc(hidden)]
pub const fn __select_keys<const M: usize, const N: usize>(
    keys: [Option<&'static ComponentKey>; M],
) -> [&'static ComponentKey; N] {
    let mut out = [&FILLER; N];
    let mut i = 0;
    let mut n = 0;
    while i < M {
        if let Some(key) = keys[i] {
            assert!(n < N, "more keys than counted");
            out[n] = key;
            n += 1;
        }
        i += 1;
    }
    assert!(n == N, "fewer keys than counted");
    out
}
