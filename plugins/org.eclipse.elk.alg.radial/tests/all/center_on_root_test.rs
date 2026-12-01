use org_eclipse_elk_alg_radial::org::eclipse::elk::alg::radial::intermediate::compaction::AbstractRadiusExtensionCompaction;
use org_eclipse_elk_alg_radial::org::eclipse::elk::alg::radial::options::{
    AnnulusWedgeCriteria, RadialMetaDataProvider, RadialOptions,
};
use org_eclipse_elk_alg_radial::org::eclipse::elk::alg::radial::RadialLayoutProvider;
use org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutMetaDataService;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::util::BasicProgressMonitor;
use org_eclipse_elk_core::org::eclipse::elk::core::IGraphLayoutEngine;
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{ElkConnectableShapeRef, ElkNodeRef};

fn init_radial_options() {
    let service = LayoutMetaDataService::get_instance();
    service.register_layout_meta_data_provider(&RadialMetaDataProvider);
}

#[test]
fn test_simple_centering() {
    init_radial_options();
    let parent = ElkGraphUtil::create_graph();
    let root = ElkGraphUtil::create_node(Some(parent.clone()));
    let n1 = ElkGraphUtil::create_node(Some(parent.clone()));
    let _e1 = ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(root.clone()),
        ElkConnectableShapeRef::Node(n1.clone()),
    );
    let n2 = ElkGraphUtil::create_node(Some(parent.clone()));
    let _e2 = ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(root.clone()),
        ElkConnectableShapeRef::Node(n2.clone()),
    );
    let n3 = ElkGraphUtil::create_node(Some(parent.clone()));
    let _e3 = ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(root.clone()),
        ElkConnectableShapeRef::Node(n3.clone()),
    );

    set_dimensions(&root, 30.0, 30.0);
    set_dimensions(&n1, 30.0, 30.0);
    set_dimensions(&n2, 30.0, 30.0);
    set_dimensions(&n3, 30.0, 30.0);

    set_node_property(
        &parent,
        CoreOptions::ALGORITHM,
        RadialOptions::ALGORITHM_ID.to_string(),
    );
    set_node_property(&parent, RadialOptions::CENTER_ON_ROOT, true);

    let mut layout_provider = RadialLayoutProvider::new();
    layout_provider.layout(&parent, &mut BasicProgressMonitor::new());

    let margins = node_property(&root, CoreOptions::MARGINS).unwrap_or_default();
    let (parent_w, parent_h) = node_size(&parent);
    let (root_x, root_y, root_w, root_h) = node_bounds(&root);

    assert!((parent_w / 2.0 - (root_x + margins.left + root_w / 2.0)).abs() < 0.1);
    assert!((parent_h / 2.0 - (root_y + margins.top + root_h / 2.0)).abs() < 0.1);
}

#[test]
fn test_larger_graph_centering() {
    init_radial_options();
    let parent = ElkGraphUtil::create_graph();
    let root = ElkGraphUtil::create_node(Some(parent.clone()));

    let n1 = ElkGraphUtil::create_node(Some(parent.clone()));
    let _e1 = ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(root.clone()),
        ElkConnectableShapeRef::Node(n1.clone()),
    );
    let n2 = ElkGraphUtil::create_node(Some(parent.clone()));
    let _e2 = ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(root.clone()),
        ElkConnectableShapeRef::Node(n2.clone()),
    );
    let n3 = ElkGraphUtil::create_node(Some(parent.clone()));
    let _e3 = ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(root.clone()),
        ElkConnectableShapeRef::Node(n3.clone()),
    );

    let n11 = ElkGraphUtil::create_node(Some(parent.clone()));
    let _e11 = ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(n1.clone()),
        ElkConnectableShapeRef::Node(n11.clone()),
    );
    let n12 = ElkGraphUtil::create_node(Some(parent.clone()));
    let _e12 = ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(n1.clone()),
        ElkConnectableShapeRef::Node(n12.clone()),
    );
    let n13 = ElkGraphUtil::create_node(Some(parent.clone()));
    let _e13 = ElkGraphUtil::create_simple_edge(
        ElkConnectableShapeRef::Node(n1.clone()),
        ElkConnectableShapeRef::Node(n13.clone()),
    );

    for node in [&root, &n1, &n2, &n3, &n11, &n12, &n13] {
        set_dimensions(node, 30.0, 30.0);
    }

    set_node_property(
        &parent,
        CoreOptions::ALGORITHM,
        RadialOptions::ALGORITHM_ID.to_string(),
    );
    set_node_property(&parent, RadialOptions::CENTER_ON_ROOT, true);

    let mut layout_provider = RadialLayoutProvider::new();
    layout_provider.layout(&parent, &mut BasicProgressMonitor::new());

    let margins = node_property(&root, CoreOptions::MARGINS).unwrap_or_default();
    let (parent_w, parent_h) = node_size(&parent);
    let (root_x, root_y, root_w, root_h) = node_bounds(&root);

    assert!((parent_w / 2.0 - (root_x + margins.left + root_w / 2.0)).abs() < 0.1);
    assert!((parent_h / 2.0 - (root_y + margins.top + root_h / 2.0)).abs() < 0.1);
}

