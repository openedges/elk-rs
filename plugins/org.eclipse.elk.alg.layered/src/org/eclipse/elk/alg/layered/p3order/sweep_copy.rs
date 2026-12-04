use std::sync::Arc;

use org_eclipse_elk_core::org::eclipse::elk::core::options::port_constraints::PortConstraints;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;

use crate::org::eclipse::elk::alg::layered::graph::{
    LGraph, LGraphRef, LNodeRef, LPortRef, LayerRef, NodeType,
};
use crate::org::eclipse::elk::alg::layered::options::{InternalProperties, LayeredOptions, Origin};
use crate::org::eclipse::elk::alg::layered::p3order::cross_min_snapshot::CrossMinSnapshot;

/// Snapshot of node and port orderings using compact u32 indices.
///
/// Stores flat node indices and port IDs from [`CrossMinSnapshot`] instead of
/// `Arc` references.  This makes `copy_from_sweep` a pure `u32` memcpy with
/// zero `Arc` refcounting.
#[derive(Clone)]
pub struct SweepCopy {
    /// Flat node indices (from CrossMinSnapshot) per layer.
    node_order: Vec<Vec<u32>>,
    /// Port IDs (graph_element().id) per node per layer (non-deferred fallback).
    port_orders: Vec<Vec<Vec<u32>>>,
    /// Flat snapshot of `CrossMinSnapshot::live_port_ids` when `deferred_port_sync` is active.
    /// Replaces ~N separate heap `Vec<u32>` allocations with a single contiguous buffer.
    flat_live_ports: Vec<u32>,
}

impl SweepCopy {
    pub fn new(node_order_in: &[Vec<LNodeRef>], snapshot: &CrossMinSnapshot) -> Self {
        let node_order: Vec<Vec<u32>> = node_order_in
            .iter()
            .map(|layer| {
                layer
                    .iter()
                    .map(|node| snapshot.node_flat_index(node))
                    .collect()
            })
            .collect();

        if snapshot.deferred_port_sync() {
            let mut flat_live_ports = Vec::new();
            snapshot.copy_all_live_ports(&mut flat_live_ports);
            return SweepCopy {
                node_order,
                port_orders: Vec::new(),
                flat_live_ports,
            };
        }

        let port_orders: Vec<Vec<Vec<u32>>> = node_order_in
            .iter()
            .enumerate()
            .map(|(i, layer)| {
                layer
                    .iter()
                    .enumerate()
                    .map(|(j, node)| {
                        let flat = node_order[i][j];
                        if snapshot.node_ports_immutable_order(flat) {
                            snapshot.node_ports(flat).to_vec()
                        } else {
                            let node_guard = node.lock();
                            node_guard
                                .ports()
                                .iter()
                                .map(|p| snapshot.port_id(p))
                                .collect()
                        }
                    })
                    .collect()
            })
            .collect();

        SweepCopy {
            node_order,
            port_orders,
            flat_live_ports: Vec::new(),
        }
    }

    pub(crate) fn save_indexed(
        slot: &mut Option<Self>,
        order: &[Vec<u32>],
        snapshot: &CrossMinSnapshot,
    ) {
        let saved = slot.get_or_insert_with(|| Self {
            node_order: Vec::new(),
            port_orders: Vec::new(),
            flat_live_ports: Vec::new(),
        });
        saved.node_order.resize_with(order.len(), Vec::new);
        saved.node_order.truncate(order.len());
        for (out, layer) in saved.node_order.iter_mut().zip(order) {
            out.clone_from(layer);
        }
        saved.port_orders.clear();
        snapshot.copy_all_live_ports(&mut saved.flat_live_ports);
    }

    /// Reuse existing allocations to copy from a new node order.
    pub fn copy_from(&mut self, node_order_in: &[Vec<LNodeRef>], snapshot: &CrossMinSnapshot) {
        let target_len = node_order_in.len();

        // Reuse outer + inner Vec allocations for node_order
        self.node_order.resize_with(target_len, Vec::new);
        self.node_order.truncate(target_len);
        for (i, layer) in node_order_in.iter().enumerate() {
            self.node_order[i].clear();
            self.node_order[i]
                .extend(layer.iter().map(|n| snapshot.node_flat_index(n)));
        }

        if snapshot.deferred_port_sync() {
            self.port_orders.clear();
            snapshot.copy_all_live_ports(&mut self.flat_live_ports);
            return;
        }
        self.flat_live_ports.clear();

        // Reuse all 3 levels of Vec allocations for port_orders
        self.port_orders.resize_with(target_len, Vec::new);
        self.port_orders.truncate(target_len);
        for (i, layer) in node_order_in.iter().enumerate() {
            let inner = &mut self.port_orders[i];
            inner.resize_with(layer.len(), Vec::new);
            inner.truncate(layer.len());
            for (j, node) in layer.iter().enumerate() {
                let flat = self.node_order[i][j];
                if snapshot.node_ports_immutable_order(flat) {
                    inner[j].clear();
                    inner[j].extend_from_slice(snapshot.node_ports(flat));
                } else {
                    inner[j].clear();
                    let node_guard = node.lock();
                    inner[j].extend(node_guard.ports().iter().map(|p| snapshot.port_id(p)));
                }
            }
        }
    }

