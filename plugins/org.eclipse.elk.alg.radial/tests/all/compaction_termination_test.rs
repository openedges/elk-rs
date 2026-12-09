//! A radial compactor contracts a ring until it overlaps another node, as in Java
//! (`while (!isOverlapping)`). For a compaction step size of 0 or less, or a negative node
//! spacing, the ring can never overlap, and ELK Java does not finish. elk-rs stops with an
//! `UnsupportedConfigurationException` when no overlap is possible any more
//! (`AbstractRadiusExtensionCompaction::contraction_step_limit`), and gives the layout of Java
//! where the ring does overlap. With valid options, `WEDGE_COMPACTION` can still contract a node
//! past the nodes it is compared with (eclipse-elk/elk#254): elk-rs stops there with an
//! `UnsupportedGraphException`.

use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use org_eclipse_elk_alg_radial::org::eclipse::elk::alg::radial::intermediate::compaction::abstract_radius_extension_compaction::{
    ENDLESS_CONTRACTION_GRAPH_MESSAGE, ENDLESS_CONTRACTION_MESSAGE,
};
use org_eclipse_elk_alg_radial::org::eclipse::elk::alg::radial::intermediate::compaction::{
    AbstractRadiusExtensionCompaction, AnnulusWedgeCompaction, IRadialCompactor,
};
use org_eclipse_elk_alg_radial::org::eclipse::elk::alg::radial::internal_properties::InternalProperties;
use org_eclipse_elk_alg_radial::org::eclipse::elk::alg::radial::options::{
    CompactionStrategy, RadialMetaDataProvider, RadialOptions,
};
use org_eclipse_elk_alg_radial::org::eclipse::elk::alg::radial::RadialLayoutProvider;
use org_eclipse_elk_core::org::eclipse::elk::core::data::LayoutMetaDataService;
use org_eclipse_elk_core::org::eclipse::elk::core::options::core_options::CoreOptions;
use org_eclipse_elk_core::org::eclipse::elk::core::util::BasicProgressMonitor;
use org_eclipse_elk_core::org::eclipse::elk::core::IGraphLayoutEngine;
use org_eclipse_elk_graph::org::eclipse::elk::graph::properties::Property;
use org_eclipse_elk_graph::org::eclipse::elk::graph::util::ElkGraphUtil;
use org_eclipse_elk_graph::org::eclipse::elk::graph::{ElkConnectableShapeRef, ElkNodeRef};

/// A chain of five 30x20 nodes.
const CHAIN_SIZES: &[(f64, f64)] = &[(30.0, 20.0); 5];
const CHAIN_EDGES: &[(usize, usize)] = &[(0, 1), (1, 2), (2, 3), (3, 4)];

/// A tree of nine nodes of different sizes.
const TREE_SIZES: &[(f64, f64)] = &[
    (20.0, 15.0),
    (23.0, 19.0),
    (26.0, 23.0),
    (29.0, 15.0),
    (32.0, 19.0),
    (35.0, 23.0),
    (38.0, 15.0),
    (41.0, 19.0),
    (44.0, 23.0),
];
const TREE_EDGES: &[(usize, usize)] = &[
    (0, 1),
    (0, 2),
    (1, 3),
    (1, 4),
    (2, 5),
    (2, 6),
    (3, 7),
    (4, 8),
];