#[test]
fn test_java_positions_on_aligned_star() {
    init_radial_options();

    // With this radius no overlap removal is needed. Java gives each
    // child half the root wedge, placing them on opposite sides.
    let parent = ElkGraphUtil::create_graph();
    let root = ElkGraphUtil::create_node(Some(parent.clone()));
    let first = ElkGraphUtil::create_node(Some(parent.clone()));
    let second = ElkGraphUtil::create_node(Some(parent.clone()));
    for child in [&first, &second] {
        ElkGraphUtil::create_simple_edge(
            ElkConnectableShapeRef::Node(root.clone()),
            ElkConnectableShapeRef::Node(child.clone()),
        );
    }
    for node in [&root, &first, &second] {
        set_dimensions(node, 40.0, 30.0);
    }

    set_node_property(
        &parent,
        CoreOptions::ALGORITHM,
        RadialOptions::ALGORITHM_ID.to_string(),
    );
    set_node_property(&parent, RadialOptions::RADIUS, 1000.0);
    RadialLayoutProvider::new().layout(&parent, &mut BasicProgressMonitor::new());

    for (node, expected_y) in [(&root, 1012.0), (&first, 2012.0), (&second, 12.0)] {
        let (x, y, _, _) = node_bounds(node);
        assert!((x - 12.0).abs() < 1e-6, "x = {x}, expected 12");
        assert!(
            (y - expected_y).abs() < 1e-6,
            "y = {y}, expected {expected_y}"
        );
    }
}

#[test]
fn test_wedge_criteria_use_different_weights_for_unequal_sizes() {
    init_radial_options();
    let parent = ElkGraphUtil::create_graph();
    let root = ElkGraphUtil::create_node(Some(parent.clone()));
    let first = ElkGraphUtil::create_node(Some(parent.clone()));
    let second = ElkGraphUtil::create_node(Some(parent.clone()));
    for child in [&first, &second] {
        ElkGraphUtil::create_simple_edge(
            ElkConnectableShapeRef::Node(root.clone()),
            ElkConnectableShapeRef::Node(child.clone()),
        );
    }
    set_dimensions(&root, 40.0, 30.0);
    set_dimensions(&first, 40.0, 30.0);
    set_dimensions(&second, 80.0, 60.0);
    set_node_property(&parent, RadialOptions::RADIUS, 1000.0);

    // Java's node-size criterion allocates a 1:2 share of the root wedge.
    // The leaf-number criterion gives both children the same share.
    for (criteria, expected_x, expected_y) in [
        (AnnulusWedgeCriteria::NodeSize, 500.0, 866.025403784439),
        (AnnulusWedgeCriteria::LeafNumber, 0.0, 1000.0),
    ] {
        set_node_property(&parent, RadialOptions::WEDGE_CRITERIA, criteria);
        RadialLayoutProvider::new().layout(&parent, &mut BasicProgressMonitor::new());
        let (rx, ry, rw, rh) = node_bounds(&root);
        for (child, sign) in [(&first, 1.0), (&second, -1.0)] {
            let (x, y, w, h) = node_bounds(child);
            assert!((x + w / 2.0 - rx - rw / 2.0 - sign * expected_x).abs() < 1e-6);
            assert!((y + h / 2.0 - ry - rh / 2.0 - sign * expected_y).abs() < 1e-6);
        }
    }
}

