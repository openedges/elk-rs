use std::cell::RefCell;

use wasm_bindgen::prelude::*;

use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::{binary_api, layout_api};

#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
mod wasm_alloc {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::UnsafeCell;
    use std::ptr;

    // Separate bins for `align <= 8` (12 classes up to 1024 B, using dlmalloc's fast
    // native 8-byte path without `memalign` chunk splitting) and `align == 16` (8
    // power-of-two classes up to 4096 B, caching `hashbrown` +simd128 `v128` tables
    // without polluting or fragmenting the 8-byte bins).
    const NUM_A8_CLASSES: usize = 12;
    const NUM_A16_CLASSES: usize = 8;
    const NUM_CLASSES: usize = NUM_A8_CLASSES + NUM_A16_CLASSES;
    const MAX_A8_SIZE: usize = 1024;
    const MAX_A16_SIZE: usize = 4096;

    const CLASS_SIZES: [usize; NUM_CLASSES] = [
        // align <= 8 (indices 0..12)
        16, 32, 48, 64, 96, 128, 192, 256, 384, 512, 768, 1024,
        // align == 16 (indices 12..20)
        32, 64, 128, 256, 512, 1024, 2048, 4096,
    ];
    const CLASS_ALIGNS: [usize; NUM_CLASSES] = [
        8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8, 8,
        16, 16, 16, 16, 16, 16, 16, 16,
    ];
    const CLASS_CAPS: [usize; NUM_CLASSES] = [
        // align <= 8
        4096, 4096, 4096, 4096, 2048, 2048, 1024, 1024, 512, 512, 256, 256,
        // align == 16 (~500 KB max ceiling)
        256, 256, 256, 128, 128, 64, 64, 32,
    ];

    #[inline(always)]
    const fn class_for(size: usize, align: usize) -> Option<usize> {
        if size == 0 {
            return None;
        }
        if align <= 8 {
            if size > MAX_A8_SIZE {
                return None;
            }
            let idx = if size <= 64 {
                (size - 1) >> 4
            } else if size <= 128 {
                4 + ((size - 65) >> 5)
            } else if size <= 256 {
                6 + ((size - 129) >> 6)
            } else if size <= 512 {
                8 + ((size - 257) >> 7)
            } else {
                10 + ((size - 513) >> 8)
            };
            return Some(idx);
        }
        if align == 16 && size <= MAX_A16_SIZE {
            // Single `i32.clz` power-of-2 bucket: 1..=32 -> 0, 33..=64 -> 1, ..., 2049..=4096 -> 7.
            let idx = if size <= 32 {
                0
            } else {
                (usize::BITS - 5 - (size - 1).leading_zeros()) as usize
            };
            return Some(NUM_A8_CLASSES + idx);
        }
        None
    }

    // Compile-time verification of every class mapping and alignment invariant.
    const _: () = {
        let mut c = 0;
        while c < NUM_CLASSES {
            assert!(CLASS_SIZES[c] % CLASS_ALIGNS[c] == 0);
            c += 1;
        }
        let mut s = 1;
        while s <= MAX_A8_SIZE {
            let idx = match class_for(s, 8) {
                Some(i) => i,
                None => panic!("missing a8 class"),
            };
            assert!(idx < NUM_A8_CLASSES);
            assert!(CLASS_SIZES[idx] >= s);
            if idx > 0 {
                assert!(CLASS_SIZES[idx - 1] < s);
            }
            s += 1;
        }
        let mut s16 = 1;
        while s16 <= MAX_A16_SIZE {
            let idx = match class_for(s16, 16) {
                Some(i) => i,
                None => panic!("missing a16 class"),
            };
            assert!(idx >= NUM_A8_CLASSES && idx < NUM_CLASSES);
            assert!(CLASS_SIZES[idx] >= s16);
            if idx > NUM_A8_CLASSES {
                assert!(CLASS_SIZES[idx - 1] < s16);
            }
            s16 += 1;
        }
        assert!(class_for(0, 1).is_none());
        assert!(class_for(MAX_A8_SIZE + 1, 8).is_none());
        assert!(class_for(MAX_A16_SIZE + 1, 16).is_none());
        assert!(class_for(16, 32).is_none());
    };

    struct BinState {
        heads: [*mut u8; NUM_CLASSES],
        counts: [usize; NUM_CLASSES],
    }

    pub struct WasmSmallBinAlloc(UnsafeCell<BinState>);

    // SAFETY: Compiled exclusively under `cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))`,
    // which is strictly single-threaded with exclusive linear memory.
    unsafe impl Sync for WasmSmallBinAlloc {}

    impl WasmSmallBinAlloc {
        pub const fn new() -> Self {
            Self(UnsafeCell::new(BinState {
                heads: [ptr::null_mut(); NUM_CLASSES],
                counts: [0; NUM_CLASSES],
            }))
        }

        #[inline(always)]
        unsafe fn pop(&self, class: usize) -> *mut u8 {
            let state = &mut *self.0.get();
            let head = state.heads[class];
            if !head.is_null() {
                state.heads[class] = *(head as *const *mut u8);
                state.counts[class] -= 1;
            }
            head
        }

