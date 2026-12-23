use std::{
    cmp::Ordering,
    fmt,
    marker::PhantomData,
    num::NonZeroU32,
    ops::{Index, IndexMut},
    sync::atomic::{self, AtomicU32},
};

/// A 32-bit value that is never `u32::MAX`, so `Option<NonMaxU32>` is the
/// size of a `u32`.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
#[repr(transparent)]
pub struct NonMaxU32(NonZeroU32);

impl NonMaxU32 {
    /// Stores `!n`, so `u32::MAX` maps to zero and is rejected.
    #[inline(always)]
    pub const fn new(n: u32) -> Option<Self> {
        match NonZeroU32::new(!n) {
            Some(n) => Some(Self(n)),
            None => None,
        }
    }

    #[inline(always)]
    pub const fn get(self) -> u32 {
        !self.0.get()
    }
}

impl PartialOrd for NonMaxU32 {
    #[inline(always)]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for NonMaxU32 {
    #[inline(always)]
    fn cmp(&self, other: &Self) -> Ordering {
        self.get().cmp(&other.get())
    }
}

impl fmt::Debug for NonMaxU32 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&self.get(), f)
    }
}

/// The id of one static declaration. Unassigned until the start-up pass
/// stores the declaration's position in its list.
#[derive(Debug)]
#[repr(transparent)]
pub struct KeySlot(AtomicU32);

impl KeySlot {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> Self {
        Self(AtomicU32::new(u32::MAX))
    }

    /// The assigned id, or `u32::MAX` while unassigned.
    #[inline(always)]
    pub(crate) fn load(&self) -> u32 {
        self.0.load(atomic::Ordering::Relaxed)
    }

    /// Assigns `id`. Returns `false` if the slot already had one, which
    /// happens only when its declaration appears twice in its list.
    pub(crate) fn assign(&self, id: u32) -> bool {
        self.0.compare_exchange(u32::MAX, id, atomic::Ordering::Relaxed, atomic::Ordering::Relaxed).is_ok()
    }
}

/// An id that is the index of an item in its registry.
pub(crate) trait DenseId: Copy {
    /// The id at `index`, or `None` past the largest id.
    fn from_index(index: usize) -> Option<Self>;

    fn index(self) -> usize;
}

/// Items indexed by a dense id. Items are only ever appended, so an id
/// stays valid for as long as the registry lives.
pub(crate) struct IdVec<I, T> {
    items: Vec<T>,
    marker: PhantomData<fn(I) -> I>,
}

impl<I, T> Default for IdVec<I, T> {
    #[inline]
    fn default() -> Self {
        Self { items: Vec::new(), marker: PhantomData }
    }
}

impl<I: DenseId, T> IdVec<I, T> {
    /// The id the next pushed item gets, or `None` when the id space is
    /// full.
    #[inline]
    pub(crate) fn next_id(&self) -> Option<I> {
        I::from_index(self.items.len())
    }

    /// Appends `item` and returns its id, or returns `None` and drops it
    /// when the id space is full.
    #[inline]
    pub(crate) fn push(&mut self, item: T) -> Option<I> {
        let id = self.next_id()?;
        self.items.push(item);
        Some(id)
    }

    /// Items `a` and `b`, both writable.
    ///
    /// # Panics
    /// Panics if `a` and `b` are equal, or either is out of bounds.
    #[inline]
    pub(crate) fn get_2_mut(&mut self, a: I, b: I) -> (&mut T, &mut T) {
        let (a, b) = (a.index(), b.index());
        assert!(a != b, "an item cannot be borrowed twice");
        if a < b {
            let (low, high) = self.items.split_at_mut(b);
            (&mut low[a], &mut high[0])
        } else {
            let (low, high) = self.items.split_at_mut(a);
            (&mut high[0], &mut low[b])
        }
    }

    /// Every id from `start` on, ascending.
    #[inline]
    pub(crate) fn ids_from(&self, start: usize) -> impl Iterator<Item = I> + use<I, T> {
        (start..self.items.len()).map(|i| I::from_index(i).expect("every pushed item has an id"))
    }

    #[inline]
    pub(crate) fn iter_mut(&mut self) -> std::slice::IterMut<'_, T> {
        self.items.iter_mut()
    }
}

impl<I: DenseId, T> FromIterator<T> for IdVec<I, T> {
    /// The items in order, the first with id 0.
    ///
    /// # Panics
    /// Panics if an item would have an id past the largest.
    fn from_iter<It: IntoIterator<Item = T>>(items: It) -> Self {
        let items: Vec<T> = items.into_iter().collect();
        assert!(items.is_empty() || I::from_index(items.len() - 1).is_some(), "more items than ids");
        Self { items, marker: PhantomData }
    }
}

impl<I: DenseId, T> Index<I> for IdVec<I, T> {
    type Output = T;

    #[inline(always)]
    fn index(&self, id: I) -> &T {
        &self.items[id.index()]
    }
}

impl<I: DenseId, T> IndexMut<I> for IdVec<I, T> {
    #[inline(always)]
    fn index_mut(&mut self, id: I) -> &mut T {
        &mut self.items[id.index()]
    }
}

/// Whether `a` and `b` hold the same bytes.
pub(crate) const fn str_eq(a: &str, b: &str) -> bool {
    let (a, b) = (a.as_bytes(), b.as_bytes());

    if a.len() != b.len() {
        return false;
    }

    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    true
}

/// Panics with `parts` joined, in a `const` context, where `panic!` takes
/// only one `&str` argument. Text past 256 bytes is cut off.
#[track_caller]
pub const fn const_panic(parts: &[&str]) -> ! {
    const CAP: usize = 256;
    let mut message = [0u8; CAP];
    let mut len = 0;
    let mut p = 0;
    while p < parts.len() {
        let part = parts[p].as_bytes();
        let mut i = 0;
        while (i < part.len()) && (len < CAP) {
            message[len] = part[i];
            len += 1;
            i += 1;
        }
        p += 1;
    }
    // A message cut short may end inside a character; the valid text before
    // the cut is shown.
    let (shown, _) = message.split_at(len);
    match core::str::from_utf8(shown) {
        Ok(text) => panic!("{}", text),
        Err(e) => {
            let (valid, _) = shown.split_at(e.valid_up_to());
            match core::str::from_utf8(valid) {
                Ok(text) => panic!("{}", text),
                Err(_) => panic!("a query or blueprint failed a compile-time check"),
            }
        }
    }
}
