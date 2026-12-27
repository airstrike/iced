use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};

/// The identity of a synchronous [remeasurement pass](remeasure).
///
/// A widget that caches geometry can include [`Pass::current`] alongside
/// its other layout inputs. Repeated measurements within a pass can reuse
/// the same geometry. A new pass or a return to ordinary layout will cause
/// a cache miss.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Pass(u64);

thread_local! {
    static CURRENT: Cell<Option<Pass>> = const { Cell::new(None) };
}

impl Pass {
    /// Returns the innermost [`Pass`] on this thread, or `None` during
    /// ordinary layout.
    pub fn current() -> Option<Self> {
        CURRENT.get()
    }
}

/// Runs `measure` in a fresh layout [`Pass`] on the current thread.
///
/// A container can use this to remeasure selected children after resolving
/// a dependency between siblings, even when their limits are unchanged.
/// Keep the resolved inputs stable throughout the closure, including any
/// preliminary measurements performed by descendants.
///
/// Nested calls restore the enclosing pass on return or unwind.
pub fn remeasure<T>(measure: impl FnOnce() -> T) -> T {
    static NEXT: AtomicU64 = AtomicU64::new(1);

    let pass = Pass(NEXT.fetch_add(1, Ordering::Relaxed));
    let _restore = Restore(CURRENT.replace(Some(pass)));

    measure()
}

struct Restore(Option<Pass>);

impl Drop for Restore {
    fn drop(&mut self) {
        CURRENT.set(self.0);
    }
}
