//! Runtime for Rust SDKs consumed by Deox. The macro generates C entry
//! points, not Rust-layout exports. Handles belong to their originating
//! thread and to the SDK that issued them.
pub use deox_macros::export;

mod handles;
#[cfg(feature = "async")]
mod tasks;

/// Low-level operations used by generated wrappers. Not an SDK API.
#[doc(hidden)]
pub mod __private {
    pub use crate::handles::*;
    #[cfg(feature = "async")]
    pub use crate::tasks::*;
    use std::panic::{AssertUnwindSafe, catch_unwind};

    pub const OK: u32 = 0;
    pub const ALTERNATE: u32 = 1;
    pub const INVALID: u32 = 2;
    pub const PANIC: u32 = 3;

    #[derive(Debug)]
    pub struct Invalid;
    pub type Checked<T> = Result<T, Invalid>;

    // Don't let even a panic payload whose Drop panics unwind through C.
    pub fn guarded<T>(body: impl FnOnce() -> T) -> Result<T, Invalid> {
        catch_unwind(AssertUnwindSafe(body)).map_err(|payload| {
            if let Err(second) = catch_unwind(AssertUnwindSafe(|| drop(payload))) {
                std::mem::forget(second);
            }
            Invalid
        })
    }
    pub fn boundary(body: impl FnOnce() -> Checked<u32>) -> u32 {
        guarded(|| body().unwrap_or(INVALID)).unwrap_or(PANIC)
    }

    /// # Safety
    /// Implementors have the same value representation on both sides.
    /// Copies must have no ownership or destruction obligations.
    pub unsafe trait Plain: Copy + 'static {}

