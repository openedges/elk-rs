use std::fmt;
use std::sync::Arc;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::elk_mutex::Mutex;

use org_eclipse_elk_core::org::eclipse::elk::core::math::kvector_chain::KVectorChain;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::options::edge_label_placement::EdgeLabelPlacement;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property;

use crate::org::eclipse::elk::alg::layered::options::{
    InternalProperties, LayeredOptions, Origin, PortType,
};

use super::LGraphUtil;
use super::{
    remove_arc, LEdgeRef, LGraphElement, LGraphRef, LLabelRef, LNodeRef, LPortRef, LPortWeak,
};

pub struct LEdge {
    element: LGraphElement,
    bend_points: KVectorChain,
    source: Option<LPortWeak>,
    target: Option<LPortWeak>,
    source_node_ptr: usize,
    target_node_ptr: usize,
    labels: Vec<LLabelRef>,
}

impl LEdge {
    pub fn new() -> LEdgeRef {
        Arc::new(Mutex::new(LEdge {
            element: LGraphElement::new(),
            bend_points: KVectorChain::new(),
            source: None,
            target: None,
            source_node_ptr: 0,
            target_node_ptr: 0,
            labels: Vec::new(),
        }))
    }

    #[inline]
    pub(crate) fn set_source_node_ptr_cached(&mut self, ptr: usize) {
        self.source_node_ptr = ptr;
    }

    #[inline]
    pub(crate) fn set_target_node_ptr_cached(&mut self, ptr: usize) {
        self.target_node_ptr = ptr;
    }

    #[inline]
    pub(crate) fn source_node_ptr_cached(&self) -> usize {
        self.source_node_ptr
    }

    #[inline]
    pub(crate) fn target_node_ptr_cached(&self) -> usize {
        self.target_node_ptr
    }

    pub fn graph_element(&mut self) -> &mut LGraphElement {
        &mut self.element
    }

    pub fn bend_points(&mut self) -> &mut KVectorChain {
        &mut self.bend_points
    }

    pub fn bend_points_ref(&self) -> &KVectorChain {
        &self.bend_points
    }

    pub fn labels(&self) -> &Vec<LLabelRef> {
        &self.labels
    }

    pub fn labels_mut(&mut self) -> &mut Vec<LLabelRef> {
        &mut self.labels
    }

    pub fn source(&self) -> Option<LPortRef> {
        self.source.as_ref().and_then(|source| source.upgrade())
    }

    pub fn target(&self) -> Option<LPortRef> {
        self.target.as_ref().and_then(|target| target.upgrade())
    }

    pub fn set_source(edge: &LEdgeRef, source: Option<LPortRef>) {
        let current_source = edge.lock().source();
        if let Some(current_source) = current_source {
            {
                let mut port = current_source.lock();
                remove_arc(port.outgoing_edges_mut(), edge);
            }
        }

        let src_node_ptr = if let Some(source_ref) = &source {
            let mut port = source_ref.lock();
            port.outgoing_edges_mut().push(edge.clone());
            port.owner_node_ptr()
        } else {
            0
        };

        {
            let mut edge_guard = edge.lock();
            edge_guard.source = source.as_ref().map(Arc::downgrade);
            edge_guard.source_node_ptr = src_node_ptr;
        }
    }

    pub fn set_target(edge: &LEdgeRef, target: Option<LPortRef>) {
        let current_target = edge.lock().target();
        if let Some(current_target) = current_target {
            {
                let mut port = current_target.lock();
                remove_arc(port.incoming_edges_mut(), edge);
            }
        }

        let tgt_node_ptr = if let Some(target_ref) = &target {
            let mut port = target_ref.lock();
            port.incoming_edges_mut().push(edge.clone());
            port.owner_node_ptr()
        } else {
            0
        };

        {
            let mut edge_guard = edge.lock();
            edge_guard.target = target.as_ref().map(Arc::downgrade);
            edge_guard.target_node_ptr = tgt_node_ptr;
        }
    }

