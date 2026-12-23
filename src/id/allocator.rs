use std::{
    num::NonZeroU32,
    sync::atomic::{AtomicU64, Ordering},
};

use crate::{db::ArchetypeId, id::Id};

/// The id is not alive: it was never created, or it was deleted.
#[derive(thiserror::Error, Debug, Clone, Copy, PartialEq, Eq)]
#[error("{0} is not alive")]
pub struct NotAlive(pub Id);

#[derive(thiserror::Error, Debug, Clone, Copy, PartialEq, Eq)]
#[error("every id is in use")]
pub struct IdsExhausted;

/// Where a live id's row is.
#[derive(Debug, Clone, Copy)]
pub(crate) struct IdRecord {
    pub(crate) archetype: ArchetypeId,
    pub(crate) row: u32,
}

bitflags::bitflags! {
    /// Facts about a live id that operations on it must act on.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(crate) struct EntryFlags: u8 {
        /// The id was put into a declared table since it was created. It
        /// may hold no row in any table.
        const IN_TABLES = 1;
        /// The id was made the target of an edge in a relation that is not
        /// symmetric since it was created. It may have no incoming edges.
        /// Edges from an id are known from its archetype instead.
        const TARGET = 2;
    }
}

/// The slot of one id index.
#[derive(Debug, Clone, Copy)]
struct Entry {
    /// The version of the id that holds, or last held, this index. Bumped
    /// when the id dies, so no handle to a dead id matches a later one.
    version: NonZeroU32,
    /// The archetype of the live id's row, or `None` while the index is free.
    archetype: Option<ArchetypeId>,
    row: u32,
    /// Empty while the index is free.
    flags: EntryFlags,
}

const _: () = assert!(size_of::<Entry>() == 16);

/// The number of id indices: every index is below `u32::MAX`, so the number
/// of entries, and every count of ids, fits in a `u32`.
const INDICES: usize = u32::MAX as usize;

/// Live ids by index. An id is live when its index's entry has its version
/// and an archetype. Free indices are kept in `free`, most recently freed
/// last, and reused before new ones are created. There are at most
/// `INDICES` entries.
///
/// Ids can be reserved through a shared reference. The `n`th reservation
/// since the last `settle` takes the `n`th free index from the top of
/// `free`, then fresh indices from `entries.len()`. A reserved id is not
/// live until `settle`, which returns the allocator as [`Settled`], with no
/// id reserved: only `Settled` creates, takes, or kills ids, which changes
/// `free` and `entries`, so no reservation ever names an index it doesn't
/// become.
pub(crate) struct IdAllocator {
    entries: Vec<Entry>,
    free: Vec<u32>,
    /// Ids reserved since the last `settle`.
    reserved: AtomicU64,
}

impl IdAllocator {
    pub(crate) fn new() -> Self {
        Self { entries: vec![], free: vec![], reserved: AtomicU64::new(0) }
    }

    /// The entry of `id`, if `id` is live.
    #[inline(always)]
    fn entry(&self, id: Id) -> Option<&Entry> {
        self.entries.get(id.index as usize).filter(|e| (e.version == id.version) && e.archetype.is_some())
    }

    /// Where `id`'s row is.
    #[inline(always)]
    pub(crate) fn row(&self, id: Id) -> Result<IdRecord, NotAlive> {
        match self.entry(id) {
            Some(&Entry { archetype: Some(archetype), row, .. }) => Ok(IdRecord { archetype, row }),
            _ => Err(NotAlive(id)),
        }
    }

    /// Records that the live `id`'s row is at `r`.
    #[inline]
    pub(crate) fn set_location(&mut self, id: Id, r: IdRecord) {
        debug_assert!(self.is_alive(id), "set_location on dead id {id}");
        let entry = &mut self.entries[id.index as usize];
        entry.archetype = Some(r.archetype);
        entry.row = r.row;
    }

