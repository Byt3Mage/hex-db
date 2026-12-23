use std::{iter::FusedIterator, ops::Range};

use crate::{
    db::{ArchetypeId, Database},
    query::{Query, data::QueryData, filter::QueryFilter},
};

/// The items of a query's matched rows, in the order its runs visit them.
/// Made by [`QueryHandle::iter`](super::QueryHandle::iter) and
/// [`QueryHandle::iter_mut`](super::QueryHandle::iter_mut).
pub struct QueryIter<'q, 'w, D: QueryData, F: QueryFilter> {
    query: &'q Query<D, F>,
    db: &'w Database,
    /// The next matched archetype to visit, by its position in the order.
    next: usize,
    /// The archetype being visited: its fetch, and its rows not yet reached.
    current: Option<(D::Fetch, Range<usize>)>,
}

impl<'q, 'w, D: QueryData, F: QueryFilter> QueryIter<'q, 'w, D, F> {
    /// The items of `query`'s matched rows in `db`.
    ///
    /// # Safety
    /// `query` was updated against `db`, the caller holds the access `D`
    /// reports for `'w`, and keeps an item past the production of the next
    /// only when items of different rows may coexist: `D` only reads, or
    /// passes [`access::check_items`](super::access::check_items).
    #[inline]
    pub(crate) unsafe fn new(query: &'q Query<D, F>, db: &'w Database) -> Self {
        Self { query, db, next: 0, current: None }
    }

    /// The matched archetype at `position` in the order runs visit.
    #[inline(always)]
    fn archetype(&self, position: usize) -> Option<(ArchetypeId, D::State)> {
        let slot = if F::ORDERED { self.query.order.get(position)?.1 as usize } else { position };
        self.query.matched.get(slot).copied()
    }

    /// The fetch and rows of the next matched archetype with rows, moving
    /// past it.
    #[inline(always)]
    fn open_next(&mut self) -> Option<(D::Fetch, Range<usize>)> {
        loop {
            let (id, state) = self.archetype(self.next)?;
            self.next += 1;
            let archetype = &self.db.archetypes[id];
            let len = archetype.num_rows() as usize;
            if len > 0 {
                // SAFETY: `state` was resolved for this archetype, of the
                // database the query was updated against.
                let fetch = unsafe { D::fetch(state, self.db, archetype) };
                return Some((fetch, 0..len));
            }
        }
    }
}

impl<'w, D: QueryData, F: QueryFilter> Iterator for QueryIter<'_, 'w, D, F> {
    type Item = D::Value<'w>;

    #[inline]
    fn next(&mut self) -> Option<D::Value<'w>> {
        loop {
            if let Some((fetch, rows)) = &mut self.current {
                for row in rows.by_ref() {
                    // SAFETY:
                    // - `row` is a row of the archetype `fetch` was built
                    //   for, which is unchanged while `'w` lasts.
                    // - the caller of `new` holds `D`'s access, and keeps
                    //   items only where they may coexist.
                    if let Some(value) = unsafe { D::fetch_row(fetch, row) } {
                        return Some(value);
                    }
                }
            }
            self.current = Some(self.open_next()?);
        }
    }

    /// The rows not yet reached, counted when asked.
    fn size_hint(&self) -> (usize, Option<usize>) {
        let mut rows = self.current.as_ref().map_or(0, |(_, rows)| rows.len());
        let mut position = self.next;
        while let Some((id, _)) = self.archetype(position) {
            rows += self.db.archetypes[id].num_rows() as usize;
            position += 1;
        }
        (0, Some(rows))
    }

    /// Visits the rest of the rows archetype by archetype, each in a loop of
    /// its own over its rows, instead of returning to [`next`](Self::next)
    /// between rows. [`each`](crate::QueryHandle::each),
    /// [`for_each`](Iterator::for_each), and most consuming adapters run
    /// through it.
    #[inline]
    fn fold<B, G>(mut self, init: B, mut g: G) -> B
    where
        G: FnMut(B, D::Value<'w>) -> B,
    {
        let mut acc = init;
        let mut current = self.current.take();
        while let Some((mut fetch, rows)) = current.or_else(|| self.open_next()) {
            for row in rows {
                // SAFETY: as in `next`.
                if let Some(value) = unsafe { D::fetch_row(&mut fetch, row) } {
                    acc = g(acc, value);
                }
            }
            current = None;
        }
        acc
    }
}

impl<D: QueryData, F: QueryFilter> FusedIterator for QueryIter<'_, '_, D, F> {}