    pub fn set_target_and_insert_at_index(edge: &LEdgeRef, target: Option<LPortRef>, index: usize) {
        let current_target = edge.lock().target();
        if let Some(current_target) = current_target {
            let mut port = current_target.lock();
            remove_arc(port.incoming_edges_mut(), edge);
        }

        let tgt_node_ptr = if let Some(target_ref) = &target {
            let mut port = target_ref.lock();
            if index > port.incoming_edges().len() {
                panic!("index out of bounds");
            }
            port.incoming_edges_mut().insert(index, edge.clone());
            port.owner_node_ptr()
        } else {
            0
        };

        {
            let mut edge_guard = edge.lock();
            edge_guard.target = target.as_ref().map(Arc::downgrade);
            edge_guard.target_node_ptr = tgt_node_ptr;
        }
    }

    #[inline]
    pub fn is_self_loop(&self) -> bool {
        // Fast-reject non-self-loops (99.9%+ of edges) with zero weak upgrades or locks.
        // Confirm actual matches via live Weak::upgrade to remain 100% ABA-safe.
        if self.source_node_ptr == 0 || self.source_node_ptr != self.target_node_ptr {
            return false;
        }
        match (self.source(), self.target()) {
            (Some(source), Some(target)) => {
                let source_node = source.lock().node();
                let target_node = target.lock().node();
                if let (Some(source_node), Some(target_node)) = (source_node, target_node) {
                    Arc::ptr_eq(&source_node, &target_node)
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    pub fn is_in_layer_edge(&self) -> bool {
        if self.is_self_loop() {
            return false;
        }
        let source = self.source();
        let target = self.target();
        if let (Some(source), Some(target)) = (source, target) {
            let source_layer = source
                .lock().node()
                .and_then(|node| node.lock().layer());
            let target_layer = target
                .lock().node()
                .and_then(|node| node.lock().layer());
            if let (Some(source_layer), Some(target_layer)) = (source_layer, target_layer) {
                return Arc::ptr_eq(&source_layer, &target_layer);
            }
        }
        false
    }

    pub fn other_port(&self, port: &LPortRef) -> LPortRef {
        if let Some(source) = self.source() {
            if Arc::ptr_eq(&source, port) {
                return self.target().expect("target missing");
            }
        }
        if let Some(target) = self.target() {
            if Arc::ptr_eq(&target, port) {
                return self.source().expect("source missing");
            }
        }
        panic!("port must be either the source port or target port of the edge");
    }

    pub fn other_node(&self, node: &LNodeRef) -> LNodeRef {
        let source = self
            .source()
            .and_then(|port| port.lock().node());
        let target = self
            .target()
            .and_then(|port| port.lock().node());
        if let Some(ref source) = source {
            if Arc::ptr_eq(source, node) {
                return target.clone().expect("target missing");
            }
        }
        if let Some(ref target) = target {
            if Arc::ptr_eq(target, node) {
                return source.clone().expect("source missing");
            }
        }
        panic!("node must either be the source node or target node of the edge");
    }

    pub fn reverse(edge: &LEdgeRef, layered_graph: &LGraphRef, adapt_ports: bool) {
        let (old_source, old_target) = {
            let edge_guard = edge.lock();
            (
                edge_guard.source(),
                edge_guard.target(),
            )
        };

        LEdge::set_source(edge, None);
        LEdge::set_target(edge, None);

        if let Some(old_target) = old_target {
            let use_collector = adapt_ports
                && old_target
                    .lock()
                    .get_property(InternalProperties::INPUT_COLLECT)
                    .unwrap_or(false);
            if use_collector {
                // The port must not stay locked: `provide_collector_port` looks at every
                // port of the node, and this port is one of them.
                let node = old_target.lock().node();
                if let Some(node) = node {
                    let port = LGraphUtil::provide_collector_port(
                        layered_graph,
                        &node,
                        PortType::Output,
                        PortSide::East,
                    );
                    LEdge::set_source(edge, Some(port));
                }
            } else {
                LEdge::set_source(edge, Some(old_target));
            }
        }

        if let Some(old_source) = old_source {
            let use_collector = adapt_ports
                && old_source
                    .lock()
                    .get_property(InternalProperties::OUTPUT_COLLECT)
                    .unwrap_or(false);
            if use_collector {
                let node = old_source.lock().node();
                if let Some(node) = node {
                    let port = LGraphUtil::provide_collector_port(
                        layered_graph,
                        &node,
                        PortType::Input,
                        PortSide::West,
                    );
                    LEdge::set_target(edge, Some(port));
                }
            } else {
                LEdge::set_target(edge, Some(old_source));
            }
        }

        {
            let mut edge_guard = edge.lock();
            for label in &edge_guard.labels {
                {
                    let mut label_guard = label.lock();
                    let placement = label_guard
                        .get_property(LayeredOptions::EDGE_LABELS_PLACEMENT)
                        .unwrap_or(EdgeLabelPlacement::Center);
                    match placement {
                        EdgeLabelPlacement::Tail => {
                            label_guard.set_property(
                                LayeredOptions::EDGE_LABELS_PLACEMENT,
                                Some(EdgeLabelPlacement::Head),
                            );
                        }
                        EdgeLabelPlacement::Head => {
                            label_guard.set_property(
                                LayeredOptions::EDGE_LABELS_PLACEMENT,
                                Some(EdgeLabelPlacement::Tail),
                            );
                        }
                        _ => {}
                    }
                }
            }

            let reversed = edge_guard
                .get_property(InternalProperties::REVERSED)
                .unwrap_or(false);
            edge_guard.set_property(InternalProperties::REVERSED, Some(!reversed));
            edge_guard.bend_points = KVectorChain::reverse(&edge_guard.bend_points);
        }
    }

    pub fn get_property<T: Clone + Send + Sync + 'static>(
        &self,
        property: &Property<T>,
    ) -> Option<T> {
        self.element.get_property(property)
    }

    pub fn set_property<T: Clone + Send + Sync + 'static>(
        &mut self,
        property: &Property<T>,
        value: Option<T>,
    ) {
        self.element.set_property(property, value);
    }

    // --- Typed property accessors (read-only, &self) ---

    pub fn origin(&self) -> Option<Origin> {
        self.element.properties().get_property(InternalProperties::ORIGIN)
    }

    pub fn junction_points(&self) -> Option<KVectorChain> {
        self.element.properties().get_property(LayeredOptions::JUNCTION_POINTS)
    }

    pub fn is_reversed(&self) -> bool {
        self.element
            .properties()
            .get_property(InternalProperties::REVERSED)
            .unwrap_or(false)
    }

    pub fn priority_straightness(&self) -> i32 {
        self.element
            .properties()
            .get_property(LayeredOptions::PRIORITY_STRAIGHTNESS)
            .unwrap_or(0)
    }

    pub fn edge_thickness(&self) -> f64 {
        self.element
            .properties()
            .get_property(CoreOptions::EDGE_THICKNESS)
            .unwrap_or(0.0)
    }

    pub fn model_order(&self) -> Option<i32> {
        self.element.properties().get_property(InternalProperties::MODEL_ORDER)
    }

    pub fn designation(&self) -> Option<String> {
        if let Some(label) = self.labels.first() {
            {
                let label_guard = label.lock();
                if !label_guard.text().is_empty() {
                    return Some(label_guard.text().to_owned());
                }
            }
        }
        self.element.get_designation()
    }

}

impl fmt::Display for LEdge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("e_")?;
        if let Some(designation) = self.designation() {
            f.write_str(&designation)?;
        }
        if let (Some(source), Some(target)) = (self.source(), self.target()) {
            {
                let source_guard = source.lock();
                f.write_str(" ")?;
                f.write_str(&source_guard.designation())?;
                if let Some(source_node) = source_guard.node() {
                    {
                        let source_node_guard = source_node.lock();
                        write!(f, "[{}]", source_node_guard)?;
                    }
                }
            }
            f.write_str(" -> ")?;
            {
                let target_guard = target.lock();
                f.write_str(&target_guard.designation())?;
                if let Some(target_node) = target_guard.node() {
                    {
                        let target_node_guard = target_node.lock();
                        write!(f, "[{}]", target_node_guard)?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::org::eclipse::elk::alg::layered::graph::{LGraph, LNode, LPort};

    #[test]
    fn reverse_with_adapted_ports_moves_the_edge_to_the_other_collector_ports() {
        // With `mergeEdges`, all incoming edges of a node share one port and all outgoing
        // edges another. An edge that is reversed there moves to the collector port of the
        // other kind. Looking for that port must not block on the port that the edge leaves.
        let (sender, receiver) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            crate::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout();
            let graph = LGraph::new();
            let source_node = LNode::new(&graph);
            let target_node = LNode::new(&graph);
            let source_port = LPort::new();
            let target_port = LPort::new();
            LPort::set_node(&source_port, Some(source_node.clone()));
            LPort::set_node(&target_port, Some(target_node.clone()));
            source_port
                .lock()
                .set_property(InternalProperties::OUTPUT_COLLECT, Some(true));
            target_port
                .lock()
                .set_property(InternalProperties::INPUT_COLLECT, Some(true));
            let edge = LEdge::new();
            LEdge::set_source(&edge, Some(source_port.clone()));
            LEdge::set_target(&edge, Some(target_port.clone()));

            LEdge::reverse(&edge, &graph, true);

            let (new_source, new_target) = {
                let edge_guard = edge.lock();
                (edge_guard.source().unwrap(), edge_guard.target().unwrap())
            };
            let on_node = |port: &LPortRef, node: &LNodeRef| {
                port.lock()
                    .node()
                    .is_some_and(|owner| Arc::ptr_eq(&owner, node))
            };
            let collects = |port: &LPortRef, property| {
                port.lock().get_property(property).unwrap_or(false)
            };
            let _ = sender.send((
                on_node(&new_source, &target_node),
                collects(&new_source, InternalProperties::OUTPUT_COLLECT),
                !Arc::ptr_eq(&new_source, &target_port),
                on_node(&new_target, &source_node),
                collects(&new_target, InternalProperties::INPUT_COLLECT),
                !Arc::ptr_eq(&new_target, &source_port),
                target_node.lock().ports().len(),
                source_node.lock().ports().len(),
            ));
        });
        let result = receiver
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("reversing the edge did not finish");
        assert_eq!(result, (true, true, true, true, true, true, 2, 2));
    }

    #[test]
    fn is_self_loop_tracks_cached_owner_ptrs_on_port_moves() {
        let g = LGraph::new();
        let n1 = LNode::new(&g);
        let n2 = LNode::new(&g);
        let p1 = LPort::new();
        let p2 = LPort::new();
        let e = LEdge::new();

        // Detached ports cannot form a self-loop.
        LEdge::set_source(&e, Some(p1.clone()));
        LEdge::set_target(&e, Some(p2.clone()));
        assert!(!e.lock().is_self_loop());

        // Attach to distinct nodes -> not a self-loop.
        LPort::set_node(&p1, Some(n1.clone()));
        LPort::set_node(&p2, Some(n2.clone()));
        assert!(!e.lock().is_self_loop());

        // Move p2 onto n1 -> becomes a self-loop immediately.
        LPort::set_node(&p2, Some(n1.clone()));
        assert!(e.lock().is_self_loop());

        // Detach p1 -> no longer a self-loop.
        LPort::set_node(&p1, None);
        assert!(!e.lock().is_self_loop());

        // Move p1 back onto n1 -> self-loop again.
        LPort::set_node(&p1, Some(n1.clone()));
        assert!(e.lock().is_self_loop());
        drop(n1);
        assert!(!e.lock().is_self_loop());
    }
}