    /// Reuse existing allocations to copy from another SweepCopy.
    ///
    /// This is now a pure `u32` memcpy — no `Arc` refcounting at all.
    pub fn copy_from_sweep(&mut self, source: &SweepCopy) {
        let target_len = source.node_order.len();

        // Reuse outer + inner Vec allocations for node_order
        self.node_order.resize_with(target_len, Vec::new);
        self.node_order.truncate(target_len);
        for (i, layer) in source.node_order.iter().enumerate() {
            self.node_order[i].clear();
            self.node_order[i].extend_from_slice(layer);
        }

        if !source.flat_live_ports.is_empty() {
            self.port_orders.clear();
            self.flat_live_ports.clear();
            self.flat_live_ports.extend_from_slice(&source.flat_live_ports);
            return;
        }
        self.flat_live_ports.clear();

        // Reuse all 3 levels of Vec allocations for port_orders — copy from source's saved snapshot
        let source_port_len = source.port_orders.len();
        self.port_orders.resize_with(source_port_len, Vec::new);
        self.port_orders.truncate(source_port_len);
        for (i, layer_ports) in source.port_orders.iter().enumerate() {
            let inner = &mut self.port_orders[i];
            inner.resize_with(layer_ports.len(), Vec::new);
            inner.truncate(layer_ports.len());
            for (j, ports) in layer_ports.iter().enumerate() {
                inner[j].clear();
                inner[j].extend_from_slice(ports);
            }
        }
    }

    /// Get the node order as flat node indices.
    pub fn node_indices(&self) -> &Vec<Vec<u32>> {
        &self.node_order
    }

    pub fn transfer_node_and_port_orders_to_graph(
        &self,
        l_graph: &LGraphRef,
        set_port_constraints: bool,
        snapshot: &CrossMinSnapshot,
    ) {
        let layers = {
            let graph_guard = l_graph.lock();
            graph_guard.layers().clone()
        };
        self.apply_to_layers(&layers, set_port_constraints, snapshot);
    }

    pub fn transfer_node_and_port_orders_to_graph_guard(
        &self,
        graph: &mut LGraph,
        set_port_constraints: bool,
        snapshot: &CrossMinSnapshot,
    ) {
        let layers = graph.layers().clone();
        self.apply_to_layers(&layers, set_port_constraints, snapshot);
    }

