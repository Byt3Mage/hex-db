use core::num::NonZeroU32;

pub(crate) mod allocator;

/// Packed 64-bit identifier.
///
/// Layout (MSB → LSB): \[version: 32][index: 32\]
#[derive(Copy, Clone, PartialEq, Eq, PartialOrd, Ord)]
#[repr(C, align(8))]
#[must_use]
pub struct Id {
    pub index: u32,
    pub version: NonZeroU32,
}

const _: () = assert!(size_of::<Id>() == 8);
const _: () = assert!(size_of::<Option<Id>>() == 8);

impl Id {
    #[inline(always)]
    pub const fn new(index: u32, version: NonZeroU32) -> Self {
        Self { index, version }
    }

    #[inline(always)]
    pub(crate) const fn next_version(self) -> NonZeroU32 {
        match NonZeroU32::new(self.version.get().wrapping_add(1)) {
            Some(v) => v,
            None => NonZeroU32::MIN,
        }
    }

    /// The id as one integer: generation in the high 32 bits, index in the low 32.
    /// Identical on every platform, for serialization and FFI.
    #[inline(always)]
    pub const fn to_bits(self) -> u64 {
        ((self.version.get() as u64) << 32) | (self.index as u64)
    }

    /// The id encoded by `bits`, or `None` when its generation is zero.
    #[inline(always)]
    pub const fn from_bits(bits: u64) -> Option<Self> {
        match NonZeroU32::new((bits >> 32) as u32) {
            Some(version) => Some(Self { index: (bits as u32), version }),
            None => None,
        }
    }
}

impl core::hash::Hash for Id {
    #[inline(always)]
    fn hash<H: core::hash::Hasher>(&self, state: &mut H) {
        state.write_u64(self.to_bits());
    }
}

impl core::fmt::Display for Id {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "ID#{}v{}", self.index, self.version)
    }
}

impl core::fmt::Debug for Id {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        core::fmt::Display::fmt(&self, f)
    }
}

const PAGE_BITS: u32 = 10;
const PAGE_SIZE: usize = 1 << PAGE_BITS;
const PAGE_MASK: u32 = (PAGE_SIZE as u32) - 1;

/// The value of the id at a slot's index, and that id's version. Versions
/// are never 0, so a slot with version 0 is empty.
#[derive(Clone, Copy)]
struct Slot<V> {
    version: u32,
    value: V,
}

/// Values keyed by id. Pages of `PAGE_LEN` slots, one per id index, are
/// allocated on first use. A slot holds the version of the id whose value it
/// stores, so a lookup reads no other memory.
pub(crate) struct IdMap<V> {
    pages: Vec<Option<Box<[Slot<V>; PAGE_SIZE]>>>,
}

impl<V> Default for IdMap<V> {
    fn default() -> Self {
        Self { pages: Vec::new() }
    }
}

impl<V: Copy + Default> IdMap<V> {
    /// The slot of `id`'s index, if its page exists.
    #[inline(always)]
    fn slot(&self, index: u32) -> Option<&Slot<V>> {
        let page = self.pages.get((index >> PAGE_BITS) as usize)?.as_deref()?;
        Some(&page[(index & PAGE_MASK) as usize])
    }

    /// The value stored for `id`.
    #[inline(always)]
    pub(crate) fn get(&self, id: Id) -> Option<V> {
        self.slot(id.index).filter(|s| s.version == id.version.get()).map(|s| s.value)
    }

    /// Stores `value` for `id`, replacing any value stored for its index.
    pub(crate) fn insert(&mut self, id: Id, value: V) {
        let page = (id.index >> PAGE_BITS) as usize;

        if self.pages.len() <= page {
            self.pages.resize_with(page + 1, || None);
        }

        let page =
            self.pages[page].get_or_insert_with(|| Box::new([Slot { version: 0, value: V::default() }; PAGE_SIZE]));
        page[(id.index & PAGE_MASK) as usize] = Slot { version: id.version.get(), value };
    }

    /// Removes the value stored for `index`, if any.
    pub(crate) fn remove(&mut self, index: u32) {
        if let Some(Some(page)) = self.pages.get_mut((index >> PAGE_BITS) as usize) {
            page[(index & PAGE_MASK) as usize].version = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(index: u32, version: u32) -> Id {
        Id::new(index, NonZeroU32::new(version).unwrap())
    }

    #[test]
    fn values_are_found_by_index_and_version_across_pages() {
        let mut map = IdMap::<u32>::default();
        let far = id((5 * (PAGE_SIZE as u32)) + 3, 1);
        map.insert(id(0, 1), 10);
        map.insert(far, 20);

        assert_eq!(map.get(id(0, 1)), Some(10));
        assert_eq!(map.get(far), Some(20));
        assert_eq!(map.get(id(0, 2)), None, "another version of the index");
        assert_eq!(map.get(id(1, 1)), None, "an empty slot of an allocated page");
        assert_eq!(map.get(id(3 * (PAGE_SIZE as u32), 1)), None, "a page never allocated");

        map.insert(id(0, 2), 11);
        assert_eq!(map.get(id(0, 1)), None, "replaced by the index's new id");
        assert_eq!(map.get(id(0, 2)), Some(11));

        map.remove(0);
        map.remove(u32::MAX - 1);
        assert_eq!(map.get(id(0, 2)), None);
        assert_eq!(map.get(far), Some(20));
    }
}