        #[inline(always)]
        unsafe fn push(&self, class: usize, ptr: *mut u8) -> bool {
            let state = &mut *self.0.get();
            if state.counts[class] < CLASS_CAPS[class] {
                *(ptr as *mut *mut u8) = state.heads[class];
                state.heads[class] = ptr;
                state.counts[class] += 1;
                true
            } else {
                false
            }
        }
    }

    // SAFETY:
    // - Every cached block of class `c` is allocated from `System` with
    //   `Layout::from_size_align_unchecked(CLASS_SIZES[c], CLASS_ALIGNS[c])` and
    //   released back to `System` with that exact same layout on cache overflow.
    // - `class_for(size, align)` is a pure function of `(size, align)`, so `alloc`,
    //   `alloc_zeroed`, `dealloc`, and `realloc` always agree on class membership.
    // - No reference to `BinState` is held across calls to `System`.
    unsafe impl GlobalAlloc for WasmSmallBinAlloc {
        #[inline]
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            if let Some(c) = class_for(layout.size(), layout.align()) {
                let p = self.pop(c);
                if !p.is_null() {
                    return p;
                }
                let class_layout =
                    Layout::from_size_align_unchecked(CLASS_SIZES[c], CLASS_ALIGNS[c]);
                return System.alloc(class_layout);
            }
            System.alloc(layout)
        }

        #[inline]
        unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
            if let Some(c) = class_for(layout.size(), layout.align()) {
                let p = self.pop(c);
                if !p.is_null() {
                    ptr::write_bytes(p, 0, layout.size());
                    return p;
                }
                let class_layout =
                    Layout::from_size_align_unchecked(CLASS_SIZES[c], CLASS_ALIGNS[c]);
                return System.alloc_zeroed(class_layout);
            }
            System.alloc_zeroed(layout)
        }

        #[inline]
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            if let Some(c) = class_for(layout.size(), layout.align()) {
                if self.push(c, ptr) {
                    return;
                }
                let class_layout =
                    Layout::from_size_align_unchecked(CLASS_SIZES[c], CLASS_ALIGNS[c]);
                System.dealloc(ptr, class_layout);
                return;
            }
            System.dealloc(ptr, layout);
        }

        #[inline]
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
            let old_class = class_for(layout.size(), layout.align());
            let new_class = class_for(new_size, layout.align());
            match (old_class, new_class) {
                (Some(oc), Some(nc)) if oc == nc => ptr,
                (None, None) => System.realloc(ptr, layout, new_size),
                _ => {
                    let new_layout = Layout::from_size_align_unchecked(new_size, layout.align());
                    let new_ptr = self.alloc(new_layout);
                    if !new_ptr.is_null() {
                        ptr::copy_nonoverlapping(ptr, new_ptr, layout.size().min(new_size));
                        self.dealloc(ptr, layout);
                    }
                    new_ptr
                }
            }
        }
    }

    #[global_allocator]
    static GLOBAL: WasmSmallBinAlloc = WasmSmallBinAlloc::new();
}

const IO_MAX_RETAIN: usize = 4 * 1024 * 1024;

thread_local! {
    static IO_IN: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static IO_OUT: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
}

fn shrink_if_oversized(buf: &mut Vec<u8>) {
    if buf.capacity() > IO_MAX_RETAIN {
        buf.clear();
        buf.shrink_to(IO_MAX_RETAIN);
    }
}

/// Expose the module's WebAssembly linear memory to JS (works for both `--target web`
/// and `--target nodejs` bindings) for zero-copy linear-memory I/O.
#[wasm_bindgen]
pub fn wasm_memory() -> JsValue {
    wasm_bindgen::memory()
}

/// Expose the exports of the WebAssembly instance to JS, among them the `__stack_pointer`
/// global (`build.rs`). A layout that fails ends in a trap, which leaves the stack pointer where
/// the failing call was: about 4 KB of the 1 MiB stack for an error, up to all of it for a graph
/// that is too deep. JS sets the pointer back to its value between calls after an error;
/// otherwise every later call fails once the stack is used up.
#[wasm_bindgen]
pub fn wasm_exports() -> JsValue {
    wasm_bindgen::exports()
}

/// Ensure the reusable input scratch buffer has at least `min_cap` bytes and return its
/// byte offset in WASM linear memory.
///
/// Callers must re-fetch `wasm_memory().buffer` after calling this function, since
/// growing the scratch buffer can grow linear memory and detach prior views.
#[wasm_bindgen]
pub fn io_input_ptr(min_cap: usize) -> usize {
    IO_OUT.with(|out| {
        let mut out_buf = out.borrow_mut();
        shrink_if_oversized(&mut out_buf);
    });
    IO_IN.with(|inp| {
        let mut in_buf = inp.borrow_mut();
        if min_cap <= IO_MAX_RETAIN && in_buf.capacity() > IO_MAX_RETAIN {
            in_buf.clear();
            in_buf.shrink_to(IO_MAX_RETAIN);
        }
        if in_buf.len() < min_cap {
            in_buf.resize(min_cap, 0);
        }
        in_buf.as_mut_ptr() as usize
    })
}

