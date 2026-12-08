use std::sync::{Arc, Weak};
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::elk_mutex::Mutex;

use crate::org::eclipse::elk::alg::layered::graph::{LEdgeRef, LNodeRef, LNodeWeak};

pub type BreakingPointInfoRef = Arc<Mutex<BreakingPointInfo>>;
pub type BreakingPointInfoWeak = Weak<Mutex<BreakingPointInfo>>;

// The two breaking point nodes of a cut hold its info as a property, and the info of a cut links
// the infos of the cuts before and after it on the same edge. The info refers to its two nodes and
// to the other infos weakly, so that the nodes own their infos and no cycle keeps them alive.
#[derive(Clone)]
pub struct BreakingPointInfo {
    start: LNodeWeak,
    end: LNodeWeak,
    pub node_start_edge: LEdgeRef,
    pub start_end_edge: LEdgeRef,
    pub original_edge: LEdgeRef,
    pub start_in_layer_dummy: Option<LNodeRef>,
    pub start_in_layer_edge: Option<LEdgeRef>,
    pub end_in_layer_dummy: Option<LNodeRef>,
    pub end_in_layer_edge: Option<LEdgeRef>,
    pub prev: Option<BreakingPointInfoWeak>,
    pub next: Option<BreakingPointInfoWeak>,
}

impl BreakingPointInfo {
    pub fn new(
        start: LNodeRef,
        end: LNodeRef,
        node_start_edge: LEdgeRef,
        start_end_edge: LEdgeRef,
        original_edge: LEdgeRef,
    ) -> BreakingPointInfoRef {
        Arc::new(Mutex::new(Self {
            start: Arc::downgrade(&start),
            end: Arc::downgrade(&end),
            node_start_edge,
            start_end_edge,
            original_edge,
            start_in_layer_dummy: None,
            start_in_layer_edge: None,
            end_in_layer_dummy: None,
            end_in_layer_edge: None,
            prev: None,
            next: None,
        }))
    }

    pub fn start(&self) -> LNodeRef {
        self.start
            .upgrade()
            .expect("the start node of a breaking point holds its info")
    }

    pub fn end(&self) -> LNodeRef {
        self.end
            .upgrade()
            .expect("the end node of a breaking point holds its info")
    }

    pub fn is_start(&self, node: &LNodeRef) -> bool {
        std::ptr::eq(self.start.as_ptr(), Arc::as_ptr(node))
    }

    pub fn is_end(&self, node: &LNodeRef) -> bool {
        std::ptr::eq(self.end.as_ptr(), Arc::as_ptr(node))
    }

    pub fn prev(&self) -> Option<BreakingPointInfoRef> {
        self.prev.as_ref().and_then(Weak::upgrade)
    }

    pub fn next(&self) -> Option<BreakingPointInfoRef> {
        self.next.as_ref().and_then(Weak::upgrade)
    }
}