/// Lays out the graph with a radial compactor (and the default node spacing for `None`).
/// Returns the panic message, or `None` for a layout that ends.
fn layout(
    sizes: &'static [(f64, f64)],
    edges: &'static [(usize, usize)],
    compactor: CompactionStrategy,
    spacing: Option<f64>,
    step: i32,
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
            if let Some(spacing) = spacing {
                set_node_property(&parent, CoreOptions::SPACING_NODE_NODE, spacing);
            }
            set_node_property(&parent, RadialOptions::COMPACTOR, compactor);
            set_node_property(&parent, RadialOptions::COMPACTION_STEP_SIZE, step);
            let nodes: Vec<ElkNodeRef> = sizes
                .iter()
                .map(|&(width, height)| {
                    let node = ElkGraphUtil::create_node(Some(parent.clone()));
                    node.borrow_mut()
                        .connectable()
                        .shape()
                        .set_dimensions(width, height);
                    node
                })
                .collect();
            for &(source, target) in edges {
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

/// The second graph of eclipse-elk/elk#254.
const ISSUE_254_SIZES: &[(f64, f64)] = &[
    (186.0, 137.0),
    (136.0, 43.0),
    (160.0, 29.0),
    (43.0, 47.0),
    (141.0, 146.0),
    (167.0, 61.0),
    (172.0, 168.0),
    (116.0, 59.0),
    (97.0, 177.0),
    (160.0, 165.0),
    (27.0, 20.0),
];
const ISSUE_254_EDGES: &[(usize, usize)] = &[
    (0, 1),
    (0, 2),
    (0, 3),
    (0, 4),
    (1, 5),
    (3, 6),
    (6, 7),
    (6, 8),
    (6, 9),
    (5, 10),
];

/// With the default options, `WEDGE_COMPACTION` compares `n10` only with its parent `n5` and the
/// contours of the neighbouring wedges. `n10` is not on the ray of `n5`, passes it and swings
/// around the centre of the root: ELK Java `0.12.2` does not finish. The options are not the
/// cause, so the error is an `UnsupportedGraphException` (the message named only a step size of
/// 0 or less and a negative spacing until 2026-12-09). `RADIAL_COMPACTION` also stops at the
/// radius before, and Java lays the graph out.
#[test]
fn wedge_compaction_of_issue_254_fails_because_of_the_graph() {
    assert_eq!(
        layout(
            ISSUE_254_SIZES,
            ISSUE_254_EDGES,
            CompactionStrategy::WedgeCompaction,
            None,
            1
        )
        .as_deref(),
        Some(ENDLESS_CONTRACTION_GRAPH_MESSAGE)
    );
    assert_eq!(
        layout(
            ISSUE_254_SIZES,
            ISSUE_254_EDGES,
            CompactionStrategy::RadialCompaction,
            None,
            1
        ),
        None
    );
}

const COMPACTORS: [CompactionStrategy; 2] = [
    CompactionStrategy::RadialCompaction,
    CompactionStrategy::WedgeCompaction,
];

/// A spacing of minus the node height or less makes the boxes of the overlap test empty: ELK
/// Java `0.12.2` does not finish for the chain with -20, -30 and -100, and lays it out with -19.
#[test]
fn negative_spacing_that_prevents_every_overlap_fails() {
    for compactor in COMPACTORS {
        for spacing in [-20.0, -30.0, -100.0] {
            assert_eq!(
                layout(CHAIN_SIZES, CHAIN_EDGES, compactor, Some(spacing), 1).as_deref(),
                Some(ENDLESS_CONTRACTION_MESSAGE),
                "{compactor:?} with spacing {spacing}"
            );
        }
        for spacing in [-19.0, -1.0, 0.0, 10.0] {
            assert_eq!(
                layout(CHAIN_SIZES, CHAIN_EDGES, compactor, Some(spacing), 1),
                None,
                "{compactor:?} with spacing {spacing}"
            );
        }
    }
}

/// With a step size of 0 a ring does not move, and with a negative step size it moves away from
/// the root. ELK Java `0.12.2` does not finish for the tree with 0, -1, -5 and -1000, and lays
/// out the chain with a spacing of 10, whose rings overlap before the first step.
#[test]
fn step_size_of_zero_or_less_fails_unless_the_ring_overlaps_at_once() {
    for compactor in COMPACTORS {
        for step in [0, -1, -5, -1000] {
            assert_eq!(
                layout(TREE_SIZES, TREE_EDGES, compactor, None, step).as_deref(),
                Some(ENDLESS_CONTRACTION_MESSAGE),
                "{compactor:?} with step size {step}"
            );
            assert_eq!(
                layout(CHAIN_SIZES, CHAIN_EDGES, compactor, Some(10.0), step),
                None,
                "{compactor:?} with step size {step}"
            );
        }
    }
}

/// Runs `AnnulusWedgeCompaction` on a graph with the given positions: the root, three nodes
/// `a`, `b` and `c` in its first ring, and two children `c1` and `c2` of `c`. `b` and `c`
/// overlap the root, and `c1` and `c2` overlap each other, so only `a` is contracted: it moves
/// to the right and meets `c2`, which is only in the right contour of its left neighbour `c`,
/// the list that `overlapping` tests (`c1` is in the left contour). Returns the x of `a`, or the
/// panic message.
fn wedge_compaction_of_a(step: i32) -> Result<f64, String> {
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        LayoutMetaDataService::get_instance()
            .register_layout_meta_data_provider(&RadialMetaDataProvider);
        let result = std::panic::catch_unwind(|| {
            let graph = ElkGraphUtil::create_graph();
            let node = |x: f64, y: f64, width: f64, height: f64| {
                let node = ElkGraphUtil::create_node(Some(graph.clone()));
                {
                    let mut node_mut = node.borrow_mut();
                    let shape = node_mut.connectable().shape();
                    shape.set_location(x, y);
                    shape.set_dimensions(width, height);
                }
                node
            };
            let root = node(0.0, 0.0, 20.0, 20.0);
            let a = node(100.0, 0.0, 20.0, 20.0);
            let b = node(5.0, -15.0, 20.0, 20.0);
            let c = node(-15.0, 5.0, 20.0, 20.0);
            let c1 = node(210.0, 21.0, 20.0, 20.0);
            let c2 = node(200.0, -30.0, 20.0, 60.0);
            for (source, target) in [(&root, &a), (&root, &b), (&root, &c), (&c, &c1), (&c, &c2)] {
                ElkGraphUtil::create_simple_edge(
                    ElkConnectableShapeRef::Node(source.clone()),
                    ElkConnectableShapeRef::Node(target.clone()),
                );
            }
            set_node_property(
                &graph,
                InternalProperties::ROOT_NODE,
                Rc::as_ptr(&root) as usize,
            );
            set_node_property(&graph, CoreOptions::SPACING_NODE_NODE, 0.0);
            set_node_property(&graph, RadialOptions::COMPACTION_STEP_SIZE, step);
            AnnulusWedgeCompaction::new().compact(&graph);
            let x = a.borrow_mut().connectable().shape().x();
            x
        });
        let _ = sender.send(result.map_err(|payload| {
            payload
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| payload.downcast_ref::<&str>().map(|text| text.to_string()))
                .unwrap_or_default()
        }));
    });
    receiver
        .recv_timeout(Duration::from_secs(30))
        .expect("the wedge compaction did not end within 30 seconds")
}

