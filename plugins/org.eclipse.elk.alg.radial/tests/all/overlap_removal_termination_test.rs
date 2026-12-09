use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use org_eclipse_elk_alg_radial::org::eclipse::elk::alg::radial::options::{
    RadialMetaDataProvider, RadialOptions,
};
use org_eclipse_elk_alg_radial::org::eclipse::elk::alg::radial::RadialLayoutProvider;
use org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutMetaDataService;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::util::BasicProgressMonitor;
use org_eclipse_elk_core::org::eclipse::elk::core::IGraphLayoutEngine;
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{ElkConnectableShapeRef, ElkNodeRef};

const SAME_RAY: &str = "org.eclipse.elk.core.UnsupportedGraphException: The radial overlap removal cannot separate overlapping nodes of a ring because they move outwards together.";

const UNMOVED: &str = "org.eclipse.elk.core.UnsupportedGraphException: The radial overlap removal cannot separate overlapping nodes of a ring because a step outwards no longer changes their coordinates.";

/// Runs a radial layout of a star: the root has a child of every given size (a size is repeated
/// for each edge in `edges`). Returns the panic message, or `None` for a layout that ends.
fn layout_star(sizes: &'static [(f64, f64)], edges: &'static [usize]) -> Option<String> {
    let mut all_sizes = vec![(30.0, 30.0)];
    all_sizes.extend_from_slice(sizes);
    let edges = edges.iter().map(|&child| (0, child + 1)).collect();
    layout_graph(Some(100.0), all_sizes, edges)
}

/// Runs a radial layout of nodes of the given sizes (the first one is the root) and edges between
/// them by index. Returns the panic message, or `None` for a layout that ends.
fn layout_graph(
    radius: Option<f64>,
    sizes: Vec<(f64, f64)>,
    edges: Vec<(usize, usize)>,
) -> Option<String> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        LayoutMetaDataService::get_instance()
            .register_layout_meta_data_provider(&RadialMetaDataProvider);
        let result = std::panic::catch_unwind(|| {
            let parent = ElkGraphUtil::create_graph();
            set_node_property(
                &parent,
                CoreOptions::ALGORITHM,
                RadialOptions::ALGORITHM_ID.to_string(),
            );
            if let Some(radius) = radius {
                set_node_property(&parent, RadialOptions::RADIUS, radius);
            }
            let nodes: Vec<ElkNodeRef> = sizes
                .iter()
                .map(|&(width, height)| {
                    let node = ElkGraphUtil::create_node(Some(parent.clone()));
                    set_dimensions(&node, width, height);
                    node
                })
                .collect();
            for &(source, target) in &edges {
                ElkGraphUtil::create_simple_edge(
                    ElkConnectableShapeRef::Node(nodes[source].clone()),
                    ElkConnectableShapeRef::Node(nodes[target].clone()),
                );
            }
            RadialLayoutProvider::new().layout(&parent, &mut BasicProgressMonitor::new());
        });
        let message = result.err().map(|payload| {
            payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|text| text.to_string()))
                .unwrap_or_default()
        });
        let _ = sender.send(message);
    });
    receiver
        .recv_timeout(Duration::from_secs(30))
        .expect("the radial layout did not end within 30 seconds")
}

/// A node with an infinite diagonal makes the wedge of the root infinite, so every child of the
/// root gets an empty wedge and the same direction. The two smaller children overlap, move by the
/// same vector in every round and never separate: Java does not end, and 0.12.5 stopped after
/// 10,000 rounds with the nodes still overlapping.
#[test]
fn nodes_on_one_ray_fail_instead_of_running_forever() {
    let message = layout_star(&[(10.0, 10.0), (20.0, 20.0), (1e308, 1e308)], &[0, 1, 2]);
    assert_eq!(message.as_deref(), Some(SAME_RAY));
}

/// The same with the first ring holding a child twice (two edges from the root to it).
#[test]
fn nodes_on_one_ray_fail_in_a_ring_with_a_repeated_child() {
    let message = layout_star(
        &[(10.0, 10.0), (20.0, 20.0), (1e308, 1e308)],
        &[0, 0, 1, 1, 2],
    );
    assert_eq!(message.as_deref(), Some(SAME_RAY));
}

/// A sibling with a diagonal of about 1.4e12 gives the two other children wedges that differ by
/// about 1e-11 radians: they separate after about 1e12 rounds, which Java moves one at a time. The
/// overlap removal jumps over them.
#[test]
fn nodes_on_nearly_one_ray_separate_without_moving_round_by_round() {
    let sizes = &[(10.0, 10.0), (20.0, 20.0), (1e12, 1e12)];
    assert_eq!(layout_star(sizes, &[0, 1, 2]), None);
    assert_eq!(layout_star(sizes, &[0, 0, 1, 1, 2]), None);
}

/// With a sibling of 1e17, the two other children separate only far out, where a step of 1 no
/// longer changes their coordinates: Java does not end.
#[test]
fn nodes_fail_where_a_step_no_longer_changes_their_coordinates() {
    let sizes = &[(10.0, 10.0), (20.0, 20.0), (1e17, 1e17)];
    assert_eq!(layout_star(sizes, &[0, 1, 2]).as_deref(), Some(UNMOVED));
    assert_eq!(
        layout_star(sizes, &[0, 0, 1, 1, 2]).as_deref(),
        Some(UNMOVED)
    );
}

/// `x` is a child of the root `r` and of `a`, and `w` is the child of `x`. The second ring holds
/// `x` and `w` on nearly one ray from the root: their share of a step across the ray is below the
/// rounding of their coordinates, so Java moves both by the same vector in every round and does
/// not end. The estimate of the rounds left once added up that share and returned a layout with
/// coordinates of about 4.8e18 (`UPSTREAM_ISSUES.md`, case
/// `radial-overlap-removal-no-termination_shortcut`).
#[test]
fn nodes_on_nearly_one_ray_below_the_rounding_fail() {
    let sizes = vec![(30.0, 30.0); 4];
    let message = layout_graph(None, sizes.clone(), vec![(0, 1), (0, 2), (1, 2), (2, 3)]);
    assert_eq!(message.as_deref(), Some(SAME_RAY));
    // Without `w`, the second ring has one node and the graph is laid out.
    assert_eq!(
        layout_graph(None, sizes[..3].to_vec(), vec![(0, 1), (0, 2), (1, 2)]),
        None
    );
}

/// Overlapping children on different rays still separate.
#[test]
fn nodes_on_different_rays_still_separate() {
    assert_eq!(
        layout_star(&[(80.0, 80.0); 12], &[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11]),
        None
    );
    assert_eq!(
        layout_star(&[(80.0, 80.0); 6], &[0, 1, 1, 2, 3, 4, 5]),
        None
    );
}

fn set_dimensions(node: &ElkNodeRef, width: f64, height: f64) {
    let mut node_mut = node.borrow_mut();
    node_mut.connectable().shape().set_dimensions(width, height);
}

fn set_node_property<T: Clone + Send + Sync + 'static>(
    node: &ElkNodeRef,
    property: &Property<T>,
    value: T,
) {
    let mut node_mut = node.borrow_mut();
    node_mut
        .connectable()
        .shape()
        .graph_element()
        .properties_mut()
        .set_property(property, Some(value));
}
