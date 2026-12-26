//! Making a big struct in place (SBAR-23, SAFE-8.1): the store and its RAM records are about 18 KB, more than half
//! the main stack's room, and a value built and then moved to its static is built on the stack first, at whatever
//! size the compiler's inlining leaves (12 KB on tx, 30 KB on tx-bench, which restarted at power-on: Dec 10, 2026).
//! [`init_fields!`] writes each field straight to its place instead, and [`fill`] an array's elements one by one.
//!
//! A field may also be written from a `const { }` block when its bytes are all one value (zero, or 0xFF): the
//! compiler sets it with a memset, in place. A constant with other bytes in it is kept in flash and copied, which
//! costs its size in flash (an `AprsLive` constant cost 7.5 KB, Dec 10, 2026), so those go field by field.

/// Writes `f()` to each element of the array at `p`, in place, one element at a time (SBAR-23).
///
/// # Safety
/// `p` must be valid for writes and aligned.
#[inline(always)]
pub unsafe fn fill<T, const N: usize>(p: *mut [T; N], f: impl Fn() -> T) {
    let p = p.cast::<T>();
    for i in 0..N {
        // SAFETY: the caller's; `i` is inside the array.
        unsafe { p.add(i).write(f()) };
    }
}

/// Writes every field of the struct at `p` (a `*mut` to memory for it, uninitialized) in place, one by one:
/// `init_fields!(p, Name { a: expr, b: expr })`. A field named `name => f` is made by `f(field_ptr)` instead (a
/// nested struct made in place the same way). Every field must be named: a field added to the struct and not
/// here fails to build; one with a `#[cfg]` keeps it here. Call it inside `unsafe`: `p` must be valid for writes and aligned.
#[macro_export]
macro_rules! init_fields {
    ($p:expr, $ty:ident { $($(#[$a:meta])* $f:ident $(: $e:expr)? $(=> $g:expr)?),* $(,)? }) => {{
        let p = $p;
        $( $(#[$a])* { $crate::init_fields!(@one p, $f $(: $e)? $(=> $g)?); } )*
        #[allow(unreachable_code, clippy::diverging_sub_expression)]
        if false {
            // Every field is named (never run: the fields are not all written yet where this is checked).
            let $ty { $($(#[$a])* $f: _),* } = &*p;
        }
    }};
    (@one $p:ident, $f:ident: $e:expr) => {
        ::core::ptr::addr_of_mut!((*$p).$f).write($e)
    };
    (@one $p:ident, $f:ident => $g:expr) => {
        ($g)(::core::ptr::addr_of_mut!((*$p).$f))
    };
}

#[cfg(test)]
mod tests {
    use core::mem::MaybeUninit;

    struct Inner {
        a: [u8; 4],
        b: u16,
    }
    struct Outer {
        x: u32,
        inner: Inner,
        list: [Option<u16>; 3],
    }

    unsafe fn inner_at(p: *mut Inner) {
        unsafe { init_fields!(p, Inner { a: [7; 4], b: 9 }) }
    }

    /// SBAR-23: every field, nested ones too, written where it lives.
    #[test]
    fn writes_every_field_in_place() {
        let mut s = MaybeUninit::<Outer>::uninit();
        let p = s.as_mut_ptr();
        unsafe { init_fields!(p, Outer { x: 5, inner => |q| inner_at(q), list => |q| super::fill(q, || Some(3)) }) };
        let s = unsafe { s.assume_init() };
        assert_eq!((s.x, s.inner.a, s.inner.b, s.list), (5, [7; 4], 9, [Some(3); 3]));
    }
}
