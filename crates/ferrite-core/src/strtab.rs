//! String tables as one string: a list's items, each ended by a NUL, in flash instead of a table of 8-byte slices.
//! Read with a plain byte loop (core's `char` splitting is generic code that lands in fast flash).

/// The items of a NUL-ended list, in order.
#[derive(Clone)]
pub struct Iter(&'static str);

impl Iterator for Iter {
    type Item = &'static str;

    fn next(&mut self) -> Option<&'static str> {
        let n = self.0.as_bytes().iter().position(|&c| c == 0)?;
        let item = self.0.get(..n)?;
        self.0 = self.0.get(n + 1..)?;
        Some(item)
    }
}

/// A NUL-ended list's items.
pub fn items(list: &'static str) -> Iter {
    Iter(list)
}

/// Item `i` of a NUL-ended list (None past the end).
#[inline(never)]
pub fn nth(list: &'static str, i: usize) -> Option<&'static str> {
    items(list).nth(i)
}

/// `s` before and after the first `sep`, as `str::split_once`: that one brings in core's general substring search
/// (over 1 KB of flash) for separators of a byte or two.
#[inline(never)]
pub fn cut<'a>(s: &'a str, sep: &str) -> Option<(&'a str, &'a str)> {
    let i = s.as_bytes().windows(sep.len().max(1)).position(|w| w == sep.as_bytes())?;
    Some((s.get(..i)?, s.get(i + sep.len()..)?))
}

/// `b` as text if it is UTF-8, as `core::str::from_utf8` (which takes 0.6 KB of flash, a 256-byte table in it, to
/// be quick on long texts; ours are a line at most).
#[inline(never)]
pub fn utf8(b: &[u8]) -> Option<&str> {
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        let n = c.leading_ones() as usize; // 0: ASCII; 2 to 4: a sequence's bytes; 1: a stray continuation
        i += 1;
        if n == 0 {
            continue;
        }
        if n == 1 || n > 4 {
            return None;
        }
        let mut v = c as u32 & (0x7F >> n);
        for _ in 1..n {
            let &k = b.get(i).filter(|&&k| k & 0xC0 == 0x80)?;
            v = v << 6 | (k & 0x3F) as u32;
            i += 1;
        }
        // not in fewer bytes than it was given in, no surrogate, nothing past U+10FFFF
        if v < [0x80, 0x800, 0x1_0000][n - 2] || char::from_u32(v).is_none() {
            return None;
        }
    }
    // SAFETY: the loop walked the whole slice as well-formed UTF-8 (the test compares it with core's check).
    Some(unsafe { core::str::from_utf8_unchecked(b) })
}

/// A list of names (a setting's values): one NUL-ended string, read by number.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct List(pub &'static str);

impl List {
    /// How many items (counted when built where it is used in a `const`).
    pub const fn len(self) -> usize {
        let b = self.0.as_bytes();
        let (mut i, mut n) = (0, 0);
        while i < b.len() {
            n += (b[i] == 0) as usize;
            i += 1;
        }
        n
    }

    pub const fn is_empty(self) -> bool {
        self.0.is_empty()
    }

    pub fn get(self, i: usize) -> Option<&'static str> {
        nth(self.0, i)
    }

    /// Item `i` ("" past the end).
    pub fn at(self, i: usize) -> &'static str {
        self.get(i).unwrap_or("")
    }

    pub fn iter(self) -> Iter {
        items(self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_by_number() {
        let l = "\0News\0Sport\0";
        assert_eq!((nth(l, 0), nth(l, 1), nth(l, 2), nth(l, 3)), (Some(""), Some("News"), Some("Sport"), None));
        assert_eq!(items(l).count(), 3);
        let l = List("Off\0On\0");
        assert_eq!((l.len(), l.at(1), l.at(2), l.get(2)), (2, "On", "", None));
    }

    /// The same answer as core's for every sequence of up to three bytes, every four-byte one's edges, and a text
    /// around them.
    #[test]
    fn utf8_is_cores() {
        let same = |b: &[u8]| assert_eq!(utf8(b), core::str::from_utf8(b).ok(), "{b:X?}");
        same(b"");
        for v in 0..=0xFF_FFFFu32 {
            let b = v.to_be_bytes();
            let b = &b[1..];
            // (every second and third byte that can matter: the edges of continuation bytes)
            if [b[1], b[2]].iter().all(|c| matches!(c, 0..=1 | 0x7E..=0x91 | 0x9E..=0xA1 | 0xBE..=0xC3 | 0xDF..=0xF5 | 0xFF)) {
                same(b);
                same(&b[..2]);
                same(&b[..1]);
                same(&[b'a', b[0], b[1], b[2], b'z']);
                for last in [0, 0x7F, 0x80, 0xBF, 0xC0] {
                    same(&[b[0], b[1], b[2], last]);
                }
            }
        }
        same("5°, 12·3 ± é ★ 𝄞".as_bytes());
    }

    /// The same as `str::split_once`, whatever comes around the separator.
    #[test]
    fn cut_is_split_once() {
        for s in ["", "|", "a|b", "a|b|c", "|b", "a|", "ab", "zone: full", "zone:full", ": ", "x: ", "a: b: c", "dé|jà", "é: à"] {
            for sep in ["|", ": ", ":", " "] {
                assert_eq!(cut(s, sep), s.split_once(sep), "{s:?} at {sep:?}");
            }
        }
    }
}
