//! How changes reach the trackers logging them. Each cached move between
//! archetypes carries a [`Note`] naming the logs it writes to, so a move no
//! tracker cares about costs one comparison; each relation holds the logs of
//! its own edges. Without the `trackers` feature, all of these hold nothing
//! and nothing is logged.

#[cfg(not(feature = "trackers"))]
pub(crate) use off::{EdgeTrackers, Note, Trackers};
#[cfg(feature = "trackers")]
pub(crate) use on::{EdgeTrackers, Note, Trackers};

#[cfg(feature = "trackers")]
mod on {
    use std::{
        ptr::NonNull,
        sync::atomic::{AtomicU32, Ordering},
    };

    use crate::{
        db::archetype::{Archetype, ArchetypeId},
        id::Id,
        query::tracker::{Crossing, EdgeLog, TrackLog},
        utils::IdVec,
    };

    /// Which logs a move between archetypes writes to, worked out when the
    /// move is first taken: [`NONE`], [`UNKNOWN`] until then, or those of
    /// the list of [`Trackers`] at this index.
    pub(crate) struct Note(AtomicU32);

    const NONE: u32 = 0;
    const UNKNOWN: u32 = u32::MAX;

    impl Note {
        pub(crate) const fn unknown() -> Self {
            Self(AtomicU32::new(UNKNOWN))
        }

        /// Has the logs worked out again when the move is next taken.
        pub(crate) fn forget(&self) {
            self.0.store(UNKNOWN, Ordering::Relaxed);
        }

        #[inline(always)]
        fn is_none(&self) -> bool {
            self.0.load(Ordering::Relaxed) == NONE
        }
    }

    /// The log of every tracker of one database.
    pub(crate) struct Trackers {
        /// Each tracker's log, by tracker; `None` once it is untracked.
        logs: Vec<Option<Box<dyn TrackLog>>>,
        /// The trackers each noted move crosses, and how. The first list is
        /// empty, for moves noted [`NONE`].
        lists: Vec<Box<[(u32, Crossing)]>>,
    }

    impl Trackers {
        /// No trackers.
        pub(crate) fn new() -> Self {
            Self { logs: vec![], lists: vec![Box::new([])] }
        }

        /// Adds `log`, in the place of an untracked one if there is one, and
        /// returns its index. Every note is to be forgotten after.
        pub(crate) fn add(&mut self, log: Box<dyn TrackLog>) -> u32 {
            self.lists.truncate(1);
            add(&mut self.logs, log)
        }

        /// Removes the log at `index`. Every note is to be forgotten after.
        pub(crate) fn remove(&mut self, index: u32) {
            self.lists.truncate(1);
            self.logs[index as usize] = None;
        }

        /// The log at `index`, which has not been removed.
        pub(crate) fn log_mut(&mut self, index: u32) -> &mut dyn TrackLog {
            self.logs[index as usize].as_deref_mut().expect("the log is a live tracker's")
        }

        /// Logs the row at `row` of `from` moving to `to`. Called before the
        /// row moves, while its values are in place. `note` is the move's.
        #[inline(always)]
        pub(crate) fn moved(
            &mut self,
            note: &Note,
            archetypes: &IdVec<ArchetypeId, Archetype>,
            from: ArchetypeId,
            to: ArchetypeId,
            row: u32,
        ) {
            if !note.is_none() {
                self.log_move(note, archetypes, from, Some(to), row);
            }
        }

        /// Logs the id at `row` of `from` being deleted. Called before its row
        /// goes, while its values are in place.
        #[inline(always)]
        pub(crate) fn deleted(&mut self, archetypes: &IdVec<ArchetypeId, Archetype>, from: ArchetypeId, row: u32) {
            let note = &archetypes[from].deleted;
            if !note.is_none() {
                self.log_move(note, archetypes, from, None, row);
            }
        }

        /// Logs the rows of `to` from `first` on, whose ids were just created
        /// there. `note` is that of creating an id in `to`.
        #[inline(always)]
        pub(crate) fn created(&mut self, note: &Note, to: &Archetype, first: u32) {
            if !note.is_none() {
                self.log_created(note, to, first);
            }
        }

        /// Logs the row at `row` of `from` moving to `to`, or its id being
        /// deleted when `to` is `None`.
        #[cold]
        #[inline(never)]
        fn log_move(
            &mut self,
            note: &Note,
            archetypes: &IdVec<ArchetypeId, Archetype>,
            from: ArchetypeId,
            to: Option<ArchetypeId>,
            row: u32,
        ) {
            let before = &archetypes[from];
            let after = to.map(|to| &archetypes[to]);
            let list = self.list(note, Some((from, before)), after);
            for &(tracker, crossing) in &self.lists[list] {
                let Some(log) = &mut self.logs[tracker as usize] else {
                    continue;
                };
                match crossing {
                    Crossing::Enter => log.enter(&[before.data.id(row)]),
                    // SAFETY: `before` is the archetype `from`, here and in
                    // `list`, since archetypes are never replaced.
                    Crossing::Leave => unsafe { log.leave(from, before, row) },
                }
            }
        }

        #[cold]
        #[inline(never)]
        fn log_created(&mut self, note: &Note, to: &Archetype, first: u32) {
            let list = self.list(note, None, Some(to));
            for &(tracker, _) in &self.lists[list] {
                if let Some(log) = &mut self.logs[tracker as usize] {
                    log.enter(&to.ids()[first as usize..]);
                }
            }
        }

