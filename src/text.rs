use std::{fmt, ops::Deref};

/// Text could not become a `Str`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum StrError {
    #[error("the text is {len} bytes, more than the {cap} a `Str<{cap}>` holds")]
    TooLong { len: usize, cap: usize },
    #[error("the text holds a NUL")]
    Nul,
}

/// UTF-8 text of at most `N` bytes, stored inline: the text, then zeros to
/// the end. The text doesn't hold NUL.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(transparent)]
pub struct Str<const N: usize>([u8; N]);

impl<const N: usize> Str<N> {
    /// The empty text.
    pub const EMPTY: Self = Self([0; N]);

    /// The text's length in bytes.
    #[inline]
    pub const fn len(&self) -> usize {
        let mut i = 0;
        while i < N && self.0[i] != 0 {
            i += 1;
        }
        i
    }

    #[inline]
    pub const fn is_empty(&self) -> bool {
        N == 0 || self.0[0] == 0
    }

    /// The text `text`, for constants: a text longer than `N` bytes, or
    /// holding a NUL, fails to compile in a `const`, and panics otherwise.
    pub const fn lit(text: &str) -> Self {
        let bytes = text.as_bytes();
        assert!(bytes.len() <= N, "the text is longer than its `Str` holds");
        let mut out = [0; N];
        let mut i = 0;
        while i < bytes.len() {
            assert!(bytes[i] != 0, "the text holds a NUL");
            out[i] = bytes[i];
            i += 1;
        }
        Self(out)
    }

    /// The text `args` formats, as [`format_str!`](crate::format_str)
    /// builds it.
    pub fn format(args: fmt::Arguments<'_>) -> Result<Self, StrError> {
        /// Copies what fits and counts every byte.
        struct Writer<const N: usize> {
            bytes: [u8; N],
            len: usize,
            nul: bool,
        }

        impl<const N: usize> fmt::Write for Writer<N> {
            fn write_str(&mut self, s: &str) -> fmt::Result {
                let end = self.len + s.len();
                if end <= N {
                    self.bytes[self.len..end].copy_from_slice(s.as_bytes());
                }
                self.nul |= s.as_bytes().contains(&0);
                self.len = end;
                Ok(())
            }
        }

        let mut w = Writer::<N> { bytes: [0; N], len: 0, nul: false };
        fmt::write(&mut w, args).expect("the writer never fails");
        if w.len > N {
            return Err(StrError::TooLong { len: w.len, cap: N });
        }
        if w.nul {
            return Err(StrError::Nul);
        }
        Ok(Self(w.bytes))
    }

    #[inline]
    pub fn as_str(&self) -> &str {
        // SAFETY: the bytes before the first zero are UTF-8: every `Str` is
        // built by `try_from`, `lit`, or `format`, which copy whole `&str`s,
        // and its bytes are written nowhere else.
        unsafe { std::str::from_utf8_unchecked(&self.0[..self.len()]) }
    }
}

impl<const N: usize> Default for Str<N> {
    #[inline]
    fn default() -> Self {
        Self::EMPTY
    }
}

impl<const N: usize> TryFrom<&str> for Str<N> {
    type Error = StrError;

    fn try_from(text: &str) -> Result<Self, StrError> {
        if text.len() > N {
            return Err(StrError::TooLong { len: text.len(), cap: N });
        }
        if text.as_bytes().contains(&0) {
            return Err(StrError::Nul);
        }
        let mut bytes = [0; N];
        bytes[..text.len()].copy_from_slice(text.as_bytes());
        Ok(Self(bytes))
    }
}

impl<const N: usize> Deref for Str<N> {
    type Target = str;

    #[inline]
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl<const N: usize> fmt::Debug for Str<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self.as_str(), f)
    }
}

impl<const N: usize> fmt::Display for Str<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_round_trips_and_text_that_does_not_fit_is_refused() {
        let s = Str::<8>::try_from("héllo").unwrap();
        assert_eq!((s.as_str(), s.len(), s.is_empty()), ("héllo", 6, false));

        let full = Str::<5>::try_from("abcde").unwrap();
        assert_eq!((full.as_str(), full.len()), ("abcde", 5));

        assert_eq!(Str::<8>::lit("abc").as_str(), "abc");
        assert_eq!(Str::<0>::EMPTY.as_str(), "");
        assert!(Str::<3>::default().is_empty());

        assert_eq!(Str::<4>::try_from("héllo"), Err(StrError::TooLong { len: 6, cap: 4 }));
        assert_eq!(Str::<8>::try_from("a\0b"), Err(StrError::Nul));

        assert_eq!(Str::<8>::format(format_args!("n{}", 42)).unwrap().as_str(), "n42");
        assert_eq!(Str::<2>::format(format_args!("{}", 1234)), Err(StrError::TooLong { len: 4, cap: 2 }));
        assert_eq!(Str::<8>::format(format_args!("{}", '\0')), Err(StrError::Nul));
    }
}
