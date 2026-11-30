use wasm_bindgen::prelude::*;

use org_eclipse_elk_graph_json::org::eclipse::elk::graph::json::layout_api;

#[cfg(all(target_arch = "wasm32", not(target_feature = "atomics")))]
mod wasm_alloc {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::cell::UnsafeCell;
    use std::ptr;

    const NUM_CLASSES: usize = 12;
    const MAX_CACHED_SIZE: usize = 1024;
    const CLASS_ALIGN: usize = 8;

    const CLASS_SIZES: [usize; NUM_CLASSES] = [
        16, 32, 48, 64, 96, 128, 192, 256, 384, 512, 768, 1024,
    ];
    const CLASS_CAPS: [usize; NUM_CLASSES] = [
        4096, 4096, 4096, 4096, 2048, 2048, 1024, 1024, 512, 512, 256, 256,
    ];

    #[inline(always)]
    const fn class_for(size: usize, align: usize) -> Option<usize> {
        if size == 0 || size > MAX_CACHED_SIZE || align > CLASS_ALIGN {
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
        Some(idx)
    }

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
    //   `Layout::from_size_align_unchecked(CLASS_SIZES[c], CLASS_ALIGN)` and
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
                let class_layout = Layout::from_size_align_unchecked(CLASS_SIZES[c], CLASS_ALIGN);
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
                let class_layout = Layout::from_size_align_unchecked(CLASS_SIZES[c], CLASS_ALIGN);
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
                let class_layout = Layout::from_size_align_unchecked(CLASS_SIZES[c], CLASS_ALIGN);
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
    let graph_json =
        std::str::from_utf8(graph_utf8).map_err(|e| JsError::new(&format!("Invalid UTF-8 graph JSON: {e}")))?;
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