#[test]
fn test_java_corner_overlap_requires_distinct_left_and_top_coordinates() {
    let first = ElkGraphUtil::create_node(None);
    let second = ElkGraphUtil::create_node(None);
    let geometry = AbstractRadiusExtensionCompaction::new();
    set_dimensions(&first, 40.0, 30.0);
    set_dimensions(&second, 40.0, 30.0);

    for (x, y, overlaps) in [(0.0, 5.0, false), (5.0, 0.0, false), (5.0, 5.0, true)] {
        second.borrow_mut().connectable().shape().set_location(x, y);
        assert_eq!(geometry.overlap(&first, &second), overlaps);
        assert_eq!(
            AbstractRadiusExtensionCompaction::overlap_layer_soa(
                &[0.0, x],
                &[0.0, y],
                &[40.0, 40.0],
                &[30.0, 30.0],
                0.0,
            ),
            overlaps,
        );
    }
}

#[test]
fn test_overlap_removal_uses_nonzero_default_step() {
    init_radial_options();
    let parent = ElkGraphUtil::create_graph();
    let root = ElkGraphUtil::create_node(Some(parent.clone()));
    set_dimensions(&root, 40.0, 40.0);

    let mut children = Vec::new();
    for _ in 0..12 {
        let child = ElkGraphUtil::create_node(Some(parent.clone()));
        set_dimensions(&child, 40.0, 40.0);
        ElkGraphUtil::create_simple_edge(
            ElkConnectableShapeRef::Node(root.clone()),
            ElkConnectableShapeRef::Node(child.clone()),
        );
        children.push(child);
    }

    set_node_property(
        &parent,
        CoreOptions::ALGORITHM,
        RadialOptions::ALGORITHM_ID.to_string(),
    );
    set_node_property(&parent, RadialOptions::RADIUS, 30.0);

    let mut layout_provider = RadialLayoutProvider::new();
    layout_provider.layout(&parent, &mut BasicProgressMonitor::new());

    // Verify adjacent children on the ring no longer overlap
    let n = children.len();
    for i in 0..n {
        let j = (i + 1) % n;
        let (x1, y1, w1, h1) = node_bounds(&children[i]);
        let (x2, y2, w2, h2) = node_bounds(&children[j]);
        let overlaps = x1 < x2 + w2 && x2 < x1 + w1 && y1 < y2 + h2 && y2 < y1 + h1;
        assert!(
            !overlaps,
            "adjacent radial nodes {i} and {j} still overlap: ({x1},{y1},{w1},{h1}) vs ({x2},{y2},{w2},{h2})"
        );
    }
}

