use crate::{
    Span,
    symbols::{Symbol, Symbols},
};

/// A range of items in one of a program's arenas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Slice {
    pub start: u32,
    pub len: u32,
}

impl Slice {
    #[inline(always)]
    fn range(self) -> std::ops::Range<usize> {
        (self.start as usize)..((self.start + self.len) as usize)
    }
}

/// A path, interned: equal paths have equal ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PathId(pub(crate) u32);

/// A value in the program's value arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ValueId(pub(crate) u32);

/// A type in the program's type arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeId(pub(crate) u32);

/// A string in the program's string arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StrId(pub(crate) Slice);

/// An arithmetic operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Op {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
}

/// A primitive numeric type, the target of `as`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NumTy {
    U8,
    U16,
    U32,
    U64,
    U128,
    Usize,
    I8,
    I16,
    I32,
    I64,
    I128,
    Isize,
    F32,
    F64,
}

impl NumTy {
    /// The type named `name`, if it is a primitive numeric type.
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "u8" => Self::U8,
            "u16" => Self::U16,
            "u32" => Self::U32,
            "u64" => Self::U64,
            "u128" => Self::U128,
            "usize" => Self::Usize,
            "i8" => Self::I8,
            "i16" => Self::I16,
            "i32" => Self::I32,
            "i64" => Self::I64,
            "i128" => Self::I128,
            "isize" => Self::Isize,
            "f32" => Self::F32,
            "f64" => Self::F64,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::U128 => "u128",
            Self::Usize => "usize",
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::I128 => "i128",
            Self::Isize => "isize",
            Self::F32 => "f32",
            Self::F64 => "f64",
        }
    }
}

/// A value, as written: literals keep their text, and arithmetic stays an
/// expression, typed by whoever consumes it. Loop variables have been
/// replaced by integer literals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Value {
    /// An integer literal's text, suffix included.
    Int(StrId),
    /// A float literal's text, suffix included.
    Float(StrId),
    Bool(bool),
    /// A string's contents, escapes resolved and every hole that holds a
    /// constant filled in.
    Str(StrId),
    /// A string with holes that show template parameters, which are filled
    /// in when the template is instantiated: its pieces, in order. Holes
    /// showing constants are already part of its text pieces.
    Format(Slice),
    /// `{ name: value, .. }`: fields in written order.
    Struct(Slice),
    /// `[value, ..]`: items.
    Array(Slice),
    /// A path that names no record in scope, such as an enum variant.
    Path(PathId),
    /// `path(value, ..)`, such as a tuple variant: the path and its items.
    Tuple(PathId, Slice),
    /// `path { name: value, .. }`, such as a struct variant: the path and
    /// its fields.
    Named(PathId, Slice),
    /// A record of the same unit.
    Record(u32),
    /// A parameter of the template whose unit holds the value.
    Param(u32),
    Neg(ValueId),
    Bin(Op, ValueId, ValueId),
    Cast(ValueId, NumTy),
}

/// One piece of a string with holes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Piece {
    /// Text, escapes resolved.
    Text(StrId),
    /// A hole showing `value`, a `Param`, formatted by `spec`, the part of
    /// the hole after its `:` as written (empty when there is none).
    Hole { value: ValueId, spec: StrId },
}

/// A template parameter's type, as written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Type {
    /// A path with its arguments, such as `Vec3` or `Str<24>`.
    Path(PathId, Slice),
    /// `[T; N]`.
    Array(TypeId, u64),
    /// `(T, ..)`: the element types, as a slice of the type list.
    Tuple(Slice),
}

/// One argument of a type path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeArg {
    Type(TypeId),
    Int(u64),
}

/// A record's name, with its index when declared in a loop as `name[i]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Name {
    pub symbol: Symbol,
    pub index: Option<i128>,
}

/// One resolved entry of a record.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Entry {
    /// A component or table row, with its value, or `None` for a bare path:
    /// a tag, or the default value.
    Set {
        path: PathId,
        value: Option<ValueId>,
        span: Span,
    },
    /// An edge from the record to `target`, a `Record` or `Param` value.
    Edge {
        rel: PathId,
        target: ValueId,
        payload: Option<ValueId>,
        span: Span,
    },
    /// A spread of `template`, a template of another blueprint, with its
    /// arguments in order: applied to the record when it is created.
    Apply {
        template: PathId,
        args: Slice,
        span: Span,
    },
    /// `!path` where what it removes is only known when the record is
    /// created: after an `Apply`, or at a template's root.
    Remove { path: PathId, span: Span },
    /// `!rel(target)`, where `Remove` is.
    RemoveEdge {
        rel: PathId,
        target: ValueId,
        span: Span,
    },
}

/// One record: its name, its parent (what `super` named inside it), and
/// its entries, in the order they apply. Each `Apply` starts a segment, and
/// the entries before the first one are the record's base. Within a
/// segment, overrides and removals of what it set itself are resolved:
/// it holds its `Apply`, if any, then its removals, then one set per path,
/// then one edge per relation and target, each in the order first written.
/// A base holds removals only at a template's root. Records are numbered in
/// pre-order, so a record's descendants, spread ones included, follow it in
/// one run.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Record {
    pub name: Option<Name>,
    pub parent: Option<u32>,
    pub entries: Slice,
    pub span: Span,
}

/// A set of records that refer to each other by index: the main source's
/// top-level records, or one template's.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Unit {
    pub records: Vec<Record>,
    pub entries: Vec<Entry>,
    /// The records declared with a name, in declaration order.
    pub names: Vec<(Name, u32)>,
    /// The spreads of this blueprint's own templates that were inlined,
    /// each the template's name and where the spread is written.
    pub spreads: Vec<(Symbol, Span)>,
}