    /// Where `id`'s row is, and its flags.
    #[inline(always)]
    pub(crate) fn row_and_flags(&self, id: Id) -> Result<(IdRecord, EntryFlags), NotAlive> {
        match self.entry(id) {
            Some(&Entry { archetype: Some(archetype), row, flags, .. }) => Ok((IdRecord { archetype, row }, flags)),
            _ => Err(NotAlive(id)),
        }
    }

    /// Adds `flags` to the live `id`'s flags.
    #[inline]
    pub(crate) fn mark(&mut self, id: Id, flags: EntryFlags) -> Result<(), NotAlive> {
        let entry = self
            .entries
            .get_mut(id.index as usize)
            .filter(|e| (e.version == id.version) && e.archetype.is_some())
            .ok_or(NotAlive(id))?;
        entry.flags |= flags;
        Ok(())
    }

    /// Checks if the [Id] is alive
    #[inline]
    pub fn is_alive(&self, id: Id) -> bool {
        self.entry(id).is_some()
    }

    /// Fails unless `n` more ids can be allocated. No ids are reserved.
    pub(crate) fn ensure_available(&self, n: u32) -> Result<(), IdsExhausted> {
        let available = self.free.len() + (INDICES - self.entries.len());
        if (n as usize) <= available { Ok(()) } else { Err(IdsExhausted) }
    }

    /// Reserves an id that becomes live at the next `settle`.
    pub(crate) fn reserve(&self) -> Result<Id, IdsExhausted> {
        let n = self.reserved.fetch_add(1, Ordering::Relaxed) as usize;

        match self.free.len().checked_sub(n + 1) {
            Some(i) => {
                let index = self.free[i];
                Ok(Id::new(index, self.entries[index as usize].version))
            }
            None => {
                let index = self.entries.len() + (n - self.free.len());
                if index >= INDICES {
                    return Err(IdsExhausted);
                }
                Ok(Id::new(index as u32, NonZeroU32::MIN))
            }
        }
    }

    /// Makes every reserved id live, with the row `f` creates for it, and
    /// returns the allocator with no id reserved. Reservations past the last
    /// index were refused and create nothing.
    #[inline(always)]
    pub(crate) fn settle(&mut self, f: impl FnMut(Id) -> IdRecord) -> Settled<'_> {
        if *self.reserved.get_mut() != 0 {
            self.settle_reserved(f);
        }
        Settled(self)
    }

    /// Makes every reserved id live, with the row `f` creates for it.
    #[cold]
    #[inline(never)]
    fn settle_reserved(&mut self, mut f: impl FnMut(Id) -> IdRecord) {
        let n = std::mem::take(self.reserved.get_mut()) as usize;
        let from_free = n.min(self.free.len());

        for index in self.free.drain((self.free.len() - from_free)..) {
            let entry = &mut self.entries[index as usize];
            let r = f(Id::new(index, entry.version));
            entry.archetype = Some(r.archetype);
            entry.row = r.row;
        }

        let start = self.entries.len();
        let end = (start + (n - from_free)).min(INDICES);

        for index in start..end {
            let id = Id::new(index as u32, NonZeroU32::MIN);
            let r = f(id);
            self.entries.push(Entry {
                version: id.version,
                archetype: Some(r.archetype),
                row: r.row,
                flags: EntryFlags::empty(),
            });
        }
    }

    /// Makes `id`, taken and not yet placed, live with its row at `r`.
    #[inline]
    pub(crate) fn place(&mut self, id: Id, r: IdRecord) {
        let entry = &mut self.entries[id.index as usize];
        debug_assert!(
            (entry.version == id.version) && entry.archetype.is_none(),
            "place on an id that was not taken: {id}"
        );
        entry.archetype = Some(r.archetype);
        entry.row = r.row;
    }

    #[inline]
    pub fn num_live(&self) -> u32 {
        (self.entries.len() - self.free.len()) as u32
    }
}

/// The allocator with no id reserved, as [`IdAllocator::settle`] returns
/// it: the only way to create, take, or kill ids.
pub(crate) struct Settled<'a>(&'a mut IdAllocator);