#[test]
fn test_overlap_removal_unequal_node_sizes_no_overshoot() {
    init_radial_options();
    let parent = ElkGraphUtil::create_graph();
    let root = ElkGraphUtil::create_node(Some(parent.clone()));
    set_dimensions(&root, 40.0, 40.0);

    // Alternating extreme aspect ratios / unequal sizes so swapped lo/hi bounds would
    // either catastrophically overshoot or leave overlaps unresolved.
    let sizes: [(f64, f64); 12] = [
        (140.0, 12.0),
        (12.0, 110.0),
        (120.0, 18.0),
        (14.0, 95.0),
        (150.0, 16.0),
        (10.0, 120.0),
        (130.0, 14.0),
        (16.0, 100.0),
        (110.0, 20.0),
        (12.0, 90.0),
        (135.0, 15.0),
        (15.0, 105.0),
    ];
    let mut children = Vec::new();
    for &(w, h) in &sizes {
        let child = ElkGraphUtil::create_node(Some(parent.clone()));
        set_dimensions(&child, w, h);
        ElkGraphUtil::create_simple_edge(
            ElkConnectableShapeRef::Node(root.clone()),
            ElkConnectableShapeRef::Node(child.clone()),
        );
        children.push(child);
    }

    set_node_property(
        &parent,
        CoreOptions::ALGORITHM,
        RadialOptions::ALGORITHM_ID.to_string(),
    );
    set_node_property(&parent, RadialOptions::RADIUS, 30.0);
    set_node_property(&parent, CoreOptions::SPACING_NODE_NODE, 10.0);

    let mut layout_provider = RadialLayoutProvider::new();
    layout_provider.layout(&parent, &mut BasicProgressMonitor::new());

    let spacing = 10.0;
    let half_s = spacing / 2.0;
    let n = children.len();
    let (rx, ry, rw, rh) = node_bounds(&root);
    let root_cx = rx + rw / 2.0;
    let root_cy = ry + rh / 2.0;

    // 1. No adjacent pair may overlap (including spacing).
    let mut min_gap = f64::INFINITY;
    for i in 0..n {
        let j = (i + 1) % n;
        let (x1, y1, w1, h1) = node_bounds(&children[i]);
        let (x2, y2, w2, h2) = node_bounds(&children[j]);
        let ax1 = x1 - half_s;
        let ay1 = y1 - half_s;
        let aw1 = w1 + spacing;
        let ah1 = h1 + spacing;
        let ax2 = x2 - half_s;
        let ay2 = y2 - half_s;
        let aw2 = w2 + spacing;
        let ah2 = h2 + spacing;
        let overlaps = ax1 < ax2 + aw2 && ax2 < ax1 + aw1 && ay1 < ay2 + ah2 && ay2 < ay1 + ah1;
        assert!(
            !overlaps,
            "adjacent heterogeneous radial nodes {i} and {j} still overlap"
        );
        // Track tightest separation across all adjacent pairs to verify we did not overshoot.
        let gap_x = (ax1 - (ax2 + aw2)).max(ax2 - (ax1 + aw1));
        let gap_y = (ay1 - (ay2 + ah2)).max(ay2 - (ay1 + ah1));
        let pair_gap = gap_x.max(gap_y);
        if pair_gap < min_gap {
            min_gap = pair_gap;
        }
    }

    // 2. The stopping radius must be tight (within ~2 step units of the last separating pair,
    //    not inflated by hundreds of units from an analytical jump overshoot).
    assert!(
        min_gap <= 2.5,
        "overlap removal overshot stopping radius: tightest adjacent gap = {min_gap}"
    );
    let (cx0, cy0, cw0, ch0) = node_bounds(&children[0]);
    let radius = (cx0 + cw0 / 2.0 - root_cx).hypot(cy0 + ch0 / 2.0 - root_cy);
    assert!(
        radius < 600.0,
        "unexpectedly huge final radius {radius} indicating overshoot"
    );
}

fn set_dimensions(node: &ElkNodeRef, width: f64, height: f64) {
    let mut node_mut = node.borrow_mut();
    let shape = node_mut.connectable().shape();
    shape.set_dimensions(width, height);
}

fn node_bounds(node: &ElkNodeRef) -> (f64, f64, f64, f64) {
    let mut node_mut = node.borrow_mut();
    let shape = node_mut.connectable().shape();
    (shape.x(), shape.y(), shape.width(), shape.height())
}

fn node_size(node: &ElkNodeRef) -> (f64, f64) {
    let mut node_mut = node.borrow_mut();
    let shape = node_mut.connectable().shape();
    (shape.width(), shape.height())
}

fn node_property<T: Clone + Send + Sync + 'static>(
    node: &ElkNodeRef,
    property: &Property<T>,
) -> Option<T> {
    let mut node_mut = node.borrow_mut();
    node_mut
        .connectable()
        .shape()
        .graph_element()
        .properties_mut()
        .get_property(property)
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