impl Unit {
    /// `record`'s entries.
    #[inline]
    pub fn entries(&self, record: u32) -> &[Entry] {
        &self.entries[self.records[record as usize].entries.range()]
    }
}

/// One template parameter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Param {
    pub name: Symbol,
    pub ty: TypeId,
    pub default: Option<ValueId>,
    pub span: Span,
}

/// A template of the main source, lowered on its own: record 0 of its unit
/// is its root, and `Param` values stand for its parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct Template {
    pub name: Symbol,
    pub params: Vec<Param>,
    pub unit: Unit,
    pub span: Span,
}

/// A visibility, as written before `mod` or `use`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vis {
    Private,
    Pub,
    /// `pub(crate)`.
    Crate,
    /// `pub(self)`.
    SelfMod,
    /// `pub(super)`.
    Super,
    /// `pub(in path)`.
    In(PathId),
}

/// The blueprint's module, `vis mod name;`, which holds what the blueprint
/// declares.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Module {
    pub vis: Vis,
    pub name: Symbol,
    /// The whole header.
    pub span: Span,
    /// The module's name in the header.
    pub name_span: Span,
}

/// A `use` declaration, as Rust reads it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UseItem {
    pub vis: Vis,
    /// Whether the tree starts with `::`.
    pub leading_colon: bool,
    pub tree: UseTreeId,
    pub span: Span,
}

/// A use tree in the program's use tree arena.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct UseTreeId(pub(crate) u32);

/// One level of a use tree.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UseTree {
    /// `segment::rest`.
    Path {
        segment: Symbol,
        span: Span,
        rest: UseTreeId,
    },
    /// `name`, or `name as rename`.
    Name {
        name: Symbol,
        span: Span,
        rename: Option<(Symbol, Span)>,
    },
    /// `*`.
    Glob { span: Span },
    /// `{ trees }`: the trees, as a slice of the use tree lists.
    Group { items: Slice },
}

/// A compiled source: its records, its templates, and the arenas they
/// refer to.
#[derive(Debug)]
pub struct Program {
    pub symbols: Symbols,
    pub module: Module,
    pub uses: Vec<UseItem>,
    /// The main source's top-level records, with every spread inlined.
    pub main: Unit,
    pub templates: Vec<Template>,
    pub(crate) values: Vec<Value>,
    pub(crate) value_spans: Vec<Span>,
    /// Items of arrays and tuples.
    pub(crate) items: Vec<ValueId>,
    /// Fields of structs and struct variants.
    pub(crate) fields: Vec<(Symbol, ValueId)>,
    /// Pieces of strings with holes.
    pub(crate) pieces: Vec<Piece>,
    pub(crate) use_trees: Vec<UseTree>,
    /// The trees of use tree groups.
    pub(crate) use_lists: Vec<UseTreeId>,
    /// Segments of every path, by `paths`.
    pub(crate) segments: Vec<Symbol>,
    pub(crate) paths: Vec<Slice>,
    pub(crate) strings: String,
    pub(crate) types: Vec<Type>,
    pub(crate) type_args: Vec<TypeArg>,
    pub(crate) type_list: Vec<TypeId>,
}

impl Program {
    /// The name of `symbol`.
    #[inline]
    pub fn name(&self, symbol: Symbol) -> &str {
        self.symbols.get(symbol)
    }

    /// The segments of `path`.
    #[inline]
    pub fn path(&self, path: PathId) -> &[Symbol] {
        &self.segments[self.paths[path.0 as usize].range()]
    }

    /// `path`, its segments joined by `::`.
    pub fn path_text(&self, path: PathId) -> String {
        let mut text = String::new();
        for (i, &s) in self.path(path).iter().enumerate() {
            if i > 0 {
                text.push_str("::");
            }
            text.push_str(self.name(s));
        }
        text
    }

    #[inline]
    pub fn value(&self, value: ValueId) -> Value {
        self.values[value.0 as usize]
    }

    /// Where `value` was written.
    #[inline]
    pub fn value_span(&self, value: ValueId) -> Span {
        self.value_spans[value.0 as usize]
    }

    #[inline]
    pub fn items(&self, slice: Slice) -> &[ValueId] {
        &self.items[slice.range()]
    }

    #[inline]
    pub fn fields(&self, slice: Slice) -> &[(Symbol, ValueId)] {
        &self.fields[slice.range()]
    }

    #[inline]
    pub fn use_tree(&self, tree: UseTreeId) -> UseTree {
        self.use_trees[tree.0 as usize]
    }

    #[inline]
    pub fn use_list(&self, slice: Slice) -> &[UseTreeId] {
        &self.use_lists[slice.range()]
    }

    #[inline]
    pub fn pieces(&self, slice: Slice) -> &[Piece] {
        &self.pieces[slice.range()]
    }

    #[inline]
    pub fn str(&self, id: StrId) -> &str {
        &self.strings[id.0.range()]
    }

    #[inline]
    pub fn ty(&self, ty: TypeId) -> Type {
        self.types[ty.0 as usize]
    }

    #[inline]
    pub fn type_args(&self, slice: Slice) -> &[TypeArg] {
        &self.type_args[slice.range()]
    }

    #[inline]
    pub fn type_list(&self, slice: Slice) -> &[TypeId] {
        &self.type_list[slice.range()]
    }

    /// The template named `name` in the main source.
    pub fn template(&self, name: &str) -> Option<&Template> {
        let symbol = self.symbols.find(name)?;
        self.templates.iter().find(|t| t.name == symbol)
    }
}
