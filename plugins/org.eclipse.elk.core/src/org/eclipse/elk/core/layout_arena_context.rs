//! Thread-local ElkGraphArenaSync for layout-scoped arena access.
//!
//! Set by RecursiveGraphLayoutEngine before layout, cleared after.
//! Consumers call `with_layout_arena(|sync| ...)` to access the arena
//! without requiring signature changes throughout the call chain.

use std::cell::RefCell;

use org_eclipse_elk_graph::org::eclipse::elk::graph::{ElkGraphArenaSync, ElkNodeRef};

enum LayoutArenaSlot {
    Lazy(ElkNodeRef),
    Ready(ElkNodeRef, Box<ElkGraphArenaSync>),
}

thread_local! {
    static LAYOUT_ARENA: RefCell<Option<LayoutArenaSlot>> = const { RefCell::new(None) };
}

/// Initialize the layout arena lazily from an ElkGraph root.
/// The full arena is materialized only on the first `with_layout_arena` call,
/// which requires that no `ElkGraph` `RefCell` borrows are held at that point.
pub fn init_layout_arena(root: &ElkNodeRef) {
    LAYOUT_ARENA.with(|cell| {
        *cell.borrow_mut() = Some(LayoutArenaSlot::Lazy(root.clone()));
    });
}

/// Clear the layout arena. Call at the end of layout.
pub fn clear_layout_arena() {
    LAYOUT_ARENA.with(|cell| {
        *cell.borrow_mut() = None;
    });
}

/// Access the layout arena if available. Returns `None` if not in a layout context.
///
/// If the arena was registered lazily via `init_layout_arena` or `LayoutArenaGuard`,
/// the first call materializes `ElkGraphArenaSync::from_root`, so callers must not
/// hold any active `ElkGraph` `RefCell` borrows when invoking this function.
pub fn with_layout_arena<R>(f: impl FnOnce(&ElkGraphArenaSync) -> R) -> Option<R> {
    LAYOUT_ARENA.with(|cell| {
        {
            let slot = cell.borrow();
            if let Some(LayoutArenaSlot::Lazy(root)) = slot.as_ref() {
                let root = root.clone();
                drop(slot);
                let sync = Box::new(ElkGraphArenaSync::from_root(&root));
                *cell.borrow_mut() = Some(LayoutArenaSlot::Ready(root, sync));
            }
        }
        let borrow = cell.borrow();
        match borrow.as_ref() {
            Some(LayoutArenaSlot::Ready(_, sync)) => Some(f(sync)),
            _ => None,
        }
    })
}

/// Drops a materialized arena so that the next `with_layout_arena` call reads the graph again.
/// For code that changes the options of graph elements during a layout run (the arena is a
/// copy of the graph and is not written to).
pub fn invalidate_layout_arena() {
    LAYOUT_ARENA.with(|cell| {
        let mut slot = cell.borrow_mut();
        if let Some(LayoutArenaSlot::Ready(root, _)) = slot.as_ref() {
            let root = root.clone();
            *slot = Some(LayoutArenaSlot::Lazy(root));
        }
    });
}

/// Restores the enclosing layout context on return or unwinding.
/// Nested layout calls must not clear the arena of their caller.
pub struct LayoutArenaGuard {
    previous: Option<LayoutArenaSlot>,
}

impl LayoutArenaGuard {
    pub fn new(root: &ElkNodeRef) -> Self {
        let previous =
            LAYOUT_ARENA.with(|cell| cell.replace(Some(LayoutArenaSlot::Lazy(root.clone()))));
        Self { previous }
    }
}

impl Drop for LayoutArenaGuard {
    fn drop(&mut self) {
        LAYOUT_ARENA.with(|cell| {
            cell.replace(self.previous.take());
        });
    }
}