    /// # Safety
    /// The wire type must match the binding generator's type for Self.
    pub unsafe trait Value: Sized + 'static {
        type Wire: Copy;
        fn lower(self) -> Self::Wire;
    }

    /// # Safety
    /// The wire type must match the generated Deox argument type.
    pub unsafe trait Argument: Sized {
        type Wire;
        /// # Safety
        /// The caller supplies valid storage for indirect inputs.
        unsafe fn read(raw: Self::Wire) -> Checked<Self>;
    }
    unsafe impl<T: Plain> Argument for T {
        type Wire = *const T;
        unsafe fn read(raw: *const T) -> Checked<Self> {
            check(raw, 1)?;
            Ok(unsafe { *raw })
        }
    }

    /// # Safety
    /// A record has borrowed input pointers. An opaque object has opaque IDs.
    /// Implementations must honor the corresponding ABI and borrow exclusivity.
    pub unsafe trait View: Sized + 'static {
        type Shared;
        type Exclusive;
        /// # Safety
        /// The input must denote a value live and borrowed for the whole call.
        unsafe fn shared<R>(raw: Self::Shared, f: impl FnOnce(&Self) -> Checked<R>) -> Checked<R>;
        /// # Safety
        /// The input must denote a live value exclusively borrowed for the call.
        unsafe fn exclusive<R>(
            raw: Self::Exclusive,
            f: impl FnOnce(&mut Self) -> Checked<R>,
        ) -> Checked<R>;
    }

    macro_rules! scalars {
        ($($t:ty),+) => {$(
            unsafe impl Plain for $t {}
            unsafe impl Value for $t {
                type Wire = Self;
                fn lower(self) -> Self { self }
            }
        )+}
    }
    scalars!(
        u8, i8, u16, i16, u32, i32, u64, i64, usize, isize, f32, f64, bool
    );
    unsafe impl<T: Plain> View for T {
        type Shared = *const T;
        type Exclusive = *mut T;

        unsafe fn shared<R>(raw: *const T, f: impl FnOnce(&T) -> Checked<R>) -> Checked<R> {
            check(raw, 1)?;
            f(unsafe { &*raw })
        }
        unsafe fn exclusive<R>(raw: *mut T, f: impl FnOnce(&mut T) -> Checked<R>) -> Checked<R> {
            check(raw, 1)?;
            f(unsafe { &mut *raw })
        }
    }

    pub fn check<T>(ptr: *const T, len: usize) -> Checked<()> {
        if ptr.is_null() || !ptr.is_aligned() || len > isize::MAX as usize / size_of::<T>().max(1) {
            return Err(Invalid);
        }
        Ok(())
    }

    /// # Safety
    /// The caller supplies an initialized, readable, single allocation with
    /// no overlapping exclusive borrows for the entire returned lifetime.
    pub unsafe fn slice<'a, T: Plain>(ptr: *const T, len: usize) -> Checked<&'a [T]> {
        if len == 0 {
            return Ok(&[]);
        }
        check(ptr, len)?;
        Ok(unsafe { std::slice::from_raw_parts(ptr, len) })
    }

    /// # Safety
    /// The caller supplies an initialized, exclusively writable single
    /// allocation for the entire returned lifetime.
    pub unsafe fn slice_mut<'a, T: Plain>(ptr: *mut T, len: usize) -> Checked<&'a mut [T]> {
        if len == 0 {
            return Ok(&mut []);
        }
        check(ptr, len)?;
        Ok(unsafe { std::slice::from_raw_parts_mut(ptr, len) })
    }

    unsafe impl Value for String {
        type Wire = u64;
        fn lower(self) -> u64 {
            insert(self.into_bytes())
        }
    }
    unsafe impl<T: Plain> Value for Vec<T> {
        type Wire = u64;
        fn lower(self) -> u64 {
            insert(self)
        }
    }
    unsafe impl<T: 'static> Value for std::sync::Arc<T> {
        type Wire = u64;
        fn lower(self) -> u64 {
            insert(self)
        }
    }

    /// # Safety
    /// The output must be writable for len elements and disjoint from the
    /// original Rust allocation. The handle is consumed on success.
    pub unsafe fn copy_buffer<T: Plain>(id: u64, out: *mut T, len: usize) -> Checked<()> {
        if len != 0 {
            check(out, len)?;
        }
        if get::<Vec<T>>(id)?.try_borrow().map_err(|_| Invalid)?.len() != len {
            return Err(Invalid);
        }
        let data = take::<Vec<T>>(id)?;
        if len != 0 {
            unsafe { std::ptr::copy_nonoverlapping(data.as_ptr(), out, len) };
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::__private::*;
    use std::ptr;

    #[test]
    fn buffer_sizes_are_checked_before_taking_ownership() {
        let mut copy = [0u32; 2];
        let token = vec![1u32, 42].lower();
        unsafe {
            assert!(copy_buffer::<u32>(token, ptr::null_mut(), 2).is_err());
            assert!(copy_buffer(token, copy.as_mut_ptr(), 1).is_err());
            assert!(copy_buffer::<u8>(token, copy.as_mut_ptr().cast(), 2).is_err());
            copy_buffer(token, copy.as_mut_ptr(), 2).unwrap();
            assert_eq!(copy, [1, 42]);
            assert!(copy_buffer(token, copy.as_mut_ptr(), 2).is_err());
            let empty = String::new().lower();
            copy_buffer::<u8>(empty, ptr::null_mut(), 0).unwrap();
            assert!(slice::<u8>(ptr::null(), 0).unwrap().is_empty());
            assert!(slice_mut::<u8>(ptr::null_mut(), 0).unwrap().is_empty());
        }
        assert!(check(copy.as_ptr(), usize::MAX).is_err());
        assert!(check::<u32>(ptr::without_provenance(1), 1).is_err());
    }

    #[test]
    fn statuses_distinguish_domain_errors_bad_inputs_and_panics() {
        assert_eq!(boundary(|| Ok(OK)), 0);
        assert_eq!(boundary(|| Ok(ALTERNATE)), 1);
        assert_eq!(boundary(|| Err(Invalid)), INVALID);
        assert_eq!(boundary(|| panic!("caught")), PANIC);
    }
}