/// The positions of `a` are those of Java's `AnnulusWedgeCompaction` on the same graph (ELK Java
/// `0.12.2`, which does not finish for the step size 0).
#[test]
fn wedge_compaction_moves_out_to_the_contour_of_the_left_neighbour() {
    assert_eq!(wedge_compaction_of_a(-1), Ok(180.0));
    assert_eq!(wedge_compaction_of_a(-3), Ok(178.0));
    assert_eq!(wedge_compaction_of_a(1), Ok(25.0));
    assert_eq!(
        wedge_compaction_of_a(0),
        Err(ENDLESS_CONTRACTION_MESSAGE.to_string())
    );
}

/// Moves random boxes with `contract_layer` and checks that every pair of boxes, and every box
/// and the radius check of `RadialCompaction`, that overlaps after some step first overlaps at
/// most `contraction_step_limit` steps after the start. The compactors stop after the limit,
/// so a limit that is too small would stop a contraction that Java finishes.
#[test]
fn no_overlap_starts_after_the_step_limit() {
    let mut random = XorShift(0x2545_f491_4f6c_dd1d);
    let graph = ElkGraphUtil::create_graph();
    let new_node = |x: f64, y: f64, width: f64, height: f64| {
        let node = ElkGraphUtil::create_node(Some(graph.clone()));
        {
            let mut node_mut = node.borrow_mut();
            let shape = node_mut.connectable().shape();
            shape.set_location(x, y);
            shape.set_dimensions(width, height);
        }
        node
    };
    let mut checked_overlaps = 0;
    let mut late_outward_overlaps = 0;
    for _ in 0..1500 {
        let step = [-7, -3, -1, 0, 1, 2, 5][random.below(7)];
        let spacing = [-60.0, -25.0, -10.0, -3.0, 0.0, 4.0, 15.0][random.below(7)];
        let root = new_node(
            random.range(-20.0, 20.0),
            random.range(-20.0, 20.0),
            20.0,
            10.0,
        );
        let layer: Vec<ElkNodeRef> = (0..1 + random.below(4))
            .map(|_| {
                new_node(
                    random.range(-150.0, 150.0),
                    random.range(-150.0, 150.0),
                    random.range(1.0, 80.0),
                    random.range(1.0, 80.0),
                )
            })
            .collect();
        let fixed: Vec<ElkNodeRef> = (0..random.below(4))
            .map(|_| {
                new_node(
                    random.range(-250.0, 250.0),
                    random.range(-250.0, 250.0),
                    random.range(1.0, 120.0),
                    random.range(1.0, 120.0),
                )
            })
            .collect();
        let last_radius = random.range(0.0, 250.0);

        let mut compaction = AbstractRadiusExtensionCompaction::new();
        compaction.set_compaction_step(step);
        compaction.set_spacing(spacing);
        let limit =
            compaction.contraction_step_limit(&root, &layer, &fixed, Some(last_radius + spacing));
        assert!(limit.is_finite(), "the limit {limit} is not finite");
        if limit > 5_000.0 {
            continue;
        }
        // Java tests only some of these pairs, so each of them has to overlap first within the
        // limit.
        let horizon = limit as usize + 500;
        let (root_x, root_y) = corner(&root);
        let mut first_overlaps: Vec<Option<usize>> = Vec::new();
        for k in 1..=horizon {
            compaction.contract_layer(&root, &layer, true);
            let mut test = 0;
            let mut record = |overlap: bool| {
                if test == first_overlaps.len() {
                    first_overlaps.push(None);
                }
                if overlap && first_overlaps[test].is_none() {
                    first_overlaps[test] = Some(k);
                }
                test += 1;
            };
            for (i, node) in layer.iter().enumerate() {
                for other in layer[i + 1..].iter().chain(&fixed) {
                    record(compaction.overlap(node, other));
                }
                let (x, y) = corner(node);
                let radius = ((x - root_x).powi(2) + (y - root_y).powi(2)).sqrt();
                record(radius - spacing <= last_radius);
            }
        }
        for first in first_overlaps.into_iter().flatten() {
            checked_overlaps += 1;
            if step < 0 && first > 1 {
                late_outward_overlaps += 1;
            }
            assert!(
                first as f64 <= limit,
                "an overlap starts after {first} steps, beyond the limit {limit} (step {step}, \
                 spacing {spacing})"
            );
        }
    }
    assert!(checked_overlaps > 1000, "only {checked_overlaps} overlaps");
    // Boxes that move outwards and start to overlap after some steps test the bounds of
    // `contraction_step_limit` for a negative step size.
    assert!(
        late_outward_overlaps > 50,
        "only {late_outward_overlaps} overlaps start after the first outward step"
    );
}

fn corner(node: &ElkNodeRef) -> (f64, f64) {
    let mut node_mut = node.borrow_mut();
    let shape = node_mut.connectable().shape();
    (shape.x(), shape.y())
}

struct XorShift(u64);

impl XorShift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }

    fn range(&mut self, low: f64, high: f64) -> f64 {
        low + (self.next() >> 11) as f64 / (1u64 << 53) as f64 * (high - low)
    }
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