        /// The index in `lists` of the list of the move from `before` to
        /// `after`, whose note is `note`, worked out first if it is unknown.
        fn list(&mut self, note: &Note, before: Option<(ArchetypeId, &Archetype)>, after: Option<&Archetype>) -> usize {
            let known = note.0.load(Ordering::Relaxed);
            if known != UNKNOWN {
                return known as usize;
            }
            let list: Box<[_]> = (0..)
                .zip(&mut self.logs)
                .filter_map(|(tracker, log)| Some((tracker, log.as_mut()?.crossing(before, after)?)))
                .collect();
            if list.is_empty() {
                note.0.store(NONE, Ordering::Relaxed);
                return NONE as usize;
            }
            let index = u32::try_from(self.lists.len()).ok().filter(|&i| i != UNKNOWN);
            let index = index.expect("fewer than `u32::MAX` noted moves");
            self.lists.push(list);
            note.0.store(index, Ordering::Relaxed);
            index as usize
        }
    }

    /// The logs of the trackers of one relation's edges.
    pub(crate) struct EdgeTrackers {
        /// Each tracker's log, by tracker; `None` once it is untracked. The
        /// last is never `None`, so there are none when nothing is tracked.
        logs: Vec<Option<Box<dyn EdgeLog>>>,
    }

    impl EdgeTrackers {
        /// Whether edges can be tracked at all.
        pub(crate) const ENABLED: bool = true;

        /// No trackers.
        pub(crate) fn new() -> Self {
            Self { logs: vec![] }
        }

        /// Whether any tracker tracks the relation's edges.
        #[inline(always)]
        pub(crate) fn any(&self) -> bool {
            !self.logs.is_empty()
        }

        /// Adds `log`, in the place of an untracked one if there is one, and
        /// returns its index.
        pub(crate) fn add(&mut self, log: Box<dyn EdgeLog>) -> u32 {
            add(&mut self.logs, log)
        }

        /// Removes the log at `index`.
        pub(crate) fn remove(&mut self, index: u32) {
            self.logs[index as usize] = None;
            while let Some(None) = self.logs.last() {
                self.logs.pop();
            }
        }

        /// The log at `index`, which has not been removed.
        pub(crate) fn log_mut(&mut self, index: u32) -> &mut dyn EdgeLog {
            self.logs[index as usize].as_deref_mut().expect("the log is a live tracker's")
        }

        /// Logs that the edge from `source` to `target` was added.
        #[cold]
        #[inline(never)]
        pub(crate) fn added(&mut self, source: Id, target: Id) {
            for log in self.logs.iter_mut().flatten() {
                log.enter(source, target);
            }
        }

        /// Logs that `edge`, one of `source`'s, is about to be removed.
        ///
        /// # Safety
        /// `edge` is an edge of the relation, in place until this returns.
        #[cold]
        #[inline(never)]
        pub(crate) unsafe fn removed(&mut self, source: Id, edge: NonNull<u8>) {
            for log in self.logs.iter_mut().flatten() {
                // SAFETY: forwarded from the caller.
                unsafe { log.leave(source, edge) };
            }
        }
    }

    /// Puts `log` in the first free place of `logs`, or after the last, and
    /// returns its index.
    fn add<L: ?Sized>(logs: &mut Vec<Option<Box<L>>>, log: Box<L>) -> u32 {
        let index = logs.iter().position(Option::is_none).unwrap_or(logs.len());
        if index == logs.len() {
            logs.push(None);
        }
        logs[index] = Some(log);
        u32::try_from(index).expect("too many trackers")
    }
}

#[cfg(not(feature = "trackers"))]
mod off {
    use std::ptr::NonNull;

    use crate::{
        db::archetype::{Archetype, ArchetypeId},
        id::Id,
        utils::IdVec,
    };

    /// Nothing: no move writes to a log.
    pub(crate) struct Note;

    impl Note {
        #[inline(always)]
        pub(crate) const fn unknown() -> Self {
            Self
        }
    }

    /// Nothing: there are no trackers.
    pub(crate) struct Trackers;

    impl Trackers {
        pub(crate) fn new() -> Self {
            Self
        }

        #[inline(always)]
        pub(crate) fn moved(
            &mut self,
            _: &Note,
            _: &IdVec<ArchetypeId, Archetype>,
            _: ArchetypeId,
            _: ArchetypeId,
            _: u32,
        ) {
        }

        #[inline(always)]
        pub(crate) fn deleted(&mut self, _: &IdVec<ArchetypeId, Archetype>, _: ArchetypeId, _: u32) {}

        #[inline(always)]
        pub(crate) fn created(&mut self, _: &Note, _: &Archetype, _: u32) {}
    }

    /// Nothing: there are no trackers.
    pub(crate) struct EdgeTrackers;

    impl EdgeTrackers {
        pub(crate) const ENABLED: bool = false;

        #[inline(always)]
        pub(crate) fn new() -> Self {
            Self
        }

        #[inline(always)]
        pub(crate) fn any(&self) -> bool {
            false
        }

        #[inline(always)]
        pub(crate) fn added(&mut self, _: Id, _: Id) {}

        /// # Safety
        /// None: nothing is reached.
        #[inline(always)]
        pub(crate) unsafe fn removed(&mut self, _: Id, _: NonNull<u8>) {}
    }
}
