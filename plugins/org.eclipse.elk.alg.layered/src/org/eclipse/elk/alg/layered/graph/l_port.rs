use std::fmt;
use std::sync::{Arc, Weak};
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::elk_mutex::Mutex;

use org_eclipse_elk_core::org::eclipse::elk::core::math::kvector::KVector;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property;

use crate::org::eclipse::elk::alg::layered::options::{InternalProperties, LayeredOptions, Origin};

use super::{
    index_of_arc, remove_arc, LEdgeRef, LLabelRef, LMargin, LNodeRef, LNodeWeak, LPortRef, LShape,
};

pub struct LPort {
    self_ref: Weak<Mutex<LPort>>,
    shape: LShape,
    owner: Option<LNodeWeak>,
    owner_node_ptr: usize,
    side: PortSide,
    anchor: KVector,
    explicitly_supplied_port_anchor: bool,
    margin: LMargin,
    labels: Vec<LLabelRef>,
    incoming_edges: Vec<LEdgeRef>,
    outgoing_edges: Vec<LEdgeRef>,
    connected_to_external_nodes: bool,
}

impl LPort {
    pub fn new() -> LPortRef {
        Arc::new_cyclic(|weak| {
            Mutex::new(LPort {
                self_ref: weak.clone(),
                shape: LShape::new(),
                owner: None,
                owner_node_ptr: 0,
                side: PortSide::Undefined,
                anchor: KVector::new(),
                explicitly_supplied_port_anchor: false,
                margin: LMargin::new(),
                labels: Vec::new(),
                incoming_edges: Vec::new(),
                outgoing_edges: Vec::new(),
                connected_to_external_nodes: true,
            })
        })
    }

    pub fn shape(&mut self) -> &mut LShape {
        &mut self.shape
    }

    pub fn node(&self) -> Option<LNodeRef> {
        self.owner.as_ref().and_then(|owner| owner.upgrade())
    }

    #[inline]
    pub(crate) fn owner_node_ptr(&self) -> usize {
        self.owner_node_ptr
    }

    pub fn set_node(port: &LPortRef, node: Option<LNodeRef>) {
        let current_owner = port.lock().node();
        if let (Some(current_owner), Some(new_owner)) = (&current_owner, &node) {
            if Arc::ptr_eq(current_owner, new_owner) {
                return;
            }
        }

        if let Some(current_owner) = current_owner {
            {
                let mut owner = current_owner.lock();
                remove_arc(owner.ports_mut(), port);
                owner.invalidate_port_side_cache();
            }
        }

        let new_node_ptr = node.as_ref().map_or(0, |n| Arc::as_ptr(n) as usize);
        let (outgoing_to_update, incoming_to_update) = {
            let mut port_guard = port.lock();
            port_guard.owner = node.as_ref().map(Arc::downgrade);
            port_guard.owner_node_ptr = new_node_ptr;
            let out = if port_guard.outgoing_edges.is_empty() {
                Vec::new()
            } else {
                port_guard.outgoing_edges.clone()
            };
            let inc = if port_guard.incoming_edges.is_empty() {
                Vec::new()
            } else {
                port_guard.incoming_edges.clone()
            };
            (out, inc)
        };

        for edge in outgoing_to_update {
            edge.lock().set_source_node_ptr_cached(new_node_ptr);
        }
        for edge in incoming_to_update {
            edge.lock().set_target_node_ptr_cached(new_node_ptr);
        }

        if let Some(new_owner) = node {
            {
                let mut owner = new_owner.lock();
                owner.ports_mut().push(port.clone());
                owner.invalidate_port_side_cache();
            }
        }
    }

    pub fn side(&self) -> PortSide {
        self.side
    }

    pub fn set_side(&mut self, side: PortSide) {
        self.side = side;
        if !self.explicitly_supplied_port_anchor {
            let size = self.shape.size_ref();
            match self.side {
                PortSide::North => {
                    self.anchor.x = size.x / 2.0;
                    self.anchor.y = 0.0;
                }
                PortSide::East => {
                    self.anchor.x = size.x;
                    self.anchor.y = size.y / 2.0;
                }
                PortSide::South => {
                    self.anchor.x = size.x / 2.0;
                    self.anchor.y = size.y;
                }
                PortSide::West => {
                    self.anchor.x = 0.0;
                    self.anchor.y = size.y / 2.0;
                }
                PortSide::Undefined => {}
            }
        }
    }

    pub fn anchor(&mut self) -> &mut KVector {
        &mut self.anchor
    }

    pub fn anchor_ref(&self) -> &KVector {
        &self.anchor
    }

    pub fn is_explicitly_supplied_port_anchor(&self) -> bool {
        self.explicitly_supplied_port_anchor
    }

    pub fn set_explicitly_supplied_port_anchor(&mut self, fixed: bool) {
        self.explicitly_supplied_port_anchor = fixed;
    }

    pub fn absolute_anchor(&self) -> Option<KVector> {
        let owner = self.node()?;
        let mut owner_guard = owner.lock();
        let mut sum = KVector::new();
        let owner_pos = owner_guard.shape().position_ref();
        let port_pos = self.shape.position_ref();
        sum.x = owner_pos.x + port_pos.x + self.anchor.x;
        sum.y = owner_pos.y + port_pos.y + self.anchor.y;
        Some(sum)
    }

    pub fn margin(&mut self) -> &mut LMargin {
        &mut self.margin
    }

    pub fn labels(&self) -> &Vec<LLabelRef> {
        &self.labels
    }

    pub fn labels_mut(&mut self) -> &mut Vec<LLabelRef> {
        &mut self.labels
    }

