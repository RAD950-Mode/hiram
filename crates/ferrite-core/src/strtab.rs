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
}