    fn apply_to_layers(
        &self,
        layers: &[LayerRef],
        set_port_constraints: bool,
        snapshot: &CrossMinSnapshot,
    ) {
        let mut update_port_order: Vec<LNodeRef> = Vec::new();

        for (layer_index, layer_ref) in layers.iter().enumerate() {
            let mut north_south_port_dummies: Vec<LNodeRef> = Vec::new();
            let node_count = self
                .node_order
                .get(layer_index)
                .map(|layer| layer.len())
                .unwrap_or(0);
            for node_index in 0..node_count {
                let flat_idx = self.node_order[layer_index][node_index];
                let node = snapshot.node_ref(flat_idx).clone();
                // Single node lock for id, type check, port orders, and constraints
                {
                    let mut node_guard = node.lock();
                    node_guard.shape().graph_element().id = node_index as i32;
                    if node_guard.node_type() == NodeType::NorthSouthPort {
                        north_south_port_dummies.push(node.clone());
                    }
                    node_guard.ports_mut().clear();
                    if !self.flat_live_ports.is_empty() {
                        let (s, e) = snapshot.node_port_range(flat_idx);
                        for &pid in &self.flat_live_ports[s..e] {
                            if let Some(port_ref) = snapshot.port_ref_opt(pid) {
                                node_guard.ports_mut().push(port_ref.clone());
                            }
                        }
                    } else if let Some(ports) = self
                        .port_orders
                        .get(layer_index)
                        .and_then(|layer_ports| layer_ports.get(node_index))
                    {
                        for &pid in ports {
                            if let Some(port_ref) = snapshot.port_ref_opt(pid) {
                                node_guard.ports_mut().push(port_ref.clone());
                            }
                        }
                    }
                    if node_guard.are_port_sides_cached()
                        && (!snapshot.node_ports_sorted_by_side(flat_idx)
                            || snapshot.live_ports_side_dirty())
                    {
                        node_guard.cache_port_sides();
                    }
                    if set_port_constraints {
                        let constraints = node_guard
                            .get_property(LayeredOptions::PORT_CONSTRAINTS)
                            .unwrap_or(PortConstraints::Undefined);
                        if !constraints.is_order_fixed() {
                            node_guard.set_property(
                                LayeredOptions::PORT_CONSTRAINTS,
                                Some(PortConstraints::FixedOrder),
                            );
                        }
                    }
                }

                {
                    let mut layer_guard = layer_ref.lock();
                    if node_index < layer_guard.nodes().len() {
                        layer_guard.nodes_mut()[node_index] = node.clone();
                    } else {
                        layer_guard.nodes_mut().push(node.clone());
                    }
                }
            }

            for dummy in north_south_port_dummies {
                if let Some(origin) = assert_correct_port_sides(&dummy) {
                    push_unique(&mut update_port_order, &origin);
                    push_unique(&mut update_port_order, &dummy);
                }
            }
        }

        for node in update_port_order {
            {
                let mut node_guard = node.lock();
                let constraints = node_guard
                    .get_property(LayeredOptions::PORT_CONSTRAINTS)
                    .unwrap_or(PortConstraints::Undefined);
                sort_ports_combined(node_guard.ports_mut(), constraints);
                node_guard.cache_port_sides();
            }
        }
    }
}

fn assert_correct_port_sides(dummy: &LNodeRef) -> Option<LNodeRef> {
    // Batch-extract dummy data in a single lock
    let (origin, dummy_ports, dummy_id) = {
        let mut node_guard = dummy.lock();
        let origin = node_guard
            .get_property(InternalProperties::IN_LAYER_LAYOUT_UNIT).and_then(|value| value.upgrade())?;
        let ports = node_guard.ports().clone();
        let id = node_guard.shape().graph_element().id;
        (origin, ports, id)
    };
    // Batch-extract origin data in a single lock (constraints, id, ports)
    let (origin_constraints, origin_id, ports) = {
        let mut origin_guard = origin.lock();
        let c = origin_guard
            .get_property(LayeredOptions::PORT_CONSTRAINTS)
            .unwrap_or(PortConstraints::Undefined);
        let id = origin_guard.shape().graph_element().id;
        let p = origin_guard.ports().clone();
        (c, id, p)
    };
    if origin_constraints.is_pos_fixed() {
        return Some(origin);
    }
    let dummy_port = dummy_ports.first()?.clone();
    let dummy_origin_port = {
        let port_guard = dummy_port.lock();
        port_guard.get_property(InternalProperties::ORIGIN)
            .and_then(|origin| match origin {
                Origin::LPort(port) => Some(port),
                _ => None,
            })
    };
    let Some(dummy_origin_port) = dummy_origin_port else {
        return Some(origin);
    };
    for port in ports {
        if Arc::ptr_eq(&port, &dummy_origin_port) {
            {
                let mut port_guard = port.lock();
                let side = port_guard.side();
                if side == PortSide::North && dummy_id > origin_id {
                    port_guard.set_side(PortSide::South);
                    if port_guard.is_explicitly_supplied_port_anchor() {
                        let port_height = port_guard.shape().size_ref().y;
                        let anchor_y = port_guard.anchor_ref().y;
                        port_guard.anchor().y = port_height - anchor_y;
                    }
                } else if side == PortSide::South && origin_id > dummy_id {
                    port_guard.set_side(PortSide::North);
                    if port_guard.is_explicitly_supplied_port_anchor() {
                        let port_height = port_guard.shape().size_ref().y;
                        let anchor_y = port_guard.anchor_ref().y;
                        port_guard.anchor().y = -(port_height - anchor_y);
                    }
                }
            }
            break;
        }
    }
    Some(origin)
}

fn push_unique(list: &mut Vec<LNodeRef>, node: &LNodeRef) {
    if list.iter().any(|existing| Arc::ptr_eq(existing, node)) {
        return;
    }
    list.push(node.clone());
}

