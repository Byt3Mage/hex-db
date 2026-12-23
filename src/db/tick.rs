/// A point in a database's history of writes. Every write is stamped with the
/// database's current tick, and a reader keeps the tick it last read at.
///
/// Ticks come only from a database, so a reader's tick is always one its
/// database handed out, or [`Tick::ZERO`].
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Debug)]
pub struct Tick(pub(crate) u64);

impl Tick {
    /// The first tick of every database: reading since `ZERO` sees every
    /// write.
    pub const ZERO: Self = Self(0);
}