impl std::ops::Deref for Settled<'_> {
    type Target = IdAllocator;

    #[inline(always)]
    fn deref(&self) -> &IdAllocator {
        self.0
    }
}

impl Settled<'_> {
    /// Takes one id per slot of `out`, storing it there: free indices first,
    /// most recently freed first, then fresh ones. A taken id is neither live
    /// nor free until `place` gives it a row, and every taken id is placed
    /// before anything else uses the allocator.
    pub(crate) fn take(&mut self, out: &mut [Id]) -> Result<(), IdsExhausted> {
        let n = u32::try_from(out.len()).map_err(|_| IdsExhausted)?;
        self.ensure_available(n)?;
        let ids = &mut *self.0;
        for slot in out {
            *slot = match ids.free.pop() {
                Some(index) => Id::new(index, ids.entries[index as usize].version),
                None => {
                    let id = Id::new(ids.entries.len() as u32, NonZeroU32::MIN);
                    ids.entries.push(Entry {
                        version: id.version,
                        archetype: None,
                        row: 0,
                        flags: EntryFlags::empty(),
                    });
                    id
                }
            };
        }
        Ok(())
    }

    /// Allocates a live id whose row `f` creates.
    pub(crate) fn new_id(&mut self, f: impl FnOnce(Id) -> IdRecord) -> Result<Id, IdsExhausted> {
        let ids = &mut *self.0;
        if let Some(&index) = ids.free.last() {
            let entry = &mut ids.entries[index as usize];
            let id = Id::new(index, entry.version);
            let r = f(id);
            entry.archetype = Some(r.archetype);
            entry.row = r.row;
            ids.free.pop();
            return Ok(id);
        }

        if ids.entries.len() >= INDICES {
            return Err(IdsExhausted);
        }
        let id = Id::new(ids.entries.len() as u32, NonZeroU32::MIN);
        let r = f(id);
        ids.entries.push(Entry {
            version: id.version,
            archetype: Some(r.archetype),
            row: r.row,
            flags: EntryFlags::empty(),
        });
        Ok(id)
    }

    /// Kills `id`, returning where its row was and its flags.
    pub(crate) fn remove_id(&mut self, id: Id) -> Result<(IdRecord, EntryFlags), NotAlive> {
        let ids = &mut *self.0;
        let entry = ids.entries.get_mut(id.index as usize).filter(|e| e.version == id.version).ok_or(NotAlive(id))?;
        let archetype = entry.archetype.take().ok_or(NotAlive(id))?;
        let flags = std::mem::replace(&mut entry.flags, EntryFlags::empty());
        entry.version = id.next_version();
        ids.free.push(id.index);
        Ok((IdRecord { archetype, row: entry.row }, flags))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn record(row: u32) -> IdRecord {
        IdRecord { archetype: ArchetypeId::from_raw(0).unwrap(), row }
    }

    /// The allocator, which has no id reserved.
    fn settled(ids: &mut IdAllocator) -> Settled<'_> {
        ids.settle(|id| panic!("{id} was reserved"))
    }

    #[test]
    fn ids_resolve_under_mixed_operations() {
        let mut ids = IdAllocator::new();
        let mut live: HashMap<Id, u32> = HashMap::new();
        let mut dead: Vec<Id> = Vec::new();
        let mut rng = 0x2545_F491_4F6C_DD1D_u64;
        let mut next_row = 0;

        for _ in 0..4_000 {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;

            let keys: Vec<Id> = live.keys().copied().collect();
            let pick = keys.get(((rng >> 32) as usize) % keys.len().max(1)).copied();

            match rng % 3 {
                0 => {
                    next_row += 1;
                    let id = settled(&mut ids).new_id(|_| record(next_row)).unwrap();
                    assert!(!live.contains_key(&id));
                    live.insert(id, next_row);
                }
                1 => {
                    if let Some(id) = pick {
                        assert_eq!(settled(&mut ids).remove_id(id).unwrap().0.row, live[&id]);
                        assert!(settled(&mut ids).remove_id(id).is_err());
                        live.remove(&id);
                        dead.push(id);
                    }
                }
                _ => {
                    if let Some(id) = pick {
                        next_row += 1;
                        ids.set_location(id, record(next_row));
                        live.insert(id, next_row);
                    }
                }
            }

            for (&id, &row) in &live {
                assert_eq!(ids.row(id).unwrap().row, row);
            }
            for &id in &dead {
                assert!(ids.row(id).is_err());
                assert!(!ids.is_alive(id));
            }
            assert_eq!(ids.num_live() as usize, live.len());
        }
    }

    #[test]
    fn reserved_ids_take_free_then_fresh_indices() {
        let mut ids = IdAllocator::new();
        let a = settled(&mut ids).new_id(|_| record(0)).unwrap();
        let b = settled(&mut ids).new_id(|_| record(1)).unwrap();
        settled(&mut ids).remove_id(a).unwrap();
        settled(&mut ids).remove_id(b).unwrap();

        let reserved: Vec<Id> = (0..4).map(|_| ids.reserve().unwrap()).collect();
        assert_eq!(reserved[0], Id::new(b.index, b.next_version()));
        assert_eq!(reserved[1], Id::new(a.index, a.next_version()));
        assert_eq!((reserved[2].index, reserved[3].index), (2, 3));
        assert!(reserved.iter().all(|&id| !ids.is_alive(id)));

        let mut placed = vec![];
        let mut row = 10;
        ids.settle(|id| {
            placed.push(id);
            row += 1;
            record(row)
        });
        let mut expected = reserved.clone();
        expected.sort();
        placed.sort();
        assert_eq!(placed, expected);
        assert!(reserved.iter().all(|&id| ids.is_alive(id)));
        assert_eq!(ids.num_live(), 4);
        assert_eq!(settled(&mut ids).new_id(|_| record(20)).unwrap().index, 4);
    }

    #[test]
    fn taken_ids_take_free_then_fresh_indices_and_live_once_placed() {
        let mut ids = IdAllocator::new();
        let a = settled(&mut ids).new_id(|_| record(0)).unwrap();
        settled(&mut ids).remove_id(a).unwrap();

        let mut taken = [Id::new(0, NonZeroU32::MIN); 3];
        settled(&mut ids).take(&mut taken).unwrap();
        assert_eq!(taken[0], Id::new(a.index, a.next_version()));
        assert_eq!((taken[1].index, taken[2].index), (1, 2));
        assert!(taken.iter().all(|&id| !ids.is_alive(id)));

        for (row, &id) in taken.iter().enumerate() {
            ids.place(id, record(row as u32));
        }
        assert!(taken.iter().all(|&id| ids.is_alive(id)));
        assert_eq!(ids.row(taken[2]).unwrap().row, 2);
        assert_eq!(ids.num_live(), 3);
        assert_eq!(settled(&mut ids).new_id(|_| record(9)).unwrap().index, 3);
    }

    /// Every way of creating, taking, or killing ids goes through `settle`,
    /// so a reserved id becomes live with the index it was given, even when
    /// another id dies in the same step.
    #[test]
    fn reserved_ids_keep_their_index_when_another_id_dies() {
        let mut ids = IdAllocator::new();
        let a = settled(&mut ids).new_id(|_| record(0)).unwrap();
        let b = settled(&mut ids).new_id(|_| record(1)).unwrap();
        settled(&mut ids).remove_id(a).unwrap();

        let reserved = ids.reserve().unwrap();
        assert_eq!(reserved.index, a.index);

        ids.settle(|_| record(2)).remove_id(b).unwrap();
        assert!(ids.is_alive(reserved));
        assert!(!ids.is_alive(b));
        assert_eq!(ids.row(reserved).unwrap().row, 2);
    }
}