    pub fn name(&self) -> Option<String> {
        self.labels
            .first()
            .map(|label| label.lock().text().to_owned())
    }

    pub fn degree(&self) -> usize {
        self.incoming_edges.len() + self.outgoing_edges.len()
    }

    pub fn net_flow(&self) -> isize {
        self.incoming_edges.len() as isize - self.outgoing_edges.len() as isize
    }

    pub fn incoming_edges(&self) -> &Vec<LEdgeRef> {
        &self.incoming_edges
    }

    pub fn incoming_edges_mut(&mut self) -> &mut Vec<LEdgeRef> {
        &mut self.incoming_edges
    }

    pub fn outgoing_edges(&self) -> &Vec<LEdgeRef> {
        &self.outgoing_edges
    }

    pub fn outgoing_edges_mut(&mut self) -> &mut Vec<LEdgeRef> {
        &mut self.outgoing_edges
    }

    pub fn connected_edges(&self) -> Vec<LEdgeRef> {
        let mut edges = Vec::with_capacity(self.incoming_edges.len() + self.outgoing_edges.len());
        edges.extend(self.incoming_edges.iter().cloned());
        edges.extend(self.outgoing_edges.iter().cloned());
        edges
    }

    pub fn is_connected_to_external_nodes(&self) -> bool {
        self.connected_to_external_nodes
    }

    pub fn set_connected_to_external_nodes(&mut self, connected: bool) {
        self.connected_to_external_nodes = connected;
    }

    pub fn predecessor_ports(&self) -> Vec<LPortRef> {
        self.incoming_edges
            .iter()
            .filter_map(|edge| edge.lock().source())
            .collect()
    }

    pub fn successor_ports(&self) -> Vec<LPortRef> {
        self.outgoing_edges
            .iter()
            .filter_map(|edge| edge.lock().target())
            .collect()
    }

    pub fn connected_ports(&self) -> Vec<LPortRef> {
        let mut ports = self.predecessor_ports();
        ports.extend(self.successor_ports());
        ports
    }

    pub fn index(&self) -> Option<usize> {
        let port_ref = self.self_ref.upgrade()?;
        let owner = self.owner.as_ref()?.upgrade()?;
        let owner_guard = owner.lock();
        index_of_arc(owner_guard.ports(), &port_ref)
    }

    pub fn get_property<T: Clone + Send + Sync + 'static>(
        &self,
        property: &Property<T>,
    ) -> Option<T> {
        self.shape.get_property(property)
    }

    pub fn set_property<T: Clone + Send + Sync + 'static>(
        &mut self,
        property: &Property<T>,
        value: Option<T>,
    ) {
        self.shape.set_property(property, value);
    }

    // --- Typed property accessors (read-only, &self) ---

    pub fn origin(&self) -> Option<Origin> {
        self.shape.get_property(InternalProperties::ORIGIN)
    }

    pub fn port_dummy(&self) -> Option<LNodeRef> {
        self.shape.get_property(InternalProperties::PORT_DUMMY).and_then(|value| value.upgrade())
    }

    pub fn inside_connections(&self) -> bool {
        self.shape
            .get_property(InternalProperties::INSIDE_CONNECTIONS)
            .unwrap_or(false)
    }

    pub fn port_index(&self) -> Option<i32> {
        self.shape.get_property(LayeredOptions::PORT_INDEX)
    }

    pub fn designation(&self) -> String {
        if let Some(label) = self.labels.first() {
            {
                let label_guard = label.lock();
                if !label_guard.text().is_empty() {
                    return label_guard.text().to_owned();
                }
            }
        }
        if let Some(id) = self.shape.graph_element_ref().get_designation() {
            return id;
        }
        self.index()
            .map(|idx| idx.to_string())
            .unwrap_or_else(|| "-1".to_owned())
    }

}

impl fmt::Display for LPort {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("p_")?;
        f.write_str(&self.designation())?;

        let self_ref = self.self_ref.upgrade();
        if let Some(owner) = self.node() {
            {
                let owner_guard = owner.lock();
                write!(f, "[{}]", owner_guard)?;
            }
        }

        if self.incoming_edges.len() == 1 && self.outgoing_edges.is_empty() {
            if let Some(edge) = self.incoming_edges.first() {
                {
                    let edge_guard = edge.lock();
                    if let Some(source) = edge_guard.source() {
                        if self_ref
                            .as_ref()
                            .map(|self_ref| !Arc::ptr_eq(&source, self_ref))
                            .unwrap_or(true)
                        {
                            {
                                let source_guard = source.lock();
                                f.write_str(" << ")?;
                                f.write_str(&source_guard.designation())?;
                                if let Some(source_owner) = source_guard.node() {
                                    {
                                        let source_owner_guard = source_owner.lock();
                                        write!(f, "[{}]", source_owner_guard)?;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        if self.incoming_edges.is_empty() && self.outgoing_edges.len() == 1 {
            if let Some(edge) = self.outgoing_edges.first() {
                {
                    let edge_guard = edge.lock();
                    if let Some(target) = edge_guard.target() {
                        if self_ref
                            .as_ref()
                            .map(|self_ref| !Arc::ptr_eq(&target, self_ref))
                            .unwrap_or(true)
                        {
                            {
                                let target_guard = target.lock();
                                f.write_str(" >> ")?;
                                f.write_str(&target_guard.designation())?;
                                if let Some(target_owner) = target_guard.node() {
                                    {
                                        let target_owner_guard = target_owner.lock();
                                        write!(f, "[{}]", target_owner_guard)?;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        Ok(())
    }
}