/// Return the byte offset of the reusable output scratch buffer in WASM linear memory.
/// Valid immediately after `layout_json_io` or `layout_binary_io` returns `Ok(out_len)`.
#[wasm_bindgen]
pub fn io_output_ptr() -> usize {
    IO_OUT.with(|out| out.borrow().as_ptr() as usize)
}

/// Run ELK layout on UTF-8 JSON written into the reusable input buffer:
/// `graph_json` at `[0..graph_len]` and `options_json` at `[graph_len..graph_len + options_len]`.
///
/// Writes the resulting UTF-8 JSON into the reusable output buffer and returns its byte length.
#[wasm_bindgen]
pub fn layout_json_io(graph_len: usize, options_len: usize) -> Result<usize, JsError> {
    let total = graph_len
        .checked_add(options_len)
        .ok_or_else(|| JsError::new("Input JSON length overflow"))?;
    // Move Vec headers out of thread-local RefCells before invoking layout so a wasm32
    // trap/abort inside an ELK exception never leaves IO_IN/IO_OUT permanently borrowed.
    let in_buf = IO_IN.with(|inp| std::mem::take(&mut *inp.borrow_mut()));
    let mut out_buf = IO_OUT.with(|out| std::mem::take(&mut *out.borrow_mut()));

    let result = (|| -> Result<usize, JsError> {
        if total > in_buf.len() {
            return Err(JsError::new("Input JSON length exceeds allocated IO buffer"));
        }
        let graph_json = std::str::from_utf8(&in_buf[..graph_len])
            .map_err(|e| JsError::new(&format!("Invalid UTF-8 graph JSON: {e}")))?;
        let options_json = std::str::from_utf8(&in_buf[graph_len..total])
            .map_err(|e| JsError::new(&format!("Invalid UTF-8 options JSON: {e}")))?;
        layout_api::layout_json_into(graph_json, options_json, &mut out_buf)
            .map_err(|e| JsError::new(&e))?;
        Ok(out_buf.len())
    })();

    IO_IN.with(|inp| *inp.borrow_mut() = in_buf);
    IO_OUT.with(|out| *out.borrow_mut() = out_buf);
    result
}

/// Run ELK layout on a binary-encoded graph written into `[0..input_len]` of the reusable
/// input buffer. Writes the binary response into the reusable output buffer and returns
/// its byte length.
#[wasm_bindgen]
pub fn layout_binary_io(input_len: usize) -> Result<usize, JsError> {
    let in_buf = IO_IN.with(|inp| std::mem::take(&mut *inp.borrow_mut()));
    let mut out_buf = IO_OUT.with(|out| std::mem::take(&mut *out.borrow_mut()));

    let result = (|| -> Result<usize, JsError> {
        if input_len > in_buf.len() {
            return Err(JsError::new(
                "Input binary length exceeds allocated IO buffer",
            ));
        }
        binary_api::layout_binary_into(&in_buf[..input_len], &mut out_buf)
            .map_err(|e| JsError::new(&e))?;
        Ok(out_buf.len())
    })();

    IO_IN.with(|inp| *inp.borrow_mut() = in_buf);
    IO_OUT.with(|out| *out.borrow_mut() = out_buf);
    result
}

/// Run ELK layout on a JSON graph string.
///
/// - `graph_json`: ELK graph in JSON format
/// - `options_json`: global layout options as JSON object (merged as defaults)
///
/// Returns the laid-out graph as a JSON string.
#[wasm_bindgen]
pub fn layout_json(graph_json: &str, options_json: &str) -> Result<String, JsError> {
    layout_api::layout_json(graph_json, options_json).map_err(|e| JsError::new(&e))
}

/// Run ELK layout on UTF-8 JSON byte slices (avoids JS char-by-char encoding loop
/// for large graphs when callers encode with `TextEncoder` or Node `Buffer`).
#[wasm_bindgen]
pub fn layout_json_bytes(graph_utf8: &[u8], options_utf8: &[u8]) -> Result<String, JsError> {
    let graph_json = std::str::from_utf8(graph_utf8)
        .map_err(|e| JsError::new(&format!("Invalid UTF-8 graph JSON: {e}")))?;
    let options_json = std::str::from_utf8(options_utf8)
        .map_err(|e| JsError::new(&format!("Invalid UTF-8 options JSON: {e}")))?;
    layout_api::layout_json(graph_json, options_json).map_err(|e| JsError::new(&e))
}

/// Return all registered layout algorithms as a JSON array string.
#[wasm_bindgen]
pub fn known_layout_algorithms() -> Result<String, JsError> {
    layout_api::known_layout_algorithms().map_err(|e| JsError::new(&e))
}

/// Return all registered layout options as a JSON array string.
#[wasm_bindgen]
pub fn known_layout_options() -> Result<String, JsError> {
    layout_api::known_layout_options().map_err(|e| JsError::new(&e))
}

/// Return all registered layout categories as a JSON array string.
#[wasm_bindgen]
pub fn known_layout_categories() -> Result<String, JsError> {
    layout_api::known_layout_categories().map_err(|e| JsError::new(&e))
}
