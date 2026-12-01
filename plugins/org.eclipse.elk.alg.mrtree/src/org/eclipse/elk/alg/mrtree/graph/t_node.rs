use std::fmt;
use std::sync::{Arc, Weak};
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::elk_mutex::Mutex;

use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::{MapPropertyHolder, Property};

use crate::org::eclipse::elk::alg::mrtree::options::internal_properties::InternalProperties;
use org_eclipse_elk_core::org::eclipse::elk::core::math::kvector::KVector;

use super::{TEdgeRef, TGraphElement, TGraphRef, TShape};

pub type TNodeRef = Arc<Mutex<TNode>>;

pub struct TNode {
    shape: TShape,
    graph: Option<Weak<Mutex<super::TGraph>>>,
    label: Option<String>,
    outgoing_edges: Vec<TEdgeRef>,
    incoming_edges: Vec<TEdgeRef>,
    /// Pre-computed children list maintained alongside outgoing_edges.
    /// Uses Weak links to avoid strong node-to-node reference cycles and recursive Arc drops.
    direct_children: Vec<Weak<Mutex<TNode>>>,
    /// Set when callers mutate `outgoing_edges_mut()` directly; falls back to scanning
    /// `outgoing_edges` until `replace_outgoing_edges` resets the cache.
    direct_children_dirty: bool,
}

impl TNode {
    pub fn new(id: i32, graph: Option<TGraphRef>) -> TNodeRef {
        let node = Arc::new(Mutex::new(TNode {
            shape: TShape::new(id),
            graph: graph.as_ref().map(Arc::downgrade),
            label: None,
            outgoing_edges: Vec::new(),
            incoming_edges: Vec::new(),
            direct_children: Vec::new(),
            direct_children_dirty: false,
        }));

        if let Some(graph) = graph {
            {
                let mut graph_guard = graph.lock();
                graph_guard.nodes_mut().push(node.clone());
            }
        }

        node
    }

    pub fn new_with_label(id: i32, graph: Option<TGraphRef>, label: impl Into<String>) -> TNodeRef {
        let node = Self::new(id, graph);
        {
            let mut node_guard = node.lock();
            node_guard.label = Some(label.into());
        }
        node
    }

    pub fn shape(&mut self) -> &mut TShape {
        &mut self.shape
    }

    pub fn shape_ref(&self) -> &TShape {
        &self.shape
    }

    pub fn element(&self) -> &TGraphElement {
        self.shape.element()
    }

    pub fn element_mut(&mut self) -> &mut TGraphElement {
        self.shape.element_mut()
    }

    pub fn properties(&self) -> &MapPropertyHolder {
        self.shape.element().properties()
    }

    pub fn properties_mut(&mut self) -> &mut MapPropertyHolder {
        self.shape.element_mut().properties_mut()
    }

