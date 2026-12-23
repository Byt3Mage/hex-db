use ahash::RandomState;
use hashbrown::HashTable;

/// An interned name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Symbol(u32);

impl Symbol {
    /// Stands for no symbol in packed syntax nodes.
    pub(crate) const NONE: Symbol = Symbol(u32::MAX);

    #[inline(always)]
    pub(crate) fn raw(self) -> u32 {
        self.0
    }

    #[inline(always)]
    pub(crate) fn from_raw(raw: u32) -> Self {
        Self(raw)
    }
}

/// Every name of a program, each stored once.
#[derive(Debug)]
pub struct Symbols {
    /// Every name, back to back.
    text: String,
    /// The start and end of each name in `text`, by symbol.
    spans: Vec<(u32, u32)>,
    /// Every symbol, found by its name. Each entry is hashed from its name
    /// with `hasher`.
    table: HashTable<Symbol>,
    hasher: RandomState,
}

impl Symbols {
    pub(crate) fn new() -> Self {
        Self {
            text: String::new(),
            spans: Vec::new(),
            table: HashTable::new(),
            hasher: RandomState::new(),
        }
    }

    /// The symbol of `name`, interned if new.
    pub(crate) fn intern(&mut self, name: &str) -> Symbol {
        let hash = self.hasher.hash_one(name);
        let (text, spans) = (&self.text, &self.spans);
        let get = |s: &Symbol| {
            let (start, end) = spans[s.0 as usize];
            &text[(start as usize)..(end as usize)]
        };
        if let Some(&s) = self.table.find(hash, |s| get(s) == name) {
            return s;
        }

        let symbol = Symbol(self.spans.len() as u32);
        let start = self.text.len() as u32;
        self.text.push_str(name);
        self.spans.push((start, self.text.len() as u32));
        let (text, spans, hasher) = (&self.text, &self.spans, &self.hasher);
        self.table.insert_unique(hash, symbol, |s| {
            let (start, end) = spans[s.0 as usize];
            hasher.hash_one(&text[(start as usize)..(end as usize)])
        });
        symbol
    }

    /// The symbol of `name`, if interned.
    pub fn find(&self, name: &str) -> Option<Symbol> {
        let hash = self.hasher.hash_one(name);
        self.table.find(hash, |&s| self.get(s) == name).copied()
    }

    /// The name of `symbol`.
    #[inline]
    pub fn get(&self, symbol: Symbol) -> &str {
        let (start, end) = self.spans[symbol.0 as usize];
        &self.text[(start as usize)..(end as usize)]
    }
}