fn sort_ports_combined(ports: &mut [LPortRef], constraints: PortConstraints) {
    ports.sort_by(|p1, p2| compare_ports(p1, p2, constraints));
}

fn compare_ports(p1: &LPortRef, p2: &LPortRef, constraints: PortConstraints) -> std::cmp::Ordering {
    use org_eclipse_elk_core::org::eclipse::elk::core::math::kvector::KVector;

    // Batch-extract all needed data from each port in a single lock
    let extract = |port: &LPortRef| -> (PortSide, Option<i32>, KVector) {
        let mut port_guard = port.lock();
        let side = port_guard.side();
        let idx = if constraints == PortConstraints::FixedOrder {
            port_guard.get_property(LayeredOptions::PORT_INDEX)
        } else {
            None
        };
        let pos = *port_guard.shape().position_ref();
        (side, idx, pos)
    };
    let (side1, idx1, pos1) = extract(p1);
    let (side2, idx2, pos2) = extract(p2);

    let side_cmp = side1.cmp(&side2);
    if side_cmp != std::cmp::Ordering::Equal {
        return side_cmp;
    }

    if !constraints.is_order_fixed() {
        return std::cmp::Ordering::Equal;
    }

    if constraints == PortConstraints::FixedOrder {
        if let (Some(i1), Some(i2)) = (idx1, idx2) {
            if i1 != i2 {
                return i1.cmp(&i2);
            }
        }
    }

    match side1 {
        PortSide::North => pos1
            .x
            .partial_cmp(&pos2.x)
            .unwrap_or(std::cmp::Ordering::Equal),
        PortSide::East => pos1
            .y
            .partial_cmp(&pos2.y)
            .unwrap_or(std::cmp::Ordering::Equal),
        PortSide::South => pos2
            .x
            .partial_cmp(&pos1.x)
            .unwrap_or(std::cmp::Ordering::Equal),
        PortSide::West => pos2
            .y
            .partial_cmp(&pos1.y)
            .unwrap_or(std::cmp::Ordering::Equal),
        PortSide::Undefined => std::cmp::Ordering::Equal,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use org_eclipse_elk_core::org::eclipse::elk::core::alg::ILayoutPhase;
    use org_eclipse_elk_core::org::eclipse::elk::core::options::edge_routing::EdgeRouting;
    use org_eclipse_elk_core::org::eclipse::elk::core::util::{BasicProgressMonitor, Random};

    use crate::org::eclipse::elk::alg::layered::graph::{LEdge, LNode, LPort, Layer};
    use crate::org::eclipse::elk::alg::layered::p3order::{
        CrossMinType, LayerSweepCrossingMinimizer,
    };
    use crate::org::eclipse::elk::alg::layered::plain_java_initialization::initialize_plain_java_layout;

    fn add_layer(graph: &LGraphRef) -> LayerRef {
        let layer = Layer::new(graph);
        graph.lock().layers_mut().push(layer.clone());
        layer
    }

    fn add_node(graph: &LGraphRef, layer: &LayerRef) -> LNodeRef {
        let node = LNode::new(graph);
        LNode::set_layer(&node, Some(layer.clone()));
        node
    }

    fn add_port(node: &LNodeRef, side: PortSide) -> LPortRef {
        let port = LPort::new();
        port.lock().set_side(side);
        LPort::set_node(&port, Some(node.clone()));
        port
    }

    fn connect(source: &LPortRef, target: &LPortRef) {
        let edge = LEdge::new();
        LEdge::set_source(&edge, Some(source.clone()));
        LEdge::set_target(&edge, Some(target.clone()));
    }

    #[test]
    fn deferred_port_sync_refreshes_port_side_cache_for_unsorted_ports() {
        initialize_plain_java_layout();
        for pre_cached in [false, true] {
            let graph = LGraph::new();
            {
                let mut g = graph.lock();
                g.set_property(InternalProperties::RANDOM, Some(Random::new(0)));
                g.set_property(LayeredOptions::EDGE_ROUTING, Some(EdgeRouting::Orthogonal));
            }

            let layer0 = add_layer(&graph);
            let layer1 = add_layer(&graph);
            let layer2 = add_layer(&graph);

            let l0_top = add_node(&graph, &layer0);
            let l0_bot = add_node(&graph, &layer0);
            let l0_top_east = add_port(&l0_top, PortSide::East);
            let l0_bot_east = add_port(&l0_bot, PortSide::East);

            // Node enters P3 with side-unsorted ports: [West(p0), East(p1), West(p2)].
            let mid = add_node(&graph, &layer1);
            mid.lock().set_property(
                LayeredOptions::PORT_CONSTRAINTS,
                Some(PortConstraints::Free),
            );
            let p0 = add_port(&mid, PortSide::West);
            let p1 = add_port(&mid, PortSide::East);
            let p2 = add_port(&mid, PortSide::West);
            if pre_cached {
                mid.lock().cache_port_sides();
            }

            let l2 = add_node(&graph, &layer2);
            let l2_west = add_port(&l2, PortSide::West);

            // Single-degree edges only, no N/S ports, no nested graph -> deferred_port_sync active.
            connect(&l0_bot_east, &p0);
            connect(&l0_top_east, &p2);
            connect(&p1, &l2_west);

            let mut minimizer = LayerSweepCrossingMinimizer::new(CrossMinType::Barycenter);
            let mut monitor = BasicProgressMonitor::new();
            minimizer.process(&mut graph.lock(), &mut monitor);

            let mut mid_guard = mid.lock();
            let actual_sides: Vec<PortSide> = mid_guard
                .ports()
                .iter()
                .map(|p| p.lock().side())
                .collect();
            assert_eq!(
                actual_sides,
                vec![PortSide::East, PortSide::West, PortSide::West],
                "P3 must sort mid's initially unsorted ports by side"
            );
            assert_eq!(
                mid_guard.are_port_sides_cached(),
                pre_cached,
                "P3 must preserve uncached state and refresh already-cached nodes"
            );
            let west_view = mid_guard.port_side_view(PortSide::West);
            assert_eq!(
                west_view.len(),
                2,
                "port_side_view(West) must not drop unsorted West port after deferred_port_sync"
            );
            assert!(west_view.iter().any(|p| Arc::ptr_eq(p, &p0)));
            assert!(west_view.iter().any(|p| Arc::ptr_eq(p, &p2)));
            let east_view = mid_guard.port_side_view(PortSide::East);
            assert_eq!(east_view.len(), 1);
            assert!(Arc::ptr_eq(&east_view[0], &p1));
        }
    }

    #[test]
    fn copy_from_clears_stale_port_orders_on_zero_port_deferred_snapshot() {
        // 1. Populate SweepCopy from a non-deferred snapshot that has ports.
        let graph_a = LGraph::new();
        let layer_a = add_layer(&graph_a);
        let node_a = add_node(&graph_a, &layer_a);
        let p0 = add_port(&node_a, PortSide::West);
        let p1 = add_port(&node_a, PortSide::East);
        p0.lock().shape().graph_element().id = 0;
        p1.lock().shape().graph_element().id = 1;
        node_a.lock().shape().graph_element().id = 0;

        let order_a = vec![vec![node_a.clone()]];
        let snap_a = CrossMinSnapshot::build(&order_a, 2);
        assert!(!snap_a.deferred_port_sync());

        let mut sweep = SweepCopy::new(&order_a, &snap_a);
        assert!(!sweep.port_orders.is_empty());

        // 2. Reuse the same SweepCopy with a 0-port deferred snapshot.
        let graph_b = LGraph::new();
        let layer_b = add_layer(&graph_b);
        let node_b = add_node(&graph_b, &layer_b);
        node_b.lock().shape().graph_element().id = 0;
        let order_b = vec![vec![node_b.clone()]];
        let mut snap_b = CrossMinSnapshot::build(&order_b, 0);
        snap_b.enable_deferred_port_sync();

        sweep.copy_from(&order_b, &snap_b);
        assert!(sweep.port_orders.is_empty());
        assert!(sweep.flat_live_ports.is_empty());

        // Verify applying to graph_b does not inject any stale ports even if snap has ports.
        sweep.transfer_node_and_port_orders_to_graph(&graph_b, false, &snap_b);
        assert!(node_b.lock().ports().is_empty());

        // 3. Also verify copy_from_sweep from a 0-port deferred SweepCopy clears stale port_orders.
        let mut sweep_from_non_deferred = SweepCopy::new(&order_a, &snap_a);
        assert!(!sweep_from_non_deferred.port_orders.is_empty());
        let zero_deferred_source = SweepCopy::new(&order_b, &snap_b);
        sweep_from_non_deferred.copy_from_sweep(&zero_deferred_source);
        assert!(sweep_from_non_deferred.port_orders.is_empty());
        assert!(sweep_from_non_deferred.flat_live_ports.is_empty());
    }
}
