//! Stack for the recursive walks over a graph.
//!
//! ELK walks graphs recursively: depth-first searches over the nodes, the levels of a tree, the
//! levels of the hierarchy. The depth of such a walk grows with the graph, so a long chain or a
//! deep tree overflows the thread stack. ELK Java then fails with a `StackOverflowError`. In
//! native Rust a stack overflow aborts the whole process (with it a Node.js process that uses the
//! NAPI addon), so every recursive walk calls itself through [`ensure_sufficient_stack`], which
//! continues on a new stack segment on the heap when the stack runs short. A layout starts through
//! [`ensure_layout_stack`], so that it does not start with a stack that is short already.

/// Stack that must be left before a recursive call continues on the current stack.
#[cfg(not(target_arch = "wasm32"))]
const RED_ZONE: usize = 256 * 1024;

/// Stack that must be left before a layout starts on the current stack.
#[cfg(not(target_arch = "wasm32"))]
const LAYOUT_RED_ZONE: usize = 1024 * 1024;

/// Size of a new stack segment.
#[cfg(not(target_arch = "wasm32"))]
const STACK_SEGMENT: usize = 16 * 1024 * 1024;

/// Runs `f`, on a new stack segment when less than 256 KiB of the stack are left.
///
/// A panic in `f` unwinds through the segment like through a plain call. On wasm32 this calls
/// `f` directly, so the depth of a walk is bounded by the stack of the module or the stack limit of
/// the JS engine: a graph that is too deep ends in a trap or in a stack overflow error of the
/// engine (`RangeError` in V8), and the WASM build reports it like every other failed layout.
#[inline]
pub fn ensure_sufficient_stack<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(not(target_arch = "wasm32"))]
    {
        stacker::maybe_grow(RED_ZONE, STACK_SEGMENT, f)
    }
    #[cfg(target_arch = "wasm32")]
    {
        f()
    }
}

/// Runs `f`, a whole layout or the import or export of a graph, on a new stack segment when less
/// than 1 MiB of the stack is left.
///
/// [`ensure_sufficient_stack`] frees its segment when the call returns, so a loop that makes
/// guarded calls while the stack is short allocates and frees a segment for every call. On a
/// thread whose stack is short when the layout starts (a thread with a small stack, or a stack
/// whose size the C library reports as only the part used so far), that is every guarded call of
/// the layout, which made layouts up to a hundred times slower. Starting the layout on one
/// segment leaves the guarded calls a full segment.
#[inline]
pub fn ensure_layout_stack<R>(f: impl FnOnce() -> R) -> R {
    #[cfg(not(target_arch = "wasm32"))]
    {
        stacker::maybe_grow(LAYOUT_RED_ZONE, STACK_SEGMENT, f)
    }
    #[cfg(target_arch = "wasm32")]
    {
        f()
    }
}

/// Runs `f` on a new stack segment of `size` bytes: for work that recurses once per level of a
/// structure without calling [`ensure_sufficient_stack`], such as reading and writing deeply
/// nested JSON with `serde_json`. On wasm32 this calls `f` directly.
#[inline]
pub fn run_on_new_stack<R>(size: usize, f: impl FnOnce() -> R) -> R {
    #[cfg(not(target_arch = "wasm32"))]
    {
        stacker::grow(size, f)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = size;
        f()
    }
}

#[cfg(test)]
mod tests {
    use super::{ensure_layout_stack, ensure_sufficient_stack};

    fn depth(n: u64) -> u64 {
        // A frame of a few hundred bytes, as the walks over a graph have.
        let padding = std::hint::black_box([n; 32]);
        if n == 0 {
            padding[0]
        } else {
            ensure_sufficient_stack(|| depth(n - 1)) + padding[31] - n + 1
        }
    }

    #[test]
    fn deep_recursion_does_not_overflow_a_small_thread_stack() {
        // 50,000 frames of a few hundred bytes (about 1 KB in a debug build) need far more than
        // the 256 KiB of the thread: several new segments.
        let result = std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(|| depth(50_000))
            .unwrap()
            .join()
            .unwrap();
        assert_eq!(result, 50_000);
    }

    #[test]
    fn a_panic_unwinds_through_new_stack_segments() {
        fn fail_at(n: u64) -> u64 {
            let padding = std::hint::black_box([n; 32]);
            if n == 0 {
                panic!("org.eclipse.elk.core.UnsupportedGraphException: bottom");
            }
            ensure_sufficient_stack(|| fail_at(n - 1)) + padding[0]
        }
        let result = std::thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(|| std::panic::catch_unwind(|| fail_at(50_000)))
            .unwrap()
            .join()
            .unwrap();
        let payload = result.expect_err("the walk must fail");
        assert_eq!(
            payload.downcast_ref::<&str>().copied(),
            Some("org.eclipse.elk.core.UnsupportedGraphException: bottom")
        );
    }

    #[test]
    fn a_layout_on_a_short_stack_starts_on_a_new_segment() {
        // Less than the red zone of the guarded calls is left on this thread, so without the new
        // segment every guarded call of the layout would allocate one.
        let (left, result) = std::thread::Builder::new()
            .stack_size(128 * 1024)
            .spawn(|| ensure_layout_stack(|| (stacker::remaining_stack(), depth(1_000))))
            .unwrap()
            .join()
            .unwrap();
        assert!(left.is_some_and(|left| left > 8 * 1024 * 1024), "{left:?}");
        assert_eq!(result, 1_000);
    }
}
