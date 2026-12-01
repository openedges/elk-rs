use std::fmt;
use std::ops::{Deref, DerefMut};

/// A Mutex wrapper around `parking_lot::Mutex` (or `RefCell` on single-threaded `wasm32`)
/// with a simplified API.
///
/// Unlike `std::sync::Mutex`, `lock()` returns `MutexGuard` directly (not
/// `Result`) because neither `parking_lot` nor single-threaded `RefCell` poisons.
///
/// On `wasm32` without `target_feature = "atomics"`, WebAssembly execution is
/// strictly single-threaded, so `RefCell` avoids `parking_lot`'s lock state
/// machine and cold-path branches while preserving non-reentrant semantics.
#[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
pub struct Mutex<T: ?Sized>(parking_lot::Mutex<T>);

#[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
pub struct MutexGuard<'a, T: ?Sized>(parking_lot::MutexGuard<'a, T>);

#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
pub struct Mutex<T: ?Sized>(std::cell::RefCell<T>);

#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
pub struct MutexGuard<'a, T: ?Sized>(std::cell::RefMut<'a, T>);

// SAFETY: `wasm32` without `target_feature = "atomics"` has no shared-memory threads,
// so a `Mutex<T>` can never be accessed concurrently from multiple threads.
#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
unsafe impl<T: ?Sized + Send> Sync for Mutex<T> {}

impl<T> Mutex<T> {
    #[inline]
    pub fn new(val: T) -> Self {
        #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
        {
            Mutex(parking_lot::Mutex::new(val))
        }
        #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
        {
            Mutex(std::cell::RefCell::new(val))
        }
    }
}

impl<T: ?Sized> Mutex<T> {
    /// Acquires the mutex, returning a guard. Always succeeds (no poisoning).
    #[inline]
    pub fn lock(&self) -> MutexGuard<'_, T> {
        #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
        {
            MutexGuard(self.0.lock())
        }
        #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
        {
            MutexGuard(self.0.borrow_mut())
        }
    }

    /// Compatibility helper: returns `Some(guard)`.
    /// Use `lock()` directly for new code. This exists only to ease migration
    /// from the old `lock().ok()` pattern.
    #[inline]
    pub fn lock_ok(&self) -> Option<MutexGuard<'_, T>> {
        Some(self.lock())
    }

    /// Attempts to acquire the mutex without blocking.
    /// Returns `Some(MutexGuard)` if successful, `None` otherwise.
    #[inline]
    pub fn try_lock(&self) -> Option<MutexGuard<'_, T>> {
        #[cfg(not(all(target_arch = "wasm32", not(target_feature = "atomics"))))]
        {
            self.0.try_lock().map(MutexGuard)
        }
        #[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
        {
            self.0.try_borrow_mut().ok().map(MutexGuard)
        }
    }
}

impl<T: ?Sized> Deref for MutexGuard<'_, T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: ?Sized> DerefMut for MutexGuard<'_, T> {
    #[inline]
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for Mutex<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.try_lock() {
            Some(guard) => f.debug_tuple("Mutex").field(&&*guard).finish(),
            None => f.debug_tuple("Mutex").field(&"<locked>").finish(),
        }
    }
}

impl<T: ?Sized + fmt::Display> fmt::Display for MutexGuard<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

impl<T: ?Sized + fmt::Debug> fmt::Debug for MutexGuard<'_, T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        (**self).fmt(f)
    }
}

impl<T: Default> Default for Mutex<T> {
    fn default() -> Self {
        Mutex::new(T::default())
    }
}
