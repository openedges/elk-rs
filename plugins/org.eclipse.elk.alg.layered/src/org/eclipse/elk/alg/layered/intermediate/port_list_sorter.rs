use std::cmp::Ordering;

use org_eclipse_elk_core::org::eclipse::elk::core::alg::i_layout_processor::ILayoutProcessor;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_constraints::PortConstraints;
use org_eclipse_elk_core::org::eclipse::elk::core::options::port_side::PortSide;
use org_eclipse_elk_core::org::eclipse::elk::core::util::java_math::java_double_compare;
use org_eclipse_elk_core::org::eclipse::elk::core::util::java_tim_sort::java_tim_sort;
use org_eclipse_elk_core::org::eclipse::elk::core::util::IElkProgressMonitor;

use crate::org::eclipse::elk::alg::layered::graph::{LGraph, LPortRef};
use crate::org::eclipse::elk::alg::layered::options::{
    InternalProperties, LayeredOptions, PortSortingStrategy,
};

pub struct PortListSorter;

impl Default for PortListSorter {
    fn default() -> Self {
        PortListSorter
    }
}

impl ILayoutProcessor<LGraph> for PortListSorter {
    fn process(&mut self, graph: &mut LGraph, monitor: &mut dyn IElkProgressMonitor) {
        monitor.begin("Port order processing", 1.0);

        let sorting_strategy = graph
            .get_property(LayeredOptions::PORT_SORTING_STRATEGY)
            .unwrap_or(PortSortingStrategy::InputOrder);

        let layers = graph.layers().clone();
        for layer in layers {
            let nodes = layer
                .lock().nodes().clone();

            for node in nodes {
                let constraints = node
                    .lock()
                    .get_property(LayeredOptions::PORT_CONSTRAINTS)
                    .unwrap_or(PortConstraints::Undefined);

                {
                    let mut node_guard = node.lock();
                    // Java `Collections.sort`. The comparator of the port degree answers 0 for
                    // two ports on different sides, so it is not a consistent order, and only
                    // the same algorithm gives the same result.
                    if constraints.is_order_fixed() {
                        java_tim_sort(node_guard.ports_mut(), |p1, p2| {
                            java_sign(compare_ports_combined(p1, p2, constraints))
                        });
                    } else if constraints.is_side_fixed() {
                        java_tim_sort(node_guard.ports_mut(), |p1, p2| {
                            java_sign(compare_port_side(p1, p2))
                        });
                        reverse_west_and_south_side(node_guard.ports_mut());

                        if sorting_strategy == PortSortingStrategy::PortDegree {
                            java_tim_sort(node_guard.ports_mut(), |p1, p2| {
                                java_sign(compare_port_degree_east_west(p1, p2))
                            });
                        }
                    }
                    node_guard.cache_port_sides();
                }
            }
        }

        monitor.done();
    }
}

fn compare_port_side(p1: &LPortRef, p2: &LPortRef) -> Ordering {
    let side1 = port_side(p1);
    let side2 = port_side(p2);
    side1.cmp(&side2)
}

fn compare_port_degree_east_west(p1: &LPortRef, p2: &LPortRef) -> Ordering {
    let side1 = port_side(p1);
    let side2 = port_side(p2);
    if side1 != side2 {
        return Ordering::Equal;
    }

    match side1 {
        PortSide::East => real_degree(p2, true).cmp(&real_degree(p1, true)),
        PortSide::West => real_degree(p1, false).cmp(&real_degree(p2, false)),
        _ => Ordering::Equal,
    }
}

fn compare_ports_combined(p1: &LPortRef, p2: &LPortRef, constraints: PortConstraints) -> Ordering {
    let side_cmp = compare_port_side(p1, p2);
    if side_cmp != Ordering::Equal {
        return side_cmp;
    }

    compare_fixed_order_and_pos(p1, p2, constraints)
}

fn compare_fixed_order_and_pos(
    p1: &LPortRef,
    p2: &LPortRef,
    constraints: PortConstraints,
) -> Ordering {
    let side1 = port_side(p1);
    let side2 = port_side(p2);
    if side1 != side2 || !constraints.is_order_fixed() {
        return Ordering::Equal;
    }

    if constraints == PortConstraints::FixedOrder {
        let idx1 = p1.lock().get_property(LayeredOptions::PORT_INDEX);
        let idx2 = p2.lock().get_property(LayeredOptions::PORT_INDEX);
        if let (Some(i1), Some(i2)) = (idx1, idx2) {
            // Java subtracts the two `int` values.
            let index_difference = i1.wrapping_sub(i2);
            if index_difference != 0 {
                return index_difference.cmp(&0);
            }
        }
    }

    let pos1 = *p1.lock().shape().position_ref();
    let pos2 = *p2.lock().shape().position_ref();
    match side1 {
        PortSide::North => java_double_compare(pos1.x, pos2.x),
        PortSide::East => java_double_compare(pos1.y, pos2.y),
        PortSide::South => java_double_compare(pos2.x, pos1.x),
        PortSide::West => java_double_compare(pos2.y, pos1.y),
        PortSide::Undefined => panic!("Port side is undefined"),
    }
}

fn reverse_west_and_south_side(ports: &mut [LPortRef]) {
    if ports.len() <= 1 {
        return;
    }

    let (south_low, south_high) = find_port_side_range(ports, PortSide::South);
    reverse_range(ports, south_low, south_high);

    let (west_low, west_high) = find_port_side_range(ports, PortSide::West);
    reverse_range(ports, west_low, west_high);
}

fn find_port_side_range(ports: &[LPortRef], side: PortSide) -> (usize, usize) {
    if ports.is_empty() {
        return (0, 0);
    }

    let mut current_side = port_side(&ports[0]);
    let lb = side_ordinal(side);
    let hb = lb + 1;
    let mut low_idx = 0;

    // Match Java: lowIdx < ports.size() - 1 (not ports.size())
    while low_idx < ports.len() - 1 && side_ordinal(current_side) < lb {
        low_idx += 1;
        current_side = port_side(&ports[low_idx]);
    }

    let mut high_idx = low_idx;
    // Match Java bugs: (1) highIdx < ports.size() - 1, (2) reads ports.get(lowIdx) not highIdx
    while high_idx < ports.len() - 1 && side_ordinal(current_side) < hb {
        high_idx += 1;
        current_side = port_side(&ports[low_idx]); // Java bug: reads lowIdx
    }

    (low_idx, high_idx)
}

fn reverse_range(ports: &mut [LPortRef], low_idx: usize, high_idx: usize) {
    if high_idx <= low_idx + 2 {
        return;
    }

    ports[low_idx..high_idx].reverse();
}

/// The sign of a comparison as the `int` of a Java comparator.
fn java_sign(ordering: Ordering) -> i32 {
    ordering as i32
}

fn real_degree(port: &LPortRef, outgoing: bool) -> i32 {
    let edges = {
        let port_guard = port.lock();
        if outgoing {
            port_guard.outgoing_edges().clone()
        } else {
            port_guard.incoming_edges().clone()
        }
    };

    let mut degree = 0;
    for edge in edges {
        let reversed = edge
            .lock()
            .get_property(InternalProperties::REVERSED)
            .unwrap_or(false);
        if !reversed {
            degree += 1;
        }
    }

    degree
}

fn port_side(port: &LPortRef) -> PortSide {
    port.lock().side()
}

fn side_ordinal(side: PortSide) -> i32 {
    match side {
        PortSide::Undefined => 0,
        PortSide::North => 1,
        PortSide::East => 2,
        PortSide::South => 3,
        PortSide::West => 4,
    }
}
