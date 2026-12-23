/// Declares the set of two or more components `insert!` or `remove!`
/// (`$what`) names where it is called.
#[doc(hidden)]
#[macro_export]
macro_rules! __set {
    ($what:literal, $name:ident = ($($K:ty),+)) => {
        struct $name;

        const _: () = {
            $($crate::__member::<$K>();)+
            $crate::__distinct($what, <($($K,)+) as $crate::ComponentTuple>::KEYS);
        };

        // SAFETY: the id is that of `KEY`, whose components are
        // `Components::KEYS`.
        unsafe impl $crate::SetDef for $name {
            type Components = ($($K,)+);

            #[inline(always)]
            fn id() -> $crate::SetId {
                static SLOT: $crate::KeySlot = $crate::KeySlot::new();
                static KEY: $crate::SetKey =
                    $crate::SetKey::new(&SLOT, <($($K,)+) as $crate::ComponentTuple>::KEYS);
                $crate::__inventory::submit! { $crate::Declared::Set(&KEY) }
                KEY.id()
            }
        }
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __insert {
    // Normalizes each entry to `[Component, value]`.
    (@munch $call:tt [$($done:tt)*]) => {
        $crate::__insert!(@emit $call [$($done)*])
    };

    (@munch $call:tt [$($done:tt)*] $K:path { $($fields:tt)* } $(, $($rest:tt)*)?) => {
        $crate::__insert!(@munch $call [$($done)* [$K, { type __HexDbData = $K; __HexDbData { $($fields)* } }]] $($($rest)*)?)
    };

    (@munch $call:tt [$($done:tt)*] $K:path : $value:expr $(, $($rest:tt)*)?) => {
        $crate::__insert!(@munch $call [$($done)* [$K, $value]] $($($rest)*)?)
    };

    (@munch $call:tt [$($done:tt)*] $K:path $(, $($rest:tt)*)?) => {
        $crate::__insert!(@munch $call [$($done)* [$K, <$K as $crate::Tag>::VALUE]] $($($rest)*)?)
    };

    // One component is written alone; two or more as one set, declared here.
    (@emit $call:tt [[$K:path, $value:expr]]) => {
        $crate::__insert!(@call $call $K, $value)
    };

    (@emit $call:tt [$([$K:path, $value:expr])+]) => {{
        $crate::__set!("`insert!`", __HexDbSet = ($($K),+));
        $crate::__insert!(@call $call __HexDbSet, ($($value,)+))
    }};

    (@call (insert $db:expr) $K:path, $value:expr) => {
        $db.insert::<$K>($value)
    };

    (@call (write $db:expr, $id:expr) $K:path, $value:expr) => {
        $db.write::<$K>($id, $value)
    };
}

/// Creates an id holding the listed values, or writes them to an existing
/// id, adding the components it lacks:
///
/// - `insert!(db, { Price: 9.5, Discontinued })` creates an id.
/// - `insert!(db, id, { Price: 9.5, Discontinued })` writes to `id`.
///
/// A tag takes no value. A component declared with its own fields takes
/// them directly, as in `insert!(db, { Label { code: 7, tint: 2 } })`. Two or
/// more components are written as one set, declared at the call site.
#[macro_export]
macro_rules! insert {
    ($db:expr, { $($entries:tt)+ }) => {
        $crate::__insert!(@munch (insert $db) [] $($entries)+)
    };

    ($db:expr, $id:expr, { $($entries:tt)+ }) => {
        $crate::__insert!(@munch (write $db, $id) [] $($entries)+)
    };
}

/// Formats into a [`Str`](crate::Str), taking the arguments of `format!`:
/// `format_str!("goblin_{}", i)` gives `Result<Str<N>, StrError>`, with `N`
/// inferred, failing when the text is longer than `N` bytes or holds a NUL.
#[macro_export]
macro_rules! format_str {
    ($($arg:tt)*) => {
        $crate::Str::format(::core::format_args!($($arg)*))
    };
}

/// Removes the listed components from an id, ignoring any it lacks:
/// `remove!(db, id, { Price, Discontinued })`. Two or more components are
/// removed as one set, declared at the call site.
#[macro_export]
macro_rules! remove {
    ($db:expr, $id:expr, { $K:ty $(,)? }) => {
        $db.remove::<$K>($id)
    };

    ($db:expr, $id:expr, { $($K:ty),+ $(,)? }) => {{
        $crate::__set!("`remove!`", __HexDbSet = ($($K),+));
        $db.remove::<__HexDbSet>($id)
    }};
}

macro_rules! declare_id {
    ($name: ident, $prefix: expr) => {
        /// A dense id, never `u32::MAX`.
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[repr(transparent)]
        pub struct $name(#[doc(hidden)] $crate::utils::NonMaxU32);

        impl $name {
            #[allow(dead_code)]
            #[inline(always)]
            pub(crate) const fn new(n: $crate::utils::NonMaxU32) -> Self {
                Self(n)
            }

            #[allow(dead_code)]
            #[inline(always)]
            pub(crate) const fn from_raw(raw: u32) -> Option<Self> {
                match $crate::utils::NonMaxU32::new(raw) {
                    Some(val) => Some(Self(val)),
                    None => None,
                }
            }

            #[inline(always)]
            pub const fn raw(self) -> u32 {
                self.0.get()
            }

            #[allow(dead_code)]
            #[inline(always)]
            pub(crate) const fn nonmax(self) -> $crate::utils::NonMaxU32 {
                self.0
            }

            #[inline(always)]
            pub const fn index(self) -> usize {
                self.raw() as usize
            }
        }

        impl $crate::utils::DenseId for $name {
            #[inline(always)]
            fn from_index(index: usize) -> ::core::option::Option<Self> {
                match u32::try_from(index) {
                    Ok(raw) => Self::from_raw(raw),
                    Err(_) => None,
                }
            }

            #[inline(always)]
            fn index(self) -> usize {
                self.raw() as usize
            }
        }

        impl ::core::fmt::Display for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                write!(f, "{}#{}", $prefix, self.raw())
            }
        }

        impl ::core::fmt::Debug for $name {
            fn fmt(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                ::core::fmt::Display::fmt(self, f)
            }
        }
    };
}

pub(crate) use declare_id;