    pub fn get_property<T: Clone + Send + Sync + 'static>(
        &self,
        property: &Property<T>,
    ) -> Option<T> {
        self.element().get_property(property)
    }

    pub fn set_property<T: Clone + Send + Sync + 'static>(
        &mut self,
        property: &Property<T>,
        value: Option<T>,
    ) {
        self.shape.element_mut().set_property(property, value);
    }

    pub fn position(&mut self) -> &mut KVector {
        self.shape.position()
    }

    pub fn position_ref(&self) -> &KVector {
        self.shape.position_ref()
    }

    pub fn size(&mut self) -> &mut KVector {
        self.shape.size()
    }

    pub fn size_ref(&self) -> &KVector {
        self.shape.size_ref()
    }

    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    pub fn set_label(&mut self, label: impl Into<String>) {
        self.label = Some(label.into());
    }

    pub fn outgoing_edges(&self) -> &Vec<TEdgeRef> {
        &self.outgoing_edges
    }

    pub fn outgoing_edges_mut(&mut self) -> &mut Vec<TEdgeRef> {
        self.direct_children_dirty = true;
        &mut self.outgoing_edges
    }

    pub fn incoming_edges(&self) -> &Vec<TEdgeRef> {
        &self.incoming_edges
    }

    pub fn incoming_edges_mut(&mut self) -> &mut Vec<TEdgeRef> {
        &mut self.incoming_edges
    }

    pub fn add_outgoing(&mut self, edge: TEdgeRef) {
        if self
            .outgoing_edges
            .iter()
            .any(|candidate| Arc::ptr_eq(candidate, &edge))
        {
            return;
        }
        // Pre-extract target weak ref to avoid edge locks in children()
        {
            let guard = edge.lock();
            if let Some(target) = guard.target_weak() {
                self.direct_children.push(target.clone());
            }
        }
        self.outgoing_edges.push(edge);
    }

    pub fn add_incoming(&mut self, edge: TEdgeRef) {
        if self
            .incoming_edges
            .iter()
            .any(|candidate| Arc::ptr_eq(candidate, &edge))
        {
            return;
        }
        self.incoming_edges.push(edge);
    }

    pub fn remove_outgoing(&mut self, edge: &TEdgeRef) {
        if let Some(index) = self
            .outgoing_edges
            .iter()
            .position(|candidate| Arc::ptr_eq(candidate, edge))
        {
            self.outgoing_edges.remove(index);
            // Keep direct_children in sync
            {
                let guard = edge.lock();
                if let Some(target) = guard.target_weak() {
                    let target_ptr = target.as_ptr();
                    if let Some(ci) = self
                        .direct_children
                        .iter()
                        .position(|c| c.as_ptr() == target_ptr)
                    {
                        self.direct_children.remove(ci);
                    }
                }
            }
        }
    }

    pub fn remove_incoming(&mut self, edge: &TEdgeRef) {
        if let Some(index) = self
            .incoming_edges
            .iter()
            .position(|candidate| Arc::ptr_eq(candidate, edge))
        {
            self.incoming_edges.remove(index);
        }
    }

    /// Replace outgoing edges and rebuild direct_children cache.
    /// Use instead of outgoing_edges_mut().clear() + extend().
    pub fn replace_outgoing_edges(&mut self, edges: Vec<TEdgeRef>) {
        self.direct_children.clear();
        for edge in &edges {
            {
                let guard = edge.lock();
                if let Some(target) = guard.target_weak() {
                    self.direct_children.push(target.clone());
                }
            }
        }
        self.outgoing_edges = edges;
        self.direct_children_dirty = false;
    }

    pub(crate) fn update_outgoing_target(
        &mut self,
        old_target: Option<&Weak<Mutex<TNode>>>,
        new_target: Option<&Weak<Mutex<TNode>>>,
    ) {
        if self.direct_children_dirty {
            return;
        }
        if let Some(old) = old_target {
            let old_ptr = old.as_ptr();
            if let Some(ci) = self
                .direct_children
                .iter()
                .position(|c| c.as_ptr() == old_ptr)
            {
                if let Some(new) = new_target {
                    self.direct_children[ci] = new.clone();
                } else {
                    self.direct_children.remove(ci);
                }
                return;
            }
        }
        if let Some(new) = new_target {
            self.direct_children.push(new.clone());
        }
    }

    pub fn parent(&self) -> Option<TNodeRef> {
        self.incoming_edges
            .first()
            .and_then(|edge| edge.lock().source())
    }

    pub fn children(&self) -> Vec<TNodeRef> {
        if self.direct_children_dirty {
            self.outgoing_edges
                .iter()
                .filter_map(|edge| edge.lock().target())
                .collect()
        } else {
            self.direct_children
                .iter()
                .filter_map(Weak::upgrade)
                .collect()
        }
    }

    pub(crate) fn extend_children(&self, out: &mut Vec<TNodeRef>) {
        if self.direct_children_dirty {
            out.extend(
                self.outgoing_edges
                    .iter()
                    .filter_map(|edge| edge.lock().target()),
            );
        } else {
            out.extend(self.direct_children.iter().filter_map(Weak::upgrade));
        }
    }

    pub fn children_copy(&self) -> Vec<TNodeRef> {
        self.children()
    }

    pub fn add_child(node: &TNodeRef, child: &TNodeRef) {
        let edge = super::TEdge::new(node, child);
        {
            let mut edge_guard = edge.lock();
            edge_guard
                .element_mut()
                .set_property(InternalProperties::DUMMY, Some(true));
        }
        {
            let node_guard = node.lock();
            if let Some(graph) = node_guard.graph.as_ref().and_then(|graph| graph.upgrade()) {
                {
                    let mut graph_guard = graph.lock();
                    graph_guard.edges_mut().push(edge);
                }
            }
        }
    }

    pub fn is_leaf(&self) -> bool {
        self.outgoing_edges.is_empty()
    }

    pub fn id(&self) -> i32 {
        self.shape.element().id
    }

    pub fn set_id(&mut self, id: i32) {
        self.shape.element_mut().id = id;
    }
}

impl fmt::Display for TNode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(label) = self.label.as_ref() {
            if label.is_empty() {
                write!(f, "n_{}", self.shape.element().id)
            } else {
                write!(f, "n_{}", label)
            }
        } else {
            write!(f, "n_{}", self.shape.element().id)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::org::eclipse::elk::alg::mrtree::graph::{TEdge, TGraph};

    #[test]
    fn direct_children_stays_synced_across_edge_mutations() {
        let graph = TGraph::new();
        let src = TNode::new(0, Some(graph.clone()));
        let t1 = TNode::new(1, Some(graph.clone()));
        let t2 = TNode::new(2, Some(graph.clone()));

        // Retarget an existing edge and verify direct_children updates
        let e1 = TEdge::new(&src, &t1);
        assert_eq!(src.lock().children().len(), 1);
        assert!(Arc::ptr_eq(&src.lock().children()[0], &t1));

        TEdge::set_target(&e1, Some(t2.clone()));
        assert_eq!(src.lock().children().len(), 1);
        assert!(Arc::ptr_eq(&src.lock().children()[0], &t2));

        // Direct outgoing_edges_mut() mutation invalidates cache cleanly
        let e2 = TEdge::new(&t1, &t2);
        src.lock().outgoing_edges_mut().push(e2);
        assert_eq!(src.lock().children().len(), 2);
        let mut ext = Vec::new();
        src.lock().extend_children(&mut ext);
        assert_eq!(ext.len(), 2);
    }
}
